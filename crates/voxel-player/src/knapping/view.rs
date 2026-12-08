//! The flake held in the off hand while striking: a slab of small flint cubes, one per cell
//! still on it, under a pale outline of the cells the recipe keeps. Cells that come off
//! shed flint chips from where they were.

use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use voxel_assets::{Blocks, Items, KnappingRecipes};
use voxel_block::{BlockId, Face, TextureRef};
use voxel_inventory::KnappingPattern;
use voxel_render::VoxelMaterials;
use voxel_world::{LightFrom, MiningDebris};

use super::{CellRemoved, Knapping};
use crate::Player;
use crate::avatar::{Hand, HandGrip};

/// The flake in the off hand while striking.
#[derive(Component)]
pub struct KnapCore {
    /// The cells off it when its mesh was last built.
    removed: u128,
    /// Texture of the off-hand ingredient in the shared voxel texture array.
    texture: TextureRef,
    /// What its chips are made of.
    chips: Option<BlockId>,
}

/// Assets used by the off-hand flake and its translucent outline.
#[derive(SystemParam)]
pub(crate) struct CoreAssets<'w, 's> {
    meshes: ResMut<'w, Assets<Mesh>>,
    voxel: Res<'w, VoxelMaterials>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    outline: Local<'s, Option<Handle<StandardMaterial>>>,
}

impl CoreAssets<'_, '_> {
    /// Shares one unlit overlay material across all recipes.
    fn outline_material(&mut self) -> Handle<StandardMaterial> {
        self.outline
            .get_or_insert_with(|| {
                self.materials.add(StandardMaterial {
                    base_color: Color::srgba(0.85, 0.95, 1.0, 0.35),
                    alpha_mode: AlphaMode::Blend,
                    unlit: true,
                    ..default()
                })
            })
            .clone()
    }
}

impl KnapCore {
    /// Edge of one cell in metres; the whole flake is ten cells across.
    pub(crate) const CELL: f32 = 0.014;
    /// Half the flake's width.
    const HALF: f32 = Self::CELL * KnappingPattern::SIZE as f32 / 2.;

    /// The left fist supports the lower-left edge in the ready pose. Orient the face
    /// toward the eyes and above the fingers so the whole grid can be targeted.
    pub(crate) const LOCAL: Transform = Transform {
        translation: Vec3::new(0.033_338, -0.100_170, -0.113_048),
        rotation: Quat::from_xyzw(
            0.926_374, -0.334_304, -0.097_770, -0.143_221,
        ),
        scale: Vec3::ONE,
    };

    /// The local centre of `cell`'s front face; row 0 is at the top, column 0 at the left.
    #[must_use]
    pub fn cell_centre(cell: usize) -> Vec3 {
        let (row, col) = (
            (cell / KnappingPattern::SIZE) as f32,
            (cell % KnappingPattern::SIZE) as f32,
        );
        Vec3::new(
            (col + 0.5) * Self::CELL - Self::HALF,
            Self::HALF - (row + 0.5) * Self::CELL,
            0.,
        )
    }

    /// Builds the exposed quads of the slab. The outline only needs lifted front
    /// faces; the stone also includes its back and the walls along every cut.
    fn mesh(removed: u128, texture: Option<TextureRef>) -> Mesh {
        const SIZE: usize = KnappingPattern::SIZE;
        let present = |cell: usize| removed & (1 << cell) == 0;
        let solid = texture.is_some();
        let lift = if solid { 0. } else { 0.0005 };
        let (mut positions, mut normals, mut uvs, mut indices) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let c = Self::CELL / 2.;
        for cell in (0..SIZE * SIZE).filter(|&cell| present(cell)) {
            let (row, col) = (cell / SIZE, cell % SIZE);
            let centre = Self::cell_centre(cell) - Vec3::Z * c;
            let uv = Vec2::new(col as f32, row as f32) / SIZE as f32;
            // Check boundaries before adjacent cells so indices never wrap between rows.
            let faces = [
                (Face::South, true),
                (Face::North, solid),
                (Face::East, solid && (col + 1 == SIZE || !present(cell + 1))),
                (Face::West, solid && (col == 0 || !present(cell - 1))),
                (Face::Up, solid && (row == 0 || !present(cell - SIZE))),
                (
                    Face::Down,
                    solid && (row + 1 == SIZE || !present(cell + SIZE)),
                ),
            ];
            for (face, exposed) in faces {
                if !exposed {
                    continue;
                }
                let (right, up) = face.basis();
                let normal = face.normal().as_vec3();
                let base = u16::try_from(positions.len())
                    .expect("a 10x10 slab fits in u16");
                let middle = centre + normal * (c + lift);
                for (u, v) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                    positions
                        .push((middle + (right * u + up * v) * c).to_array());
                    normals.push(normal.to_array());
                    uvs.push(
                        (uv + Vec2::new(u + 1., 1. - v) / (2. * SIZE as f32))
                            .to_array(),
                    );
                }
                indices.extend([
                    base,
                    base + 1,
                    base + 2,
                    base,
                    base + 2,
                    base + 3,
                ]);
            }
        }
        let vertices = positions.len();
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_indices(Indices::U16(indices));
        if let Some(texture) = texture {
            // A zero light value makes the voxel shader use the holder's per-instance tag.
            mesh.insert_attribute(
                Mesh::ATTRIBUTE_UV_1,
                vec![[f32::from(texture.base_layer), 0.]; vertices],
            );
        }
        mesh
    }

    /// Sheds chips at impact while the flake's transform still exists, even on the final hit.
    pub(crate) fn shed_chips(
        hit: On<'_, '_, CellRemoved>,
        cores: Query<'_, '_, (&Self, &GlobalTransform)>,
        mut commands: Commands<'_, '_>,
    ) {
        if let Ok((core, global)) = cores.single()
            && let Some(state) = core.chips
        {
            commands.trigger(MiningDebris::Chips {
                state,
                point: global.transform_point(Self::cell_centre(hit.0)),
                away: global.rotation() * Vec3::NEG_Z,
            });
        }
    }

    /// Keeps the flake in the off hand while striking and rebuilds it as cells come off.
    #[expect(
        clippy::too_many_arguments,
        reason = "the flake reads the session, the pack, the grips and its assets"
    )]
    pub(crate) fn follow(
        state: Res<'_, Knapping>,
        recipes: Option<Res<'_, KnappingRecipes>>,
        items: Option<Res<'_, Items>>,
        blocks: Option<Res<'_, Blocks>>,
        grips: Query<'_, '_, (Entity, &HandGrip)>,
        players: Query<'_, '_, Entity, With<Player>>,
        mut cores: Query<'_, '_, (Entity, &mut Self, &Mesh3d)>,
        mut assets: CoreAssets<'_, '_>,
        mut commands: Commands<'_, '_>,
    ) {
        let striking = match *state {
            Knapping::Striking(session, work) => recipes
                .as_deref()
                .and_then(|r| r.0.get(work.recipe))
                .map(|recipe| (session, work, recipe.pattern)),
            _ => None,
        };
        let Some((session, work, pattern)) = striking else {
            for (core, ..) in &cores {
                commands.entity(core).despawn();
            }
            return;
        };
        if let Some((_, mut flake, handle)) = cores.iter_mut().next() {
            if flake.removed != work.removed
                && let Some(mut mesh) = assets.meshes.get_mut(&handle.0)
            {
                *mesh = Self::mesh(work.removed, Some(flake.texture));
                flake.removed = work.removed;
            }
            return;
        }
        let Some((grip, _)) =
            grips.iter().find(|(_, grip)| grip.0 == Hand::Off)
        else {
            return;
        };
        let (Ok(player), Some(item)) = (
            players.single(),
            items
                .as_deref()
                .and_then(|items| items.0.get(session.hands.1)),
        ) else {
            return;
        };
        let Some(face) = item.model.faces.first() else {
            return;
        };
        let texture = face.texture;
        let chips = item
            .block
            .zip(blocks.as_deref())
            .map(|(block, blocks)| blocks.0.default_state(block));
        let material = assets.voxel.for_layer(item.model.layer).clone();
        let outline = assets.outline_material();
        let flake = assets.meshes.add(Self::mesh(work.removed, Some(texture)));
        let keep = assets.meshes.add(Self::mesh(pattern.waste(), None));
        commands.spawn((
            Self {
                removed: work.removed,
                texture,
                chips,
            },
            Name::new("Knapping core"),
            Self::LOCAL,
            // The light sampler reveals the stone once the player's chunk has a light field.
            Visibility::Hidden,
            LightFrom(player),
            Mesh3d(flake),
            MeshMaterial3d(material),
            ChildOf(grip),
            children![(Mesh3d(keep), MeshMaterial3d(outline))],
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The intact slab has two faces per cell and forty perimeter walls. An
    /// interior hole removes a front and back and exposes all four cut edges.
    #[test]
    fn flake_mesh_contains_only_exposed_faces() {
        for (removed, faces) in [(0, 240), (1 << 44, 242), (1 << 9, 238)] {
            let mesh = KnapCore::mesh(removed, Some(TextureRef::default()));
            assert_eq!(mesh.indices().unwrap().len(), faces * 6);
        }
    }

    /// Cell 0 is at the top left of the front face, cell 99 at the bottom right.
    #[test]
    fn cells_run_from_the_top_left() {
        let first = KnapCore::cell_centre(0);
        let last = KnapCore::cell_centre(99);
        assert!(first.x < 0. && first.y > 0.);
        assert!(last.x > 0. && last.y < 0.);
        assert!((first.x + last.x).abs() < 1e-6);
    }
}
