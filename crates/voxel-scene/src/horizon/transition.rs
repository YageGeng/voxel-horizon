//! Only the outer columns need the distance cut in both depth and color.
//! Keep normal opaque submission and early depth rejection throughout the interior.
use super::HorizonCoverage;
use crate::{ChunkMeshes, eye::RenderAnchor, fog};
use bevy::{ecs::system::SystemParam, mesh::MeshTag, prelude::*};
use typed_builder::TypedBuilder;
use voxel_chunk::ChunkPos;
use voxel_render::{VoxelMaterial, VoxelMaterials};
use voxel_world::{ChunkCoord, StreamingConfig};

/// Smallest disk whose layers cannot reach the transition even at an eye-chunk corner.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Transition {
    center: ChunkPos,
    radius: i32,
}

impl Transition {
    /// The horizon must already cover the transition. Leave tiny test views and
    /// worlds without a distant landscape on the original material path.
    pub(super) fn new(
        center: ChunkPos,
        config: &StreamingConfig,
        coverage: HorizonCoverage,
    ) -> Option<Self> {
        (config.radius >= 4 && coverage.distance > fog::mesh_distance(config))
            .then_some(Self {
                center,
                radius: config.radius,
            })
    }

    /// Include the last 24 blocks of lighting interpolation, the 1.5-chunk
    /// safety inset and another 1.5 for both chunk half-diagonals and wind.
    pub(super) fn contains(self, pos: ChunkPos) -> bool {
        !RenderAnchor::within(self.center, pos, self.radius as f32 - 3.75)
            && RenderAnchor::within(self.center, pos, self.radius as f32)
    }
}

/// Changing a chunk's presentation cannot affect its simulation or its water and plant layers.
#[derive(SystemParam, TypedBuilder)]
pub(super) struct EdgeLayers<'w, 's> {
    anchor: RenderAnchor<'w, 's>,
    config: Res<'w, StreamingConfig>,
    coverage: Res<'w, HorizonCoverage>,
    materials: Res<'w, VoxelMaterials>,
    chunks: Query<
        'w,
        's,
        (&'static ChunkCoord, Ref<'static, ChunkMeshes>),
        With<Visibility>,
    >,
    layers: Query<
        'w,
        's,
        (
            &'static mut MeshMaterial3d<VoxelMaterial>,
            Option<&'static MeshTag>,
        ),
    >,
}

impl EdgeLayers<'_, '_> {
    /// Mark the existing cutout pipeline only where a near layer could retire.
    /// The tag also distinguishes solid faces so they do not pick up leaf lighting.
    pub(super) fn update(
        mut commands: Commands<'_, '_>,
        mut scene: EdgeLayers<'_, '_>,
        mut last: Local<'_, Option<Transition>>,
    ) {
        let current = scene.anchor.chunk().and_then(|eye| {
            Transition::new(eye, &scene.config, *scene.coverage)
        });
        let changed = *last != current;
        if current.is_none() && !changed {
            return;
        }
        *last = current;
        for (coord, meshes) in &scene.chunks {
            if !changed && !meshes.is_changed() {
                continue;
            }
            let edge = current.filter(|edge| edge.contains(coord.0));
            for (child, solid) in [(meshes.solid, true), (meshes.cutout, false)]
            {
                let Some(entity) = child else {
                    continue;
                };
                let Ok((mut material, tag)) = scene.layers.get_mut(entity)
                else {
                    continue;
                };
                if let Some(edge) = edge {
                    let value = 0x8000_0000
                        | (u32::from(solid) << 16)
                        | edge.radius.cast_unsigned();
                    if tag.is_none_or(|tag| tag.value != value) {
                        let tag = MeshTag::with_type::<Transition>(value);
                        commands.entity(entity).insert(tag);
                    }
                    if solid && material.0 != scene.materials.cutout {
                        material.0 = scene.materials.cutout.clone();
                    }
                } else if tag.is_some_and(|t| t.value & 0x8000_0000 != 0) {
                    commands.entity(entity).remove::<MeshTag>();
                    if solid {
                        material.0 = scene.materials.solid.clone();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_world::StreamingAnchor;

    /// Every point inside the cut must have a resident column. Every
    /// resident column that reaches the cut needs the masked pipeline.
    #[test]
    fn edge_layers_cover_the_cut_for_all_eye_offsets() {
        let anchor = ChunkPos(IVec3::new(-7, 3, -2));
        for r in [4, 6, 10, 12, 16] {
            let radius = r as f32;
            let edge = Transition {
                center: anchor,
                radius: r,
            };
            for x in -r - 1..=r + 1 {
                for z in -r - 1..=r + 1 {
                    let pos = ChunkPos(anchor.0 + IVec3::new(x, 0, z));
                    for eye in [
                        Vec2::ZERO,
                        Vec2::splat(0.5),
                        Vec2::new(0.9, 0.2),
                        Vec2::splat(0.9999),
                    ] {
                        for sample in [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE]
                        {
                            let delta =
                                Vec2::new(x as f32, z as f32) + sample - eye;
                            // The eye can move right up to the signed chunk seam.
                            let outside = delta.length() >= radius - 1.5;
                            if !RenderAnchor::within(anchor, pos, radius) {
                                assert!(
                                    outside,
                                    "visible outside mesh disk: {pos:?}"
                                );
                            } else if delta.length() >= radius - 2.25 {
                                assert!(
                                    edge.contains(pos),
                                    "unmarked transition: {pos:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// A late upload, movement and disabling the horizon must switch exactly
    /// the two eligible surface layers, leaving vegetation and glass untouched.
    #[test]
    fn edge_material_reverts_on_approach_and_when_the_horizon_is_disabled() {
        let mut app = App::new();
        let materials = Assets::<VoxelMaterial>::default();
        let solid = materials.reserve_handle();
        let cutout = materials.reserve_handle();
        app.insert_resource(
            VoxelMaterials::builder()
                .solid(solid.clone())
                .cutout(cutout.clone())
                .plants(materials.reserve_handle())
                .translucent(materials.reserve_handle())
                .build(),
        )
        .insert_resource(StreamingConfig::builder().radius(10).build())
        .insert_resource(HorizonCoverage {
            distance: 1536.,
            pending: 0,
        })
        .add_systems(Update, EdgeLayers::update);
        let origin = GlobalTransform::IDENTITY;
        let eye = app.world_mut().spawn((StreamingAnchor, origin)).id();
        app.update();
        let wall = app.world_mut().spawn(MeshMaterial3d(solid.clone())).id();
        let leaf = app.world_mut().spawn(MeshMaterial3d(cutout.clone())).id();
        let glass = app.world_mut().spawn(MeshMaterial3d(solid.clone())).id();
        let plants = app
            .world_mut()
            .spawn((MeshMaterial3d(solid.clone()), MeshTag::new(42)))
            .id();
        app.world_mut().spawn((
            ChunkCoord(ChunkPos(IVec3::new(9, 4, 0))),
            ChunkMeshes::builder()
                .solid(Some(wall))
                .cutout(Some(leaf))
                .translucent(Some(glass))
                .plants(Some(plants))
                .build(),
            Visibility::Inherited,
        ));
        let check = |app: &App, masked: bool| {
            let world = app.world();
            let material =
                &world.get::<MeshMaterial3d<VoxelMaterial>>(wall).unwrap().0;
            assert_eq!(material, if masked { &cutout } else { &solid });
            for e in [wall, leaf] {
                assert_eq!(world.get::<MeshTag>(e).is_some(), masked);
            }
            assert_eq!(world.get::<MeshTag>(plants).unwrap().value, 42);
            assert!(world.get::<MeshTag>(glass).is_none());
        };
        app.update();
        check(&app, true);
        app.world_mut()
            .entity_mut(eye)
            .insert(GlobalTransform::from_translation(Vec3::X * 288.));
        app.update();
        check(&app, false);
        app.world_mut().entity_mut(eye).insert(origin);
        app.update();
        check(&app, true);
        app.world_mut().resource_mut::<HorizonCoverage>().distance = 0.;
        app.update();
        check(&app, false);
    }
}
