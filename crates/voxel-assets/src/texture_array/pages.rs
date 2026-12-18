//! Physical array pages for a single logical layer table.

use bevy::image::Image;
use bevy::render::render_resource::{
    TextureDataOrder, TextureDimension, TextureFormat, TextureViewDimension,
};
use voxel_block::TextureRef;

use super::TextureArrayBuilder;
use crate::ContentError;

/// Two ordinary array bindings backed by the original logical frame sequence.
#[derive(Debug)]
pub struct TexturePages {
    /// A contiguous prefix, also the entire image when it fits the device.
    pub first: Image,
    /// Remaining pages, arranged in a square grid only when more than one remains.
    pub rest: Option<Image>,
}

impl TexturePages {
    /// Splits a layer-major block array after all CPU consumers have used its logical indices.
    ///
    /// # Errors
    /// Rejects invalid RGBA8 mip data, unaddressable layers and pages exceeding device limits.
    pub fn split(
        mut image: Image,
        max_layers: u32,
        max_side: u32,
    ) -> Result<Self, ContentError> {
        let grid = PageGrid::new(&image, max_layers, max_side)?;
        let layers = image.texture_descriptor.size.depth_or_array_layers;
        // Only single-layer views need an override. Keep fitting arrays and their data intact.
        if layers.min(max_layers) == 1 || grid.layers == 1 {
            image
                .texture_view_descriptor
                .get_or_insert_default()
                .dimension = Some(TextureViewDimension::D2Array);
        }
        if grid.layers == 0 {
            return Ok(Self {
                first: image,
                rest: None,
            });
        }

        // Clone only the descriptor and sampler, before restoring the original prefix allocation.
        let mut data = image.data.take().expect("validated layer-major data");
        let stride = data.len() / layers as usize;
        let split = max_layers as usize * stride;
        image.texture_descriptor.size.depth_or_array_layers = max_layers;
        let mut tail = image.clone();
        let size = &mut tail.texture_descriptor.size;
        size.depth_or_array_layers = grid.layers as u32;
        size.width *= grid.side as u32;
        size.height *= grid.side as u32;
        tail.data = Some(if grid.side == 1 {
            // Stock 256 + 144: both pages retain their exact original byte layout.
            data.split_off(split)
        } else {
            let packed = grid.pack(data.split_at(split).1, stride)?;
            data.truncate(split);
            packed
        });
        image.data = Some(data);
        Ok(Self {
            first: image,
            rest: Some(tail),
        })
    }
}

/// Layout of overflow pages in the second array. Zero layers means the first page suffices.
struct PageGrid {
    edge: usize,
    side: usize,
    layers: usize,
}

impl PageGrid {
    /// Validate both physical extents and the source byte count before allocating or slicing.
    fn new(
        image: &Image,
        max_layers: u32,
        max_side: u32,
    ) -> Result<Self, ContentError> {
        let layers = image.texture_descriptor.size.depth_or_array_layers;
        if max_layers == 0 || layers > TextureRef::MAX_LAYERS {
            return Err(ContentError::TooManyLayers {
                layers,
                limit: if max_layers == 0 {
                    0
                } else {
                    TextureRef::MAX_LAYERS
                },
                largest: "unknown".to_owned(),
            });
        }
        let invalid = |reason: &str| ContentError::Load {
            path: "block texture array".to_owned(),
            reason: reason.to_owned(),
        };
        let edge = image.width();
        let levels = image.texture_descriptor.mip_level_count;
        if layers == 0
            || !edge.is_power_of_two()
            || edge != image.height()
            || !(1..=edge.ilog2() + 1).contains(&levels)
            || image.texture_descriptor.dimension != TextureDimension::D2
            || image.data_order != TextureDataOrder::LayerMajor
            || !matches!(
                image.texture_descriptor.format,
                TextureFormat::Rgba8UnormSrgb | TextureFormat::Rgba8Unorm
            )
        {
            return Err(invalid(
                "expected square layer-major RGBA8 mip chains",
            ));
        }
        let remaining = layers.saturating_sub(max_layers);
        // The grid stops at one texel per cell, so each mip has the same power-of-two scale.
        let mut side = 1_u32;
        while side * side < remaining.div_ceil(max_layers) {
            side *= 2;
        }
        if edge > max_side / side {
            return Err(invalid(&format!(
                "{side} by {side} pages of edge {edge} exceed the device's {max_side} texel limit"
            )));
        }
        let data = image
            .data
            .as_ref()
            .ok_or_else(|| invalid("missing pixels"))?;
        let texels: u64 = (0..levels)
            .map(|level| u64::from(edge >> level).pow(2))
            .sum();
        if texels
            .checked_mul(u64::from(layers) * TextureArrayBuilder::TEXEL as u64)
            != Some(data.len() as u64)
        {
            return Err(invalid(
                "pixel count does not match the layer and mip counts",
            ));
        }
        Ok(Self {
            edge: edge as usize,
            side: side as usize,
            layers: remaining.min(max_layers) as usize,
        })
    }

    /// Copy whole rows of already filtered mips so no level averages across neighboring cells.
    fn pack(
        &self,
        source: &[u8],
        stride: usize,
    ) -> Result<Vec<u8>, ContentError> {
        // Padding can grow a valid input beyond the address space of a 32-bit client.
        let bytes = stride
            .checked_mul(self.side * self.side * self.layers)
            .ok_or_else(|| ContentError::Load {
                path: "block texture array".to_owned(),
                reason: "packed texture pages exceed addressable memory"
                    .to_owned(),
            })?;
        let layer_bytes = bytes / self.layers;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(bytes).map_err(|error| {
            ContentError::Load {
                path: "block texture array".to_owned(),
                reason: format!(
                    "cannot allocate packed texture pages: {error}"
                ),
            }
        })?;
        pixels.resize(bytes, 0);
        for (index, layer) in source.chunks_exact(stride).enumerate() {
            let cell = index / self.layers;
            let (x, y) = (cell % self.side, cell / self.side);
            let mut base = (index % self.layers) * layer_bytes;
            let mut edge = self.edge;
            let mut mips = layer;
            while !mips.is_empty() {
                let row_bytes = edge * TextureArrayBuilder::TEXEL;
                let pitch = row_bytes * self.side;
                let (level, rest) = mips.split_at(edge * row_bytes);
                for (row, texels) in level.chunks_exact(row_bytes).enumerate() {
                    let start = base + (y * edge + row) * pitch + x * row_bytes;
                    pixels
                        .get_mut(start..start + row_bytes)
                        .expect("validated grid cell")
                        .copy_from_slice(texels);
                }
                base += pitch * edge * self.side;
                edge /= 2;
                mips = rest;
            }
        }
        Ok(pixels)
    }
}

#[cfg(test)]
mod tests {
    use bevy::asset::RenderAssetUsages;
    use bevy::image::Image;
    use bevy::render::render_resource::{
        Extent3d, TextureDimension, TextureFormat, TextureViewDimension,
    };
    use voxel_block::{AnimationMeta, McMeta};

    use super::TexturePages;
    use crate::{ContentError, TextureArrayBuilder};

    /// Put contrasting animation frames on either side of the last addressable layer.
    #[test]
    fn final_frame_crosses_page_boundary() {
        let mut builder = TextureArrayBuilder::default();
        let mut image = Image::new_fill(
            Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[0, 0, 0, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        );
        for i in 0..255 {
            builder
                .push(
                    &format!("block/still_{i}").parse().unwrap(),
                    &image,
                    None,
                )
                .unwrap();
        }
        let id = "block/strip".parse().unwrap();
        image.texture_descriptor.size.height = 8;
        image.data = Some(
            [[255, 0, 0, 255].repeat(16), [0, 0, 255, 255].repeat(16)].concat(),
        );
        let animation = McMeta::builder()
            .animation(AnimationMeta {
                frametime: 1,
                other: Default::default(),
            })
            .build();
        builder.push(&id, &image, Some(&animation)).unwrap();
        let built = builder.finish();
        assert_eq!(built.table.get(&id).unwrap().base_layer, 255);
        assert_eq!(built.animations[255..], [[2, 50]; 2]);
        built
            .check_layers(256)
            .expect_err("a single array would not fit");

        let pages =
            TexturePages::split(built.image.clone(), 256, 4096).unwrap();
        let capacity =
            pages.first.texture_descriptor.size.depth_or_array_layers;
        assert_eq!((256 / capacity, 256 % capacity), (1, 0));
        let tail = pages.rest.unwrap();
        assert_eq!(tail.texture_descriptor.size.depth_or_array_layers, 1);
        assert_eq!(
            tail.texture_view_descriptor.as_ref().unwrap().dimension,
            Some(TextureViewDimension::D2Array)
        );
        for page in [&pages.first, &tail] {
            assert_eq!(page.sampler, built.image.sampler);
            assert_eq!(
                page.texture_descriptor.format,
                TextureFormat::Rgba8UnormSrgb
            );
            assert_eq!(page.texture_descriptor.mip_level_count, 3);
        }
        // Each layer contains 4x4, 2x2 and 1x1, including the two last solid pixels.
        let stride = (16 + 4 + 1) * 4;
        assert_eq!(
            &pages.first.data.as_ref().unwrap()[255 * stride..],
            &[255, 0, 0, 255].repeat(21)
        );
        assert_eq!(tail.data.as_ref().unwrap(), &[0, 0, 255, 255].repeat(21));
        assert_eq!(
            [pages.first.data.unwrap(), tail.data.unwrap()].concat(),
            built.image.data.unwrap()
        );
    }

    /// Avoid copying or rewriting a fitting upload, and reject malformed data before slicing.
    #[test]
    fn fitting_arrays_keep_their_upload_and_invalid_chains_are_rejected() {
        let mut builder = TextureArrayBuilder::default();
        let image = Image::new_fill(
            Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[10, 20, 30, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        );
        for name in ["block/a", "block/b"] {
            builder.push(&name.parse().unwrap(), &image, None).unwrap();
        }
        let upload = builder.finish().image;
        let expected = upload.clone();
        let address = upload.data.as_ref().unwrap().as_ptr();
        let pages = TexturePages::split(upload, 2, 2).unwrap();
        assert!(pages.rest.is_none());
        assert_eq!(pages.first.data.as_ref().unwrap().as_ptr(), address);
        assert_eq!(pages.first, expected);

        let mut truncated = pages.first;
        truncated.data.as_mut().unwrap().pop();
        TexturePages::split(truncated, 1, 2).expect_err("truncated mip chain");
        let lone = TexturePages::split(
            TextureArrayBuilder::default().finish().image,
            1,
            1,
        )
        .unwrap();
        assert_eq!(
            lone.first.texture_view_descriptor.unwrap().dimension,
            Some(TextureViewDimension::D2Array)
        );
    }

    /// The largest legal pack keeps every row of every mip, including the final 1x1 cells.
    #[test]
    fn packed_pages_preserve_every_mip_up_to_the_vertex_limit() {
        let mut builder = TextureArrayBuilder::default();
        for i in 0..4096_u16 {
            let [lo, hi] = i.to_le_bytes();
            let image = Image::new(
                Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                (0..16).flat_map(|pixel| [lo, hi, pixel, 255]).collect(),
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::all(),
            );
            builder
                .push(
                    &format!("block/swatch_{i}").parse().unwrap(),
                    &image,
                    None,
                )
                .unwrap();
        }
        let mut image = builder.finish().image;
        TexturePages::split(image.clone(), 0, 16)
            .expect_err("zero layer capacity");
        TexturePages::split(image.clone(), 4096, 3)
            .expect_err("first page too wide");
        TexturePages::split(image.clone(), 256, 15)
            .expect_err("packed grid too wide");
        let pages = TexturePages::split(image.clone(), 256, 16).unwrap();
        let grid = pages.rest.unwrap();
        assert_eq!(grid.width(), 16);
        assert_eq!(grid.height(), 16);
        assert_eq!(grid.texture_descriptor.size.depth_or_array_layers, 256);
        assert_eq!(grid.texture_descriptor.mip_level_count, 3);
        let stride = (16 + 4 + 1) * 4;
        let source = image.data.as_ref().unwrap();
        assert_eq!(pages.first.data.unwrap(), source[..256 * stride]);
        let packed = grid.data.unwrap();
        assert_eq!(packed.len(), 256 * 16 * stride);
        for (i, original) in source.chunks_exact(stride).enumerate().skip(256) {
            // The first overflow page occupies (0, 0), the fifteenth occupies (2, 3).
            let cell = i / 256 - 1;
            let mut start = (i % 256) * stride * 16;
            let mut restored = Vec::new();
            for edge in [4, 2, 1] {
                for y in 0..edge {
                    let row = (cell / 4 * edge + y) * 4 * edge;
                    let at = start + (row + cell % 4 * edge) * 4;
                    restored.extend_from_slice(&packed[at..at + edge * 4]);
                }
                start += edge * edge * 16 * 4;
            }
            assert_eq!(restored, original, "logical layer {i}");
        }
        image.texture_descriptor.size.depth_or_array_layers += 1;
        image.data.as_mut().unwrap().extend(vec![0; stride]);
        assert!(matches!(
            TexturePages::split(image, 8192, 16),
            Err(ContentError::TooManyLayers {
                layers: 4097,
                limit: 4096,
                ..
            })
        ));
    }
}
