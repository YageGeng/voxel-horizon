//! One indexed draw per distant tile. Keep all positions tile-relative so
//! neighboring cells remain distinct when the player travels far from spawn.
use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    platform::collections::HashMap,
    prelude::*,
};
use voxel_block::{BiomeTint, BlockId, BlockRegistry};
use voxel_chunk::Biome;
use voxel_render::HeightPatch;
use voxel_world::{Canopy, DistantTile, DistantTree, Generator};

const _: () = assert!(
    DistantTile::STEP as usize == HeightPatch::STEP
        && DistantTile::SIDE == HeightPatch::SIDE + 1
);

/// A worker borrows the world's immutable registry and biome palette.
pub(super) struct Painter<'a> {
    pub blocks: &'a BlockRegistry,
    pub generator: &'a Generator,
}

impl Painter<'_> {
    /// Match the top paint and the shader's mix of species and regional colors.
    /// Alpha distinguishes ground, wood and water without another attribute.
    fn color(&self, state: BlockId, biome: Biome, tree: bool) -> Vec4 {
        let mut paint = voxel_block::Paint::default();
        self.blocks
            .state(state)
            .for_each_face_group(IVec3::ZERO, |faces| {
                let face = if tree {
                    faces.first()
                } else {
                    faces
                        .iter()
                        .find(|f| f.normal.y > 0.99)
                        .or_else(|| faces.first())
                };
                if let Some(face) = face {
                    paint = self.blocks.paint(face.paint);
                }
            });
        let linear = |[r, g, b]: [u8; 3]| {
            LinearRgba::from(Srgba::rgb_u8(r, g, b))
                .to_vec4()
                .truncate()
        };
        let mut color = linear(paint.tint);
        if let Some(palette) = self.generator.config().biome_colors.as_ref() {
            let tint = palette[biome];
            color = match paint.biome {
                Some(BiomeTint::Grass | BiomeTint::Turf) => linear(tint.grass),
                Some(BiomeTint::Foliage) => {
                    color.lerp(linear(tint.foliage), 0.11)
                },
                Some(BiomeTint::Water) => {
                    linear(tint.water) * Vec3::new(0.52, 0.74, 0.55)
                },
                None => color,
            };
        }
        color.extend(if tree {
            1.
        } else if paint.biome == Some(BiomeTint::Water) {
            2.
        } else {
            0.
        })
    }

    /// Sample one natural tile without touching the client's authoritative chunk map.
    pub(super) fn build(&self, key: IVec2) -> Option<super::BuiltTile> {
        let tile = self.generator.0.distant_tile(key)?;
        let mut mesh = Geometry::with_capacity(&tile);
        // The face and output alpha depend on the tree flag as well as material.
        let mut palette: HashMap<_, _> = HashMap::default();
        let mut color = |state, biome, tree| {
            *palette
                .entry((state, biome, tree))
                .or_insert_with(|| self.color(state, biome, tree))
        };
        let side = DistantTile::SIDE as u32;
        for (i, point) in tile.points.iter().enumerate() {
            let i = i as u32;
            let (x, z) = (i % side, i / side);
            let step = DistantTile::STEP as f32;
            mesh.positions.push([
                x as f32 * step,
                (point.height + 1) as f32,
                z as f32 * step,
            ]);
            mesh.colors
                .push(color(point.state, point.biome, false).to_array());
            if x > 0 && z > 0 {
                // Alternate the diagonal to avoid a directional bias on mountain slopes.
                let (a, b, c) = (i - side - 1, i - side, i - 1);
                mesh.indices.extend(if (x + z) % 2 == 0 {
                    [a, c, b, b, c, i]
                } else {
                    [a, c, i, a, i, b]
                });
            }
        }

        for tree in tile.trees {
            let bark = color(tree.bark, tree.biome, true);
            let leaf = color(tree.leaves, tree.biome, true);
            let cap = color(tree.cap, tree.biome, true);
            mesh.tree(tree, bark, leaf, cap);
        }
        // Meshes share their high edge; texels have a single half-open owner.
        let patch = tile
            .points
            .as_chunks::<{ DistantTile::SIDE }>()
            .0
            .iter()
            .take(HeightPatch::SIDE)
            .flat_map(|row| row.iter().take(HeightPatch::SIDE))
            .map(|point| (point.height + 1, point.canopy_height))
            .collect();
        Some((mesh.into(), patch))
    }
}

struct Geometry {
    positions: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

impl Geometry {
    const BOUGHS: usize = 5;

    /// Every tree has a stem, a profiled crown and three rings per outer bough.
    /// Each connected stack has one fewer side band than rings, plus one cap.
    fn with_capacity(tile: &DistantTile) -> Self {
        let rings: usize = tile
            .trees
            .iter()
            .map(|tree| 2 + Self::profile(tree.canopy).len() + Self::BOUGHS * 3)
            .sum();
        let stacks = tile.trees.len() * (Self::BOUGHS + 1);
        let vertices = tile.points.len() + rings * 4;
        let indices = (DistantTile::SIDE - 1).pow(2) * 6
            + (rings - stacks) * 24
            + stacks * 6;
        Self {
            positions: Vec::with_capacity(vertices),
            colors: Vec::with_capacity(vertices),
            indices: Vec::with_capacity(indices),
        }
    }

    /// Return the sequence of relative heights and widths for this crown.
    fn profile(canopy: Canopy) -> &'static [(f32, f32)] {
        match canopy {
            Canopy::Palm => {
                &[(0.86, 0.24), (0.94, 0.42), (1.01, 0.55), (1.17, 0.12)]
            },
            Canopy::Spire => &[
                (0.30, 0.96),
                (0.42, 0.74),
                (0.46, 0.86),
                (0.61, 0.54),
                (0.65, 0.65),
                (0.79, 0.32),
                (0.83, 0.45),
                (1.06, 0.10),
            ],
            Canopy::Flat => {
                &[(0.77, 0.47), (0.83, 0.99), (0.99, 0.93), (1.09, 0.47)]
            },
            Canopy::Weeping => {
                &[(0.19, 0.9), (0.78, 0.95), (0.95, 0.78), (1.12, 0.40)]
            },
            Canopy::Broad => &[
                (0.48, 0.56),
                (0.60, 0.87),
                (0.84, 0.90),
                (0.97, 0.67),
                (1.15, 0.39),
            ],
        }
    }

    /// Emit the stem, stepped crown and detached boughs in tile-local space.
    fn tree(&mut self, tree: DistantTree, bark: Vec4, leaf: Vec4, cap: Vec4) {
        let (radius, height, reach) = tree.dimensions.into();
        let base = tree.base.as_vec3() + Vec3::new(0.5, 0., 0.5);
        // Tuck the stem under the interpolated slope. A second short
        // ring at each whorl keeps a stepped outline at grazing angles.
        let profile = Self::profile(tree.canopy);
        let start = self.positions.len() as u32;
        self.ring(base - Vec3::Y * 6., radius, bark);
        let first = profile.first().expect("nonempty crown profile").0 * height;
        self.ring(
            base + Vec3::Y * first + tree.lean * (first / height).powi(2),
            radius * 0.65,
            bark,
        );
        // Upper leaves catch light; denser lower whorls darken the silhouette.
        let phase =
            (tree.seed >> 40) as f32 * (std::f32::consts::TAU / 16_777_216.);
        for (i, &(lift, width)) in profile.iter().enumerate() {
            let pigment = if lift >= 0.83 { cap } else { leaf };
            let light = (lift * 0.67 + 0.39).clamp(0.57, 1.);
            let color = (pigment.truncate() * light).extend(pigment.w);
            let heading = phase + i as f32 * 2.399_963;
            let lateral = Vec3::new(heading.cos(), 0., heading.sin())
                * (reach * width * 0.16);
            let center = base
                + Vec3::Y * (height * lift)
                + tree.lean * lift.powi(2)
                + lateral;
            self.ring(center, (reach * width * 0.66).max(0.74), color);
        }
        self.close(start);
        // A few off-center boughs approximate the uneven tips of the
        // recursive canopy. Tree-local noise prevents a regimented grove.
        for i in 0..Self::BOUGHS {
            let heading = phase + i as f32 * 2.399_963;
            let jitter = ((tree.seed >> (i * 8)) & 255) as f32 / 255.;
            let t = (i as f32 + jitter) * 0.2;
            let (lift, width, depth) = match tree.canopy {
                Canopy::Palm => (0.98 - 0.06 * jitter, 0.98, 0.084),
                Canopy::Spire => (0.37 + 0.5 * t, 1. - 0.6 * t, 0.075),
                Canopy::Flat => (0.95 + 0.09 * jitter, 0.9, 0.10),
                Canopy::Broad => (0.76 + 0.24 * jitter, 0.93, 0.17),
                Canopy::Weeping => (0.59 + 0.12 * jitter, 0.96, 0.32),
            };
            let size = width * reach;
            let center = base
                + tree.lean * lift * lift
                + Vec3::Y * (height * lift)
                + Vec3::new(heading.cos(), 0., heading.sin()) * (size * 0.62);
            let tip = self.positions.len() as u32;
            let span = Vec3::Y * (height * depth);
            self.ring(center - span, size * 0.28, leaf);
            self.ring(center + span * 0.58, size * 0.29, leaf);
            self.ring(center + span, size * 0.2, cap);
            self.close(tip);
        }
    }

    /// Clockwise in XZ, so the top face points up in Bevy's right-handed world.
    fn ring(&mut self, center: Vec3, radius: f32, color: Vec4) {
        for (x, z) in [(-1., -1.), (-1., 1.), (1., 1.), (1., -1.)] {
            self.positions.push(
                (center + Vec3::new(x * radius, 0., z * radius)).to_array(),
            );
            self.colors.push(color.to_array());
        }
    }

    /// Stitch consecutive square rings, closing the crown with a single cap.
    fn close(&mut self, start: u32) {
        let top = self.positions.len() as u32 - 4;
        for band in (start..top).step_by(4) {
            for side in 0..4 {
                let a = band + side;
                let b = band + ((side + 1) % 4);
                self.indices.extend([a, b, a + 4, b, b + 4, a + 4]);
            }
        }
        self.indices
            .extend([top, top + 1, top + 2, top, top + 2, top + 3]);
    }
}

impl From<Geometry> for Mesh {
    /// Keep the mesh on the GPU after upload. Full-resolution chunks own gameplay data.
    fn from(source: Geometry) -> Self {
        Self::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Self::ATTRIBUTE_POSITION, source.positions)
        .with_inserted_attribute(Self::ATTRIBUTE_COLOR, source.colors)
        .with_inserted_indices(Indices::U32(source.indices))
        .with_computed_area_weighted_normals()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    /// A complete, wooded tile must keep both its ground palette and tree alpha
    /// while allocating each vertex and index buffer at its final length.
    #[test]
    fn horizon_mesh_preserves_paint_and_reserves_exact_topology() {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let generator =
            Generator::from_settings(&rules.worldgen, &rules.blocks.0, None)
                .unwrap();
        let painter = Painter {
            blocks: &rules.blocks.0,
            generator: &generator,
        };
        let key = IVec2::new(-1, 0);
        let tile = generator.0.distant_tile(key).unwrap();
        assert!(!tile.trees.is_empty());
        let (mesh, _) = painter.build(key).unwrap();
        let Some(VertexAttributeValues::Float32x4(colors)) =
            mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            unreachable!("distant meshes store linear RGBA")
        };
        let (ground, crowns) = colors.split_at(tile.points.len());
        for (point, color) in tile.points.iter().zip(ground) {
            assert_eq!(
                *color,
                painter.color(point.state, point.biome, false).to_array()
            );
        }
        assert!(!crowns.is_empty());
        assert!(crowns.iter().all(|c| (c[3] - 1.).abs() < f32::EPSILON));
        let Some(Indices::U32(indices)) = mesh.indices() else {
            unreachable!("distant meshes use u32 indices")
        };
        assert_eq!(colors.len(), colors.capacity());
        assert_eq!(indices.len(), indices.capacity());
    }
}
