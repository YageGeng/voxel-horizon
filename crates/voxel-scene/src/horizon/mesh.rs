//! One indexed draw per distant tile. Keep all positions tile-relative so
//! neighboring cells remain distinct when the player travels far from spawn.
use bevy::{
    asset::RenderAssetUsages,
    mesh::{AttributeQuantization, Indices, PrimitiveTopology},
    platform::collections::HashMap,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use voxel_block::{BiomeTint, BlockId, BlockRegistry};
use voxel_chunk::Biome;
use voxel_render::HeightPatch;
use voxel_world::{
    Canopy, DistantResolution, DistantTile, DistantTree, Generator,
};

// Keep the vertex alpha contract in sync with shaders/horizon_kind.wesl.
// Natural ground stores water coverage separately in the pigment texture.
pub(super) const GROUND: f32 = 0.;
pub(super) const CANOPY: f32 = 1.;
// The vertex stage resolves a textured wall to this untextured fragment code.
const WALL: f32 = 2.;
pub(super) const LAMP: f32 = WALL + 1.;
pub(super) const LAMP_MAX: f32 = LAMP + 1.;
pub(super) const TEXTURED_WALL: f32 = LAMP_MAX + 1.;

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
    /// Resolve the face tint together with its texture layer. Untinted construction
    /// blocks such as stone carry their color in the texture rather than in the paint.
    pub(super) fn paint(
        &self,
        state: BlockId,
        biome: Biome,
        tree: bool,
    ) -> (Vec4, u16) {
        let mut paint = voxel_block::Paint::default();
        let mut layer = 0;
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
                    layer = face.texture.base_layer;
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
        // Color texture alpha stores water coverage. Tree vertices use their
        // own fourth channel to bypass the ground texture entirely.
        let color =
            color.extend(if tree || paint.biome == Some(BiomeTint::Water) {
                CANOPY
            } else {
                GROUND
            });
        (color, layer)
    }

    /// Expand the pack's rock bands once so the shader can sample by height on steep walls.
    pub(super) fn strata(&self) -> Image {
        let bands = self.generator.0.strata();
        let mut data = Vec::with_capacity(bands.len().max(1) * 4);
        for state in bands {
            let (color, _) = self.paint(*state, Biome::Badlands, false);
            data.extend(
                Srgba::from(LinearRgba::from_vec4(color)).to_u8_array(),
            );
        }
        // A pack with no strata never sets the coverage bit but still needs a valid binding.
        if data.is_empty() {
            data.extend([0; 4]);
        }
        Image::new(
            Extent3d {
                width: bands.len().max(1) as u32,
                height: 1,
                ..default()
            },
            TextureDimension::D2,
            data,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        )
    }

    /// Sample one natural tile without touching the client's authoritative chunk map.
    pub(super) fn build(
        &self,
        key: IVec2,
        resolution: DistantResolution,
    ) -> Option<super::BuiltTile> {
        let tile = self.generator.0.sample_horizon(key, resolution)?;
        let mut mesh = Geometry::with_capacity(&tile);
        let grid = Ground { tile: &tile };
        let surface = grid.paint(self);
        grid.append(&mut mesh);
        // Only the fixed four-block lattice feeds the shared shadow map.
        let stride =
            (DistantTile::STEP / resolution.step()).cast_unsigned() as usize;
        let patch = tile
            .points
            .chunks_exact(resolution.side())
            .step_by(stride)
            .take(HeightPatch::SIDE)
            .flat_map(|row| row.iter().step_by(stride).take(HeightPatch::SIDE))
            .map(|point| (point.height + 1, point.canopy_height))
            .collect();
        let mut palette: HashMap<_, _> = HashMap::default();
        for tree in tile.trees {
            let mut pigment = |state| {
                *palette
                    .entry((state, tree.biome))
                    .or_insert_with(|| self.paint(state, tree.biome, true).0)
            };
            mesh.tree(
                tree,
                pigment(tree.bark),
                pigment(tree.leaves),
                pigment(tree.cap),
            );
        }
        // Compact natural pigments and local half-block morph deltas. Landmarks
        // retain float payloads because their texture layer may exceed 2048.
        let mut mesh = Mesh::from(mesh);
        mesh.quantize_colors(AttributeQuantization::Float16)
            .expect("four-channel horizon payload");
        Some(super::BuiltTile {
            mesh,
            patch,
            surface,
        })
    }
}

/// The fine grid is a subdivision of the ridge mesh, including its alternating diagonals.
struct Ground<'a> {
    tile: &'a DistantTile,
}

impl Ground<'_> {
    /// Every second fine point is the exact coarse pigment. Keep a single
    /// square layer and let the transition shader filter that nested lattice.
    fn paint(&self, painter: &Painter<'_>) -> Vec<u8> {
        let mut palette: HashMap<_, _> = HashMap::default();
        let mut data = Vec::with_capacity(self.tile.points.len() * 4);
        for point in &self.tile.points {
            let pixel = palette
                .entry((point.state, point.biome))
                .or_insert_with(|| {
                    let (color, _) =
                        painter.paint(point.state, point.biome, false);
                    // Alpha carries water coverage only; red rock has its own vertex mask.
                    Srgba::from(LinearRgba::from_vec4(color)).to_u8_array()
                });
            data.extend(*pixel);
        }
        data
    }

    /// Find the two parent endpoints under an inserted vertex. Center vertices
    /// follow the parent diagonal rather than the average of all four corners.
    fn parents(&self, x: usize, z: usize) -> [usize; 2] {
        let side = self.tile.resolution.side();
        let index = z * side + x;
        let offset = match (x % 2, z % 2) {
            _ if self.tile.resolution == DistantResolution::Coarse => 0,
            (1, 0) => 1,
            (0, 1) => side,
            (1, 1) if (x / 2 + z / 2).is_multiple_of(2) => side - 1,
            (1, 1) => side + 1,
            _ => 0,
        };
        [index - offset, index + offset]
    }

    /// Carry the parent elevation and both rock masks to the continuous distance fade.
    fn append(&self, mesh: &mut Geometry) {
        let side = self.tile.resolution.side();
        let step = self.tile.resolution.step() as f32;
        let fine = self.tile.resolution == DistantResolution::Fine;
        for (index, point) in self.tile.points.iter().enumerate() {
            let (x, z) = (index % side, index / side);
            let [a, b] = self.parents(x, z).map(|i| {
                self.tile.points.get(i).expect("parent grid endpoint")
            });
            let parent = (a.height + b.height) as f32 * 0.5 + 1.;
            let bands =
                (u8::from(a.stratified) + u8::from(b.stratified)) as f32 * 0.5;
            // Keep the shared perimeter on the parent edge even during a teleport,
            // when a coarse neighbor may remain resident for several worker frames.
            let boundary = x == 0 || z == 0 || x + 1 == side || z + 1 == side;
            let height = if boundary {
                parent
            } else {
                (point.height + 1) as f32
            };
            mesh.positions
                .push([x as f32 * step, height, z as f32 * step]);
            // Relative offsets preserve half-block midpoints even high above sea level.
            mesh.colors.push([
                parent - height,
                bands,
                u8::from(point.stratified) as f32,
                GROUND,
            ]);
            if x > 0 && z > 0 {
                // Fine even cells must run NW-SE and odd ones NE-SW to divide both parent diagonals exactly.
                let i = index as u32;
                let (a, b, c) = (i - side as u32 - 1, i - side as u32, i - 1);
                mesh.indices.extend(if (x + z).is_multiple_of(2) != fine {
                    [a, c, b, b, c, i]
                } else {
                    [a, c, i, a, i, b]
                });
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Geometry {
    positions: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

impl Geometry {
    const BOUGHS: usize = 5;

    /// Preserve the real voxel silhouette. A slight inset gives lamps a recoverable
    /// center for subpixel expansion in the vertex shader without adding another attribute.
    pub(super) fn landmark_face(
        &mut self,
        local: IVec3,
        face: voxel_block::Face,
        color: Vec4,
    ) {
        let (right, up) = face.basis();
        let radius = if (LAMP..=LAMP_MAX).contains(&color.w) {
            0.495
        } else {
            0.5
        };
        let center = local.as_vec3()
            + Vec3::splat(0.5)
            + face.normal().as_vec3() * radius;
        let start = self.positions.len() as u32;
        for offset in [-right - up, right - up, right + up, -right + up] {
            self.positions.push((center + offset * radius).to_array());
            self.colors.push(color.to_array());
        }
        self.indices.extend([
            start,
            start + 1,
            start + 2,
            start,
            start + 2,
            start + 3,
        ]);
    }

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
        let indices = (tile.resolution.side() - 1).pow(2) * 6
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
            // Short undercuts read as separate boughs against a bright ridge.
            Canopy::Spire => &[
                (0.30, 0.94),
                (0.37, 0.85),
                (0.44, 0.53),
                (0.45, 0.87),
                (0.53, 0.71),
                (0.60, 0.42),
                (0.61, 0.72),
                (0.74, 0.36),
                (0.75, 0.54),
                (0.86, 0.22),
                (0.88, 0.34),
                (1.06, 0.08),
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
                // Break the square silhouette with seed-stable outer branch tips.
                + Vec3::new(heading.cos(), 0., heading.sin()) * (size * (0.64 + 0.12 * jitter));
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
        let mut mesh = Self::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Self::ATTRIBUTE_POSITION, source.positions)
        .with_inserted_attribute(Self::ATTRIBUTE_COLOR, source.colors)
        .with_inserted_indices(Indices::U32(source.indices))
        .with_computed_area_weighted_normals();
        // Keep positions exact on tile edges. Octahedral normals and narrow indices
        // recover the extra memory used by the denser terrain around the player.
        mesh.compress_indices();
        mesh.compress_normals().expect("generated float normals");
        mesh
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
        let tile = generator
            .0
            .sample_horizon(key, DistantResolution::Coarse)
            .unwrap();
        assert!(!tile.trees.is_empty());
        let super::super::BuiltTile { mesh, surface, .. } =
            painter.build(key, DistantResolution::Coarse).unwrap();
        let Some(VertexAttributeValues::Float16x4(colors)) =
            mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            unreachable!("horizon vertex payloads")
        };
        let (ground, crowns) = colors.split_at(tile.points.len());
        let pixels = surface;
        // Ground pigment is no longer a barycentric interpolation of three colors.
        for ((point, color), texel) in tile
            .points
            .iter()
            .zip(ground)
            .zip(pixels.as_chunks::<4>().0)
        {
            let (value, _) = painter.paint(point.state, point.biome, false);
            assert_eq!(
                *texel,
                Srgba::from(LinearRgba::from_vec4(value)).to_u8_array()
            );
            // Coarse samples have no displacement toward a parent.
            assert!(color[0].to_f32().abs() < f32::EPSILON);
        }
        assert!(!crowns.is_empty());
        assert!(
            crowns
                .iter()
                .all(|c| (c[3].to_f32() - CANOPY).abs() < f32::EPSILON)
        );
        let Some(Indices::U16(indices)) = mesh.indices() else {
            unreachable!("a wooded tile fits 16-bit indices")
        };
        assert_eq!(colors.len(), colors.capacity());
        assert_eq!(indices.len(), indices.capacity());
    }

    /// Every interpolated edge midpoint and packed coarse texel must match
    /// the unrefined tile while a neighbor is waiting on its replacement.
    #[test]
    fn fine_mesh_lands_on_coarse_edges_and_keeps_coarse_paint() {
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
        let key = IVec2::new(-5, 2);
        let fine = painter.build(key, DistantResolution::Fine).unwrap();
        let coarse = painter.build(key, DistantResolution::Coarse).unwrap();
        let fine_side = DistantResolution::Fine.side();
        let side = DistantTile::SIDE;
        // Validate every texel that the shader's strided textureLoad can reach.
        assert_eq!(fine.surface.len(), fine_side * fine_side * 4);
        assert_eq!(coarse.surface.len(), side * side * 4);
        let nested = fine
            .surface
            .chunks_exact(fine_side * 4)
            .step_by(2)
            .flat_map(|row| row.as_chunks::<4>().0.iter().step_by(2));
        assert!(nested.eq(coarse.surface.as_chunks::<4>().0.iter()));
        let positions = |mesh: &Mesh, i: usize| {
            let Some(VertexAttributeValues::Float32x3(p)) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                unreachable!()
            };
            Vec3::from_array(p[i])
        };
        // Recover every parent diagonal from its real index buffer. The signed
        // half-float offset must put each new center exactly on that segment.
        let Some(VertexAttributeValues::Float16x4(payload)) =
            fine.mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            unreachable!()
        };
        let indices: Vec<_> = coarse
            .mesh
            .indices()
            .unwrap()
            .iter()
            .take(6 * (side - 1).pow(2))
            .collect();
        for (i, quad) in indices.as_chunks::<6>().0.iter().enumerate() {
            let (left, right) = quad.split_at(3);
            let endpoints: Vec<_> = left
                .iter()
                .filter(|v| right.contains(v))
                .map(|&v| positions(&coarse.mesh, v).y)
                .collect();
            assert_eq!(endpoints.len(), 2);
            let x = 2 * (i % (side - 1)) + 1;
            let z = 2 * (i / (side - 1)) + 1;
            let index = z * fine_side + x;
            let target =
                positions(&fine.mesh, index).y + payload[index][0].to_f32();
            assert!(
                (target - (endpoints[0] + endpoints[1]) * 0.5).abs()
                    < f32::EPSILON
            );
        }
        for (base, stride, start, step) in [
            (0, 1, 0, 1),
            (0, fine_side, 0, side),
            (fine_side - 1, fine_side, side - 1, side),
            (fine_side * (fine_side - 1), 1, side * (side - 1), 1),
        ] {
            for i in 0..side - 1 {
                let left = positions(&coarse.mesh, start + i * step);
                let right = positions(&coarse.mesh, start + (i + 1) * step);
                assert_eq!(positions(&fine.mesh, base + 2 * i * stride), left);
                assert_eq!(
                    positions(&fine.mesh, base + (2 * i + 1) * stride),
                    left.midpoint(right)
                );
            }
        }
    }
}
