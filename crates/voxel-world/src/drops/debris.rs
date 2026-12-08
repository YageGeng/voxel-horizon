//! Short-lived block fragments thrown by mining; visual only, never saved or collected.
use std::collections::HashMap;
use std::f32::consts::TAU;

use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::mesh::MeshTag;
use bevy::prelude::*;
use voxel_assets::{BlockTextures, Blocks, GameState};
use voxel_block::{Aabb, BlockId, Face};
use voxel_mesh::MeshBuffers;
use voxel_physics::VoxelCollider;
use voxel_render::{MeshBuffersExt, VoxelMaterial, VoxelMaterials};

use super::lighting::ItemLight;
use crate::{ReadVoxels, VoxelReader};

/// What mining did to a block, so the world can throw matching fragments.
#[derive(Clone, Copy, Debug, Event)]
pub enum MiningDebris {
    /// A struck face sheds a few chips while the block holds.
    Hit {
        /// State being mined.
        state: BlockId,
        /// Where the player's ray meets the block.
        point: Vec3,
        /// Face the player is striking.
        face: Face,
    },
    /// A knapped cell sheds a few tiny flakes of `state` from `point`, thrown toward `away`.
    Chips {
        /// What the flakes are made of.
        state: BlockId,
        /// Where the cell was.
        point: Vec3,
        /// Unit direction the flakes fly off in, away from the knapper's eyes.
        away: Vec3,
    },
    /// A removed block bursts into fragments filling its cell.
    Break {
        /// State that was removed.
        state: BlockId,
        /// Its cell, now empty.
        cell: IVec3,
    },
}

/// A flying one-texel fragment; its position and current scale live in the entity's `Transform`.
#[derive(Component, Clone, Copy, Debug)]
#[require(Transform, Visibility)]
pub struct Debris {
    velocity: Vec3,
    /// Seconds left before it disappears.
    life: f32,
    /// Edge length in blocks before the final shrink.
    size: f32,
}

/// Fragment models of each state; numeric states and layers belong to the loaded pack.
#[derive(Default, Resource)]
pub(super) struct DebrisModels {
    /// Face-parameter texels showing an opaque pixel on at least one face, per state.
    texels: HashMap<BlockId, Vec<u16>>,
    /// One mesh per state and texel, built on first use.
    meshes: HashMap<(BlockId, u16), (Mesh3d, MeshMaterial3d<VoxelMaterial>)>,
}

/// A SplitMix64 stream; visual-only scatter needs neither security nor cross-run stability.
#[derive(Default)]
pub(super) struct Scatter(u64);

/// Spawns fragments, sharing meshes when a render world exists; headless worlds simulate them unrendered.
#[derive(SystemParam)]
pub(super) struct DebrisSpawner<'w, 's> {
    commands: Commands<'w, 's>,
    blocks: Res<'w, Blocks>,
    textures: Option<Res<'w, BlockTextures>>,
    materials: Option<Res<'w, VoxelMaterials>>,
    meshes: Option<ResMut<'w, Assets<Mesh>>>,
    models: ResMut<'w, DebrisModels>,
    scatter: Local<'s, Scatter>,
}

impl MiningDebris {
    /// Chips thrown per hit round.
    const CHIPS: u32 = 2;
    /// Flakes per knapped cell.
    const FLAKES: u32 = 3;
    /// Edge of a knapping flake in blocks, the size of a knapped cell.
    const FLAKE: f32 = 0.012;
    /// Fragments per axis of a broken block.
    const GRID: u32 = 4;
    /// Furthest a chip starts from the struck point along the face, in blocks.
    const SPREAD: f32 = 0.12;

    /// Throws chips off the struck point, or fills the removed block's outline with outward-flying fragments.
    pub(super) fn scatter(
        event: On<'_, '_, Self>,
        mut spawner: DebrisSpawner<'_, '_>,
    ) {
        match *event {
            Self::Hit { state, point, face } => {
                let normal = face.normal().as_vec3();
                for _ in 0..Self::CHIPS {
                    let rng = &mut spawner.scatter;
                    // A random direction along the face plane.
                    let lateral = Vec3::new(
                        rng.range(-1., 1.),
                        rng.range(-1., 1.),
                        rng.range(-1., 1.),
                    ) * (Vec3::ONE - normal.abs());
                    // Near the struck point and just clear of the surface, so thin shapes shed in place.
                    let position = point
                        + normal * (0.01 + Debris::SIZE * 0.5)
                        + lateral * Self::SPREAD;
                    let velocity = normal * rng.range(0.6, 1.2)
                        + lateral * 0.6
                        + Vec3::Y * rng.range(0.8, 1.6);
                    let life = rng.range(0.35, 0.7);
                    spawner.spawn(
                        state,
                        position,
                        Debris {
                            velocity,
                            life,
                            size: Debris::SIZE,
                        },
                    );
                }
            }
            Self::Chips { state, point, away } => {
                for _ in 0..Self::FLAKES {
                    let rng = &mut spawner.scatter;
                    let jitter = Vec3::new(
                        rng.range(-1., 1.),
                        rng.range(-1., 1.),
                        rng.range(-1., 1.),
                    );
                    // Flakes as small as a knapped cell, scattered a few centimetres.
                    let velocity = away * rng.range(0.15, 0.35)
                        + jitter * 0.1
                        + Vec3::Y * rng.range(0.1, 0.3);
                    let life = rng.range(0.3, 0.5);
                    spawner.spawn(
                        state,
                        point + jitter * 0.004,
                        Debris {
                            velocity,
                            life,
                            size: Self::FLAKE,
                        },
                    );
                }
            }
            Self::Break { state, cell } => {
                // The selection outline, not the whole cell, so slabs and posts burst in place.
                let bounds = spawner
                    .blocks
                    .0
                    .state(state)
                    .selection
                    .iter()
                    .copied()
                    .reduce(|a, b| a.union(&b))
                    .unwrap_or(Aabb::FULL);
                let origin = cell.as_vec3() + bounds.min;
                let extent = bounds.max - bounds.min;
                let grid = Self::GRID as f32;
                for i in 0..Self::GRID.pow(3) {
                    let rng = &mut spawner.scatter;
                    let slot = UVec3::new(
                        i % Self::GRID,
                        i / Self::GRID % Self::GRID,
                        i / Self::GRID.pow(2),
                    );
                    // Evenly spaced inside the outline, so no fragment starts inside a neighbor.
                    let unit = (slot.as_vec3() + 0.5) / grid;
                    let velocity = (unit - 0.5) * rng.range(2., 4.)
                        + Vec3::new(
                            rng.range(-0.5, 0.5),
                            rng.range(1.5, 3.),
                            rng.range(-0.5, 0.5),
                        );
                    let life = rng.range(0.5, 1.2);
                    spawner.spawn(
                        state,
                        origin + unit * extent,
                        Debris {
                            velocity,
                            life,
                            size: Debris::SIZE,
                        },
                    );
                }
            }
        }
    }
}

impl DebrisSpawner<'_, '_> {
    /// Adds one fragment, kept hidden until its first light sample when rendered. A rendered
    /// state with no opaque texel throws nothing, since none of its fragments could be seen.
    fn spawn(&mut self, state: BlockId, position: Vec3, debris: Debris) {
        let fragment = (
            debris,
            Transform::from_translation(position)
                .with_rotation(Quat::from_rotation_y(
                    self.scatter.range(0., TAU),
                ))
                .with_scale(Vec3::splat(debris.size)),
            DespawnOnExit(GameState::InGame),
        );
        let (Some(textures), Some(materials), Some(meshes)) =
            (&self.textures, &self.materials, &mut self.meshes)
        else {
            self.commands.spawn(fragment);
            return;
        };
        let registry = &self.blocks.0;
        let model = registry.state(state);
        let opaque = &textures.opaque;
        let texels = self.models.texels.entry(state).or_insert_with(|| {
            let texels = opaque.covering(model);
            tracing::debug!(
                "{} sheds debris from {} opaque texels",
                registry.block(model.block).name,
                texels.len()
            );
            texels
        });
        // The modulo bias over a few hundred texels is invisible.
        let pick = self.scatter.bits() % texels.len().max(1) as u64;
        let Some(&texel) = texels.get(pick as usize) else {
            return;
        };
        let render =
            self.models.meshes.entry((state, texel)).or_insert_with(|| {
                let edge = opaque.edge();
                let at = UVec2::new(
                    u32::from(texel) % edge,
                    u32::from(texel) / edge,
                )
                .as_vec2();
                // The window keeps to the texel's middle, so nearest sampling never reaches a neighbor.
                let geometry = MeshBuffers::cropped(
                    model,
                    [(at + 0.25) / edge as f32, (at + 0.75) / edge as f32],
                );
                let mesh = meshes
                    .add(geometry.into_mesh(RenderAssetUsages::RENDER_WORLD));
                let material = materials.for_layer(model.layer).clone();
                (Mesh3d(mesh), MeshMaterial3d(material))
            });
        self.commands.spawn((
            fragment,
            render.clone(),
            ItemLight::default(),
            MeshTag::default(),
            Visibility::Hidden,
        ));
    }
}

impl Debris {
    /// Edge length in blocks before the final shrink: a sixteenth of a block, vanilla's particle size.
    const SIZE: f32 = 1. / 16.;
    /// Downward acceleration in blocks per second squared, matching dropped items.
    const GRAVITY: f32 = 16.;
    /// Seconds over which a fragment shrinks away at the end of its life.
    const FADE: f32 = 0.15;

    /// Falls against the player's block shapes, slides to rest and shrinks away at the end of its life.
    pub(super) fn step(
        time: Res<'_, Time>,
        world: VoxelReader<'_, '_>,
        mut commands: Commands<'_, '_>,
        mut debris: Query<'_, '_, (Entity, &mut Self, &mut Transform)>,
    ) {
        let view = world.view();
        let collider = VoxelCollider::new(&view);
        // A long frame slows fragments down instead of letting them tunnel through a floor.
        let dt = time.delta_secs().min(0.05);
        for (id, mut piece, mut transform) in &mut debris {
            piece.life -= dt;
            if piece.life <= 0. {
                commands.entity(id).despawn();
                continue;
            }
            piece.velocity.y =
                (piece.velocity.y - Self::GRAVITY * dt).max(-32.);
            let half = Vec3::splat(piece.size * 0.5);
            let center = transform.translation;
            let hit = collider.sweep(
                Aabb {
                    min: center - half,
                    max: center + half,
                },
                piece.velocity * dt,
            );
            transform.translation += hit.delta;
            piece.velocity =
                Vec3::select(hit.blocked, Vec3::ZERO, piece.velocity);
            if hit.blocked.y {
                // Ground contact bleeds off sliding speed within a few frames.
                let grip = (1. - 12. * dt).max(0.);
                piece.velocity.x *= grip;
                piece.velocity.z *= grip;
            }
            transform.scale =
                Vec3::splat(piece.size * (piece.life / Self::FADE).min(1.));
        }
    }
}

impl DebrisModels {
    /// Numeric states and texture layers belong to the pack that produced them.
    pub(super) fn clear(mut models: ResMut<'_, Self>) {
        models.texels.clear();
        models.meshes.clear();
    }
}

impl Scatter {
    /// Next well-mixed 64 bits.
    fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[lo, hi)` from the top 24 bits, the precision of an `f32` mantissa.
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        let unit = (self.bits() >> 40) as f32 / (1_u32 << 24) as f32;
        lo + (hi - lo) * unit
    }
}
