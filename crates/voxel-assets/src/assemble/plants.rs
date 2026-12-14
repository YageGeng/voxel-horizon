//! Verify the raw voxel texture against the shared selection catalog before
//! exposing the plant material. Regular block arrays never depend on this image.

use bevy::{prelude::*, render::render_resource::TextureFormat};
use voxel_block::{BlockId, BlockRegistry, plant::layout};

use crate::{BlockTextures, ContentError};

/// The immutable pack and its CPU-readable atlas, borrowed only during assembly.
pub(super) struct PlantAtlas<'a> {
    pub registry: &'a BlockRegistry,
    pub image: &'a mut Image,
}

impl PlantAtlas<'_> {
    /// Look up a species only on failure. Shared rows may also have standalone aliases.
    fn error(&self, row: usize, reason: &str) -> ContentError {
        let id = (0..self.registry.state_count())
            .map(|index| BlockId(index as u16))
            .find(|&id| {
                self.registry.state(id).plant.is_some_and(|model| {
                    model.normal.rows().contains(&row)
                        || model
                            .snow
                            .is_some_and(|set| set.rows().contains(&row))
                })
            });
        let name = id.map_or_else(
            || "unassigned".to_string(),
            |id| self.registry.state_name(id),
        );
        ContentError::Load {
            path: BlockTextures::PLANT_ATLAS.to_owned(),
            reason: format!("plant {name}, row {row}: {reason}"),
        }
    }

    /// Check every grid against the shared shape and its predecessor's aligned end.
    fn validate_row(
        &self,
        index: usize,
        shape: [u8; 6],
        pixels: &[[u8; 4]],
    ) -> Result<(), ContentError> {
        let (grids, bounds) = pixels.split_at(layout::SIDES.len());
        let mut end = 2 * layout::SIDES.len();
        for (lod, ((header, footprint), side)) in
            grids.iter().zip(bounds).zip(layout::SIDES).enumerate()
        {
            let invalid = |reason: &str| {
                self.error(index, &format!("LOD {lod}: {reason}"))
            };
            let [width, h, offset, extent] = header.map(usize::from);
            // The generator rounds half-cell heights to the nearest even number.
            let levels =
                (usize::from(shape[4]) * side) as f32 / layout::SIDE as f32;
            #[expect(clippy::cast_sign_loss, reason = "Positive grid height.")]
            let height = (levels.round_ties_even() as usize).max(1);
            if width != side || h != height || extent != usize::from(shape[4]) {
                return Err(invalid("grid dimensions do not match the model"));
            }
            let start = offset * layout::ALIGN;
            if start != end.next_multiple_of(layout::ALIGN)
                || start + side * side * h > pixels.len()
            {
                return Err(invalid("invalid grid offset or length"));
            }
            end = start + side * side * h;

            let [low, high, scale, base] = *footprint;
            let [x, z, u, w] = [low & 15, low >> 4, high & 15, high >> 4];
            if x >= u
                || z >= w
                || usize::from(u.max(w)) > side
                || usize::from(base) >= h
                || scale == 0
            {
                return Err(invalid("empty or out-of-grid footprint"));
            }
            // Only coarser grids may correct their horizontal coverage.
            if lod == 0
                && (scale != layout::SCALE_ONE
                    || [x, base, z, u, header[3], w] != shape)
            {
                return Err(invalid(
                    "footprint disagrees with selection bounds",
                ));
            }
        }
        Ok(())
    }

    /// Check the complete image, including the rows used only on snow.
    pub fn prepare(&mut self) -> Result<(), ContentError> {
        let shapes = self.registry.plant_shapes();
        let height = self.image.height() as usize;
        if height != shapes.len() {
            return Err(self.error(
                height.min(shapes.len()),
                &format!("expected {} rows, found {height}", shapes.len()),
            ));
        }
        if self.image.width() as usize != layout::WIDTH
            || !matches!(
                self.image.texture_descriptor.format,
                TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb
            )
        {
            return Err(self.error(
                0,
                &format!("expected {} RGBA8 texels per row", layout::WIDTH),
            ));
        }
        let Some(pixels) = self
            .image
            .data
            .as_deref()
            .filter(|data| data.len() == height * layout::WIDTH * 4)
        else {
            return Err(self.error(0, "invalid image buffer"));
        };
        for (index, (shape, row)) in shapes
            .zip(pixels.as_chunks::<{ layout::WIDTH * 4 }>().0)
            .enumerate()
        {
            self.validate_row(index, shape, row.as_chunks::<4>().0)?;
        }
        // LoadedFolder uses the default PNG loader. The bytes already encode
        // linear color and integer grid metadata, so change only the GPU view.
        self.image.texture_descriptor.format = TextureFormat::Rgba8Unorm;
        tracing::info!(
            "validated {} plant rows with {} levels each",
            height,
            layout::SIDES.len()
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::RenderAssetUsages;
    use bevy::image::{CompressedImageFormats, ImageSampler, ImageType};
    use std::path::Path;

    /// A bad level or incorrect height must identify the bad row before rendering.
    #[test]
    fn corrupted_plant_descriptors_reject_the_pack() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let pack =
            crate::ContentRules::load_dir(&root.join("content")).unwrap();
        let bytes =
            std::fs::read(root.join(BlockTextures::PLANT_ATLAS)).unwrap();
        let mut image = Image::from_buffer(
            &bytes,
            ImageType::Extension("png"),
            CompressedImageFormats::empty(),
            true,
            ImageSampler::nearest(),
            RenderAssetUsages::MAIN_WORLD,
        )
        .unwrap();
        let mut atlas = PlantAtlas {
            registry: &pack.blocks.0,
            image: &mut image,
        };
        atlas.prepare().unwrap();
        assert_eq!(
            atlas.image.texture_descriptor.format,
            TextureFormat::Rgba8Unorm
        );
        let bounds = layout::SIDES.len();
        // Corrupt exactly one component of one descriptor, then restore it.
        for (texel, channel, value, reason) in [
            (0, 0, 0, "dimensions"),
            (2, 2, 255, "offset"),
            (bounds + 1, 2, 0, "footprint"),
            (bounds, 2, layout::SCALE_ONE - 1, "selection bounds"),
        ] {
            let index = (layout::WIDTH + texel) * 4 + channel;
            let old = std::mem::replace(
                &mut atlas.image.data.as_mut().unwrap()[index],
                value,
            );
            let message = atlas.prepare().unwrap_err().to_string();
            let lod = texel % bounds;
            assert!(
                message.contains(&format!("row 1: LOD {lod}"))
                    && message.contains(reason),
                "{message}"
            );
            atlas.image.data.as_mut().unwrap()[index] = old;
        }
        atlas.image.texture_descriptor.size.height = 1;
        let message = atlas.prepare().unwrap_err().to_string();
        assert!(
            message.contains("row 1") && message.contains("grass"),
            "{message}"
        );
    }
}
