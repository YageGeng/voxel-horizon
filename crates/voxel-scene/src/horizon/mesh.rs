//! One indexed draw per distant tile. Keep all positions tile-relative so
//! neighboring cells remain distinct when the player travels far from spawn.
use bevy::{
    asset::RenderAssetUsages,
    mesh::{AttributeQuantization, Indices, PrimitiveTopology},
    platform::collections::HashMap,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    shape::{Aabb3d, IntersectsVolume},
};
use typed_builder::TypedBuilder;
use voxel_block::{BiomeTint, BlockId, BlockRegistry};
use voxel_chunk::{Biome, Chunk, ChunkPos};
use voxel_render::HeightPatch;
use voxel_world::{
    Canopy, DistantResolution, DistantTile, DistantTree, Generator, Rock,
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
    /// Natural ground uses the cycle mean. Landmarks sample the current frame on the GPU.
    pub albedos: &'a [[u8; 3]],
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

    /// Reproduce the voxel's linear texture-times-paint product, preserving water coverage.
    fn ground_color(&self, state: BlockId, biome: Biome) -> Vec4 {
        let (tint, layer) = self.paint(state, biome, false);
        if tint.w > GROUND {
            return tint;
        }
        if let Some(&[r, g, b]) = self.albedos.get(usize::from(layer)) {
            return tint * LinearRgba::from(Srgba::rgb_u8(r, g, b)).to_vec4();
        }
        // Texture-free scenes still need a visible host instead of the
        // white multiplier of untinted rock and gravel cube faces.
        let config = self.generator.config();
        let name = &self.blocks.block_of(state).name;
        let regional = config
            .geology
            .as_ref()
            .is_some_and(|g| name.namespace() == g.namespace);
        if (regional || *name == config.blocks.stone)
            && let Some(key) = name
                .path()
                .strip_suffix("_raw")
                .or_else(|| name.path().strip_suffix("_gravel"))
            && let Ok(rock) = Rock::try_from(key)
        {
            let [r, g, b] = rock.srgb();
            return LinearRgba::from(Srgba::rgb_u8(r, g, b))
                .to_vec4()
                .with_w(GROUND);
        }
        tint
    }

    /// Use the same raw surface on both sides of each interpolated rock cut.
    pub(super) fn rock_colors(&self) -> [Vec4; Rock::ALL.len()] {
        let geology = self.generator.config().geology.as_ref();
        Rock::ALL.map(|rock| {
            if let Some(config) = geology {
                let name = format!("{}:{}_raw", config.namespace, rock.key());
                if let Some(state) = self.blocks.state_by_name(&name) {
                    return self
                        .ground_color(state, Biome::RockyMountain)
                        .with_w(1.);
                }
            }
            let [r, g, b] = rock.srgb();
            LinearRgba::from(Srgba::rgb_u8(r, g, b)).to_vec4()
        })
    }

    /// Expand the pack's rock bands once so the shader can sample by height on steep walls.
    pub(super) fn strata(&self) -> Image {
        let bands = self.generator.0.strata();
        let mut data = Vec::with_capacity(bands.len().max(1) * 4);
        for state in bands {
            // Terracotta bands must agree with an isolated top of the same material.
            let color = self.ground_color(*state, Biome::Badlands);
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
        // Both arrays use the same samples and must outlive the worker's tile.
        let rocks = grid.rock_data();
        // Only the heights, band flags and tree parameters are needed to restore a clipped tile.
        let mut shape = TileShape::from(&tile);
        shape.append(&mut mesh);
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
            let colors = [tree.bark, tree.leaves, tree.cap].map(&mut pigment);
            let first = mesh.indices.len() / 3;
            let start = mesh.positions.len();
            mesh.tree(tree, colors);
            // Keep one box per crown. A neighboring upload only has to inspect touching trees.
            let bounds = Aabb3d::from_point_cloud(
                Vec3::NEG_Y * super::proxies::CROWN_DROP,
                mesh.positions
                    .iter()
                    .skip(start)
                    .copied()
                    .map(Vec3::from_array),
            );
            shape.trees.push(
                Crown::builder()
                    .tree(tree)
                    .colors(colors)
                    .first(first)
                    .bounds(bounds)
                    .build(),
            );
        }
        let mesh = mesh.natural();
        let canopies = super::proxies::Canopies::prepare(shape, &mesh, key);
        Some(
            super::BuiltTile::builder()
                .mesh(mesh)
                .canopies(canopies)
                .patch(patch)
                .surface(surface)
                .rocks(rocks)
                .build(),
        )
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
                    // Resolve a logical layer once per surface/biome pair, never per fragment.
                    let color = painter.ground_color(point.state, point.biome);
                    // Alpha carries water coverage only; red rock has its own vertex mask.
                    Srgba::from(LinearRgba::from_vec4(color)).to_u8_array()
                });
            data.extend(*pixel);
        }
        data
    }

    /// Pack two biased interfaces, three four-bit palette slots and a bare-rock flag as RGBA16Uint.
    fn rock_data(&self) -> Vec<u8> {
        // A cut one block below the floor keeps the entire world above it, even at minimum Y.
        const LOW: i32 = ChunkPos::MIN_Y * Chunk::SIZE - 1;
        const HIGH: i32 = ChunkPos::MAX_Y * Chunk::SIZE - 1;
        // horizon.wesl subtracts this bias as a literal 1.0; keep both in step.
        const _: () =
            assert!(LOW == -1, "update the rock bias in horizon.wesl");
        const _: () = assert!(Rock::ALL.len() <= 16);
        let mut data = Vec::with_capacity(self.tile.points.len() * 8);
        for point in &self.tile.points {
            let Some(rock) = point.rock else {
                data.extend([0; 8]);
                continue;
            };
            let [upper, lower] = rock.cuts.map(|y| {
                u16::try_from(y.clamp(LOW, HIGH) - LOW)
                    .expect("biased world height fits one channel")
            });
            let [top, middle, bottom] = rock.rocks.map(|r| r as u16);
            let packed = top | (middle << 4) | (bottom << 8);
            for channel in [upper, lower, packed, 1] {
                data.extend(channel.to_le_bytes());
            }
        }
        data
    }
}

/// Original source for a tree, including the triangle offset in its tile's single draw.
#[derive(TypedBuilder)]
struct Crown {
    tree: DistantTree,
    colors: [Vec4; 3],
    first: usize,
    bounds: Aabb3d,
}

/// Replay a rare changed overlap without retaining the uploaded vertex and index buffers.
pub(super) struct TileShape {
    resolution: DistantResolution,
    points: Vec<(i16, bool)>,
    trees: Vec<Crown>,
}

impl From<&DistantTile> for TileShape {
    /// The mesh only uses the ground elevation and band bit, not the full geological samples.
    fn from(tile: &DistantTile) -> Self {
        Self {
            resolution: tile.resolution,
            points: tile
                .points
                .iter()
                .map(|p| {
                    (
                        i16::try_from(p.height)
                            .expect("world elevation fits i16"),
                        p.stratified,
                    )
                })
                .collect(),
            trees: Vec::with_capacity(tile.trees.len()),
        }
    }
}

impl TileShape {
    /// The full tile is needed again only when another batch cuts a resident face.
    pub(super) fn restore(&self) -> Mesh {
        let mut mesh = Geometry::default();
        self.append(&mut mesh);
        for crown in &self.trees {
            mesh.tree(crown.tree, crown.colors);
        }
        mesh.natural()
    }

    /// Only compare the bounds and index range of trees, excluding the much larger ground.
    pub(super) fn bounds(&self, origin: Vec3) -> Option<(Aabb3d, usize)> {
        let mut bounds =
            self.trees.iter().map(|c| c.bounds).reduce(|a, b| {
                Aabb3d::from_min_max(a.min.min(b.min), a.max.max(b.max))
            })?;
        bounds.min += Vec3A::from(origin);
        bounds.max += Vec3A::from(origin);
        Some((bounds, self.trees.first()?.first))
    }

    /// Regenerate only trees in the common volume, in the same order as the original mesh.
    pub(super) fn touching(
        &self,
        region: Aabb3d,
    ) -> impl Iterator<Item = (usize, Mesh)> + '_ {
        self.trees
            .iter()
            .filter(move |c| c.bounds.intersects(&region))
            .map(|c| {
                let mut mesh = Geometry::default();
                mesh.tree(c.tree, c.colors);
                (c.first, mesh.natural())
            })
    }

    /// Find the two parent endpoints under an inserted vertex. Center vertices
    /// follow the parent diagonal rather than the average of all four corners.
    fn parents(&self, x: usize, z: usize) -> [usize; 2] {
        let side = self.resolution.side();
        let index = z * side + x;
        let offset = match (x % 2, z % 2) {
            _ if self.resolution == DistantResolution::Coarse => 0,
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
        let side = self.resolution.side();
        let step = self.resolution.step() as f32;
        let fine = self.resolution == DistantResolution::Fine;
        for (index, point) in self.points.iter().enumerate() {
            let (x, z) = (index % side, index / side);
            let [a, b] = self
                .parents(x, z)
                .map(|i| self.points.get(i).expect("parent grid endpoint"));
            let parent = (f32::from(a.0) + f32::from(b.0)) * 0.5 + 1.;
            let bands = (u8::from(a.1) + u8::from(b.1)) as f32 * 0.5;
            // Keep the shared perimeter on the parent edge even during a teleport,
            // when a coarse neighbor may remain resident for several worker frames.
            let boundary = x == 0 || z == 0 || x + 1 == side || z + 1 == side;
            let height = if boundary {
                parent
            } else {
                f32::from(point.0) + 1.
            };
            mesh.positions
                .push([x as f32 * step, height, z as f32 * step]);
            // Relative offsets preserve half-block midpoints even high above sea level.
            mesh.colors.push([
                parent - height,
                bands,
                u8::from(point.1) as f32,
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

    /// Keep initial and reconstructed natural meshes on the same compact vertex layout.
    fn natural(self) -> Mesh {
        let mut mesh = Mesh::from(self);
        // The compact tile shape can replay a changed overlap after extraction.
        mesh.asset_usage = RenderAssetUsages::RENDER_WORLD;
        mesh.quantize_colors(AttributeQuantization::Float16)
            .expect("four-channel horizon payload");
        mesh
    }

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
    fn tree(&mut self, tree: DistantTree, [bark, leaf, cap]: [Vec4; 3]) {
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
    /// Retain editable slices so removing a neighboring batch can restore a covered face.
    fn from(source: Geometry) -> Self {
        let mut mesh = Self::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::all(),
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
    use super::super::tests::HorizonScene;
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    /// Check the actual texture payload across negative seams, including signed and clipped cuts.
    #[test]
    fn horizon_rock_palette_and_seams() {
        use voxel_world::DistantRock;
        use voxel_worldgen::DistantPoint;

        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let blocks = &rules.blocks.0;
        let generator =
            Generator::from_settings(&rules.worldgen, blocks, None).unwrap();
        let painter = Painter {
            blocks,
            generator: &generator,
            // Exercise the texture-free palette fallback.
            albedos: &[],
        };
        assert_eq!(Rock::Limestone.srgb(), [189, 182, 156]);
        assert_eq!(Rock::Basalt.srgb(), [70, 72, 77]);
        // Untinted cube faces are white multipliers. Rock and gravel need actual sRGB samples.
        // Both cuts lie inside the world, which starts at y = 0, so neither clamps.
        let rock = DistantRock {
            cuts: [149, 111],
            rocks: [Rock::Limestone, Rock::Basalt, Rock::Andesite],
        };
        let point = |name, rock| {
            DistantPoint::builder()
                .height(160)
                .biome(Biome::Plains)
                .state(blocks.state_by_name(name).unwrap())
                .rock(rock)
                .build()
        };
        let tile = DistantTile {
            resolution: DistantResolution::Coarse,
            points: vec![
                point("limestone_raw", Some(rock)),
                point(
                    "basalt_raw",
                    Some(DistantRock {
                        cuts: [i32::MAX, i32::MIN],
                        ..rock
                    }),
                ),
                point("basalt_gravel", None),
                point("water", None),
            ],
            trees: Vec::new(),
        };
        let grid = Ground { tile: &tile };
        let surface = grid.paint(&painter);
        assert_eq!(
            &surface[..12],
            &[189, 182, 156, 0, 70, 72, 77, 0, 70, 72, 77, 0]
        );
        assert_eq!(surface[15], 255);
        // A loaded pack supplies real gravel albedo and can recolor raw
        // rock. Texture RGB must not alter water color or the coverage bit.
        let textured = Painter {
            albedos: &[[60, 62, 67]; 1],
            ..painter
        };
        let painted = grid.paint(&textured);
        assert_eq!(&painted[8..12], &[60, 62, 67, 0]);
        assert_eq!(&painted[12..], &surface[12..]);
        // The legacy rock's [126, 121, 126] face tint and the grey mip
        // multiply after both sRGB values are decoded, exactly once.
        let tinted = textured.ground_color(
            blocks.state_by_name("veloren_rock").unwrap(),
            Biome::Plains,
        );
        assert!(
            tinted
                .abs_diff_eq(Vec4::new(0.009428, 0.009211, 0.011710, 0.), 1e-5)
        );
        let data = grid.rock_data();
        assert_eq!(data.len(), 32);
        // Top, middle and bottom indices are the three nibbles of 0x870.
        // Cuts are biased one block below the floor: 149 + 1 and 111 + 1.
        assert_eq!(&data[..8], &[150, 0, 112, 0, 0x70, 8, 1, 0]);
        // Out-of-range cuts clamp to the ceiling (1023 + 1 = 0x400) and the floor bias.
        assert_eq!(&data[8..16], &[0, 4, 0, 0, 0x70, 8, 1, 0]);
        assert_eq!(&data[16..], &[0; 16]);

        let key = IVec2::new(-3, -19);
        let fine = painter.build(key, DistantResolution::Fine).unwrap();
        let coarse = painter.build(key, DistantResolution::Coarse).unwrap();
        let side = DistantResolution::Fine.side();
        let nested = fine
            .rocks
            .chunks_exact(side * 8)
            .step_by(2)
            .flat_map(|row| row.as_chunks::<8>().0.iter().step_by(2));
        assert!(nested.eq(coarse.rocks.as_chunks::<8>().0.iter()));
        let east = painter
            .build(key + IVec2::X, DistantResolution::Coarse)
            .unwrap();
        let edge = fine
            .rocks
            .chunks_exact(side * 8)
            .step_by(2)
            .map(|row| &row[row.len() - 8..]);
        assert!(edge.clone().any(|texel| texel[6] == 1));
        assert!(
            edge.eq(east
                .rocks
                .as_chunks::<{ DistantTile::SIDE * 8 }>()
                .0
                .iter()
                .map(|row| &row[..8]))
        );
    }

    /// A logical surface on the second page must not alias layer zero in either palette.
    #[test]
    fn horizon_ground_uses_the_logical_layer_across_pages() {
        use voxel_block::{
            BlockDataFile, BlockStateFile, FromJson, ModelFile,
            RegistryBuilder, TextureRef, TextureTable,
        };

        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let generator =
            Generator::from_settings(&rules.worldgen, &rules.blocks.0, None)
                .unwrap();
        // Bake a real top face at 256. Stock hosts currently all land on page zero.
        let state =
            BlockStateFile::from_json(r#"{"variants":{"":{"model":"stone"}}}"#)
                .unwrap();
        let data = BlockDataFile::from_json(
            r#"{"solid":true,"render_layer":"opaque"}"#,
        )
        .unwrap();
        let top = ModelFile::from_json(r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"up":{"texture":"stone"}}}]}"#).unwrap();
        let id = "limestone_raw"
            .parse::<voxel_block::ResourceLocation>()
            .unwrap();
        let blocks = RegistryBuilder::builder()
            .states(&[(id.clone(), state)].into())
            .data(&[(id, data)].into())
            .models(&[("stone".parse().unwrap(), top)].into())
            .textures(&TextureTable(
                [("stone".parse().unwrap(), TextureRef { base_layer: 256 })]
                    .into(),
            ))
            .tags(&default())
            .build()
            .build()
            .unwrap();
        let mut albedos = [[255, 0, 0]; 257];
        albedos[256] = [0, 255, 0];
        let painter = Painter {
            blocks: &blocks,
            generator: &generator,
            albedos: &albedos,
        };
        let state = blocks.state_by_name("limestone_raw").unwrap();
        assert_eq!(painter.ground_color(state, Biome::Plains), Vec4::Y);
        assert_eq!(
            painter.rock_colors()[Rock::Limestone as usize],
            Vec4::Y.with_w(1.)
        );
    }

    /// Disabling stratigraphy keeps the pack's single stone visible without inventing cuts.
    #[test]
    fn horizon_single_rock_pigment() {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let blocks = &rules.blocks.0;
        let mut config: voxel_world::WorldgenConfig =
            serde_json::from_str(&rules.worldgen.0).unwrap();
        config.geology = None;
        config.ores.clear();
        let generator = Generator::from_config(config, blocks).unwrap();
        let painter = Painter {
            blocks,
            generator: &generator,
            // Exercise the texture-free palette fallback.
            albedos: &[],
        };
        let tile = generator
            .0
            .sample_horizon(IVec2::new(-1, -19), DistantResolution::Coarse)
            .unwrap();
        let grid = Ground { tile: &tile };
        // The shipped fallback is an untinted granite cube on this bare ridge.
        let i = 52 * DistantTile::SIDE + 8;
        assert_eq!(
            tile.points[i].state,
            blocks.state_by_name("granite_raw").unwrap()
        );
        assert_eq!(
            grid.paint(&painter).as_chunks::<4>().0[i],
            [172, 141, 133, 0]
        );
        assert!(grid.rock_data().iter().all(|&byte| byte == 0));
    }

    impl HorizonScene {
        /// Load an eight-block descent in a single coarse quad with a different sequence on refinement.
        fn load_rock_slope(&mut self, resolution: DistantResolution) {
            use voxel_world::{DistantRock, Rock::*};
            use voxel_worldgen::DistantPoint;

            let side = resolution.side();
            let step = resolution.step();
            let points = (0..side.pow(2))
                .map(|i| {
                    let x = (i % side) as i32 * step;
                    let z = (i / side) as i32 * step;
                    let mut rock = DistantRock {
                        cuts: [2, -2],
                        rocks: [Limestone, Basalt, Andesite],
                    };
                    if x % 4 != 0 || z % 4 != 0 {
                        // Inserted points shift both cuts and rotate the complete sequence.
                        rock.cuts = [1, -3];
                        rock.rocks.rotate_right(1);
                    } else if (8..=16).contains(&x) {
                        // Both parent diagonals cross the low pair. A four-corner mean would be +1.
                        rock.cuts = [if (x + z) % 8 == 4 { -1 } else { 3 }, -3];
                    } else if (x, z) == (28, 124) {
                        // This is the next closest corner behind the covered point at (32, 124).
                        rock.rocks.swap(1, 2);
                    }
                    DistantPoint::builder()
                        .height(((126 - z) * 2).clamp(-4, 4))
                        .state(BlockId::AIR)
                        .biome(Biome::RockyMountain)
                        .rock(((x, z) != (32, 124)).then_some(rock))
                        .build()
                })
                .collect();
            let tile = DistantTile {
                resolution,
                points,
                trees: Vec::new(),
            };
            let grid = Ground { tile: &tile };
            let mut geometry = Geometry::with_capacity(&tile);
            // Use the same compact shape as the streaming worker.
            TileShape::from(&tile).append(&mut geometry);
            let mut mesh = Mesh::from(geometry);
            mesh.quantize_colors(AttributeQuantization::Float16)
                .unwrap();
            self.show_slope(mesh, resolution, &grid.rock_data());
        }
    }

    /// Read the actual shader across both cuts, opposite diagonals, a covered point and the LOD fade.
    #[test]
    #[ignore = "requires a graphics adapter for horizon slope readback"]
    fn horizon_rock_slope() {
        let mut scene = HorizonScene::new();
        let (r, g, b) = (Vec3::X, Vec3::Y, Vec3::Z);
        // Keep the parent views to check brightness as well as rock identity.
        let mut coarse = Vec::new();
        for resolution in [DistantResolution::Coarse, DistantResolution::Fine] {
            scene.load_rock_slope(resolution);
            // Ground heights at the six pixel centers are 2.4375, 1.6875, 0.6875,
            // -1.6875, -2.3125 and -3.4375. Red, green and blue label distinct hosts.
            let parent = [r, g, g, g, b, b];
            let diagonal = [r, r, r, g, g, b];
            // At X=126 the fine grid uses an inserted column with its own cuts.
            let refined = [b, b, r, r, r, g];
            let mut views = vec![
                (126., 800., parent),
                (10., 800., diagonal),
                (14., 800., diagonal),
                (30.25, 800., [r, b, b, g, b, b]),
            ];
            let shared = views.len();
            // The 12-chunk fixture lowers slopes under near risers at 350 and 380
            // blocks. Both interfaces must stay at the same visible heights as at 416.
            let hosts = match resolution {
                DistantResolution::Coarse => parent,
                DistantResolution::Fine => refined,
            };
            views.extend([
                (126., 350., hosts),
                (126., 380., hosts),
                (126., 416., hosts),
            ]);
            if resolution == DistantResolution::Fine {
                // The edge stays on the parent, with a blend just inside it. At half
                // distance both grids resolve against the morphed cuts at 1.5 and -2.5.
                views.extend([
                    (0., 416., parent),
                    (0.125, 416., [r, r + g, r + g, r + g, b, b]),
                    (126., 592., [r + b, r + b, r + g, r + g, r + g, g + b]),
                ]);
            }
            for (index, (x, distance, expected)) in
                views.into_iter().enumerate()
            {
                let colors = scene.slope_colors(x, distance);
                eprintln!(
                    "{resolution:?}, x={x}, distance={distance}: {colors:?}"
                );
                // The fully morphed mesh has the same lighting as its parent.
                // Allow one sRGB code of rounding in the 8-bit readback.
                if index < shared {
                    if resolution == DistantResolution::Coarse {
                        coarse.push(colors);
                    } else {
                        let reference = coarse.get(index).expect("coarse view");
                        for (sample, parent) in colors.iter().zip(reference) {
                            assert!(
                                sample.abs_diff_eq(*parent, 1.01 / 255.),
                                "at {x}, {distance}: fine {sample}, coarse {parent}"
                            );
                        }
                    }
                }
                for (rgb, channels) in colors.into_iter().zip(expected) {
                    assert_eq!(
                        rgb.cmpgt(Vec3::splat(0.15)),
                        channels.cmpgt(Vec3::ZERO),
                        "{resolution:?} at {x}, {distance}: {rgb} expected {channels}"
                    );
                }
            }
        }
    }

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
            // Exercise the texture-free palette fallback.
            albedos: &[],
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
            // Exercise the texture-free palette fallback.
            albedos: &[],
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
