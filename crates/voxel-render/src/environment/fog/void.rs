//! The void beyond the loaded world: a skirt around the eye, an open cylinder as wide as the
//! border fog reaches, its rim at eye level, drawn with the terrain material. Under the
//! horizon it stands behind the last terrain, at the border's distance, so the border fog
//! fades it out entirely and it shows the haze's horizon color, the color terrain fades into
//! there, instead of the ground of the sky behind it, like Minecraft's void fog. At that
//! distance the atmosphere's aerial perspective treats it like the terrain around it; a
//! skirt much farther out would sink into the atmosphere's blue instead.

use std::f32::consts::TAU;

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use voxel_assets::GameState;
use voxel_mesh::{MeshBuffers, PackedVertex};

use super::FogSettings;
use crate::{CameraEnvironment, MeshBuffersExt, VoxelMaterials};

/// Marks the void skirt of the world being played.
#[derive(Component, Debug)]
pub(crate) struct VoidSkirt;

impl VoidSkirt {
    /// Sides of the cylinder: at the border's distance its flat sides stray from the circle
    /// by about a thousandth of the radius.
    const SIDES: u32 = 64;
    /// Packed light word of full sky light and no block light, with open ambient occlusion.
    const OPEN_SKY: u16 = 3;

    /// A unit open cylinder from its rim at the origin down to its floor one unit below, both
    /// facing in, so the eye at its center sees them and nothing outside does.
    fn mesh() -> Mesh {
        let vertex = PackedVertex::builder().light(Self::OPEN_SKY).build();
        let mut buffers = MeshBuffers::builder().build();
        let mut quad = |corners: [Vec3; 4], face: Vec3| {
            let base = u32::try_from(buffers.vertices().len()).unwrap_or(0);
            for position in corners {
                buffers.push(PackedVertex {
                    position,
                    face: PackedVertex::face_code(face),
                    ..vertex
                });
            }
            buffers
                .indices
                .extend([0, 1, 2, 0, 2, 3].map(|index| base + index));
            buffers.quad_centers.push(corners.iter().sum::<Vec3>() / 4.);
        };
        let rim = |side: u32| {
            let angle = side as f32 * TAU / Self::SIDES as f32;
            Vec3::new(angle.cos(), 0., angle.sin())
        };
        let down = Vec3::NEG_Y;
        for side in 0..Self::SIDES {
            let (a, b) = (rim(side), rim(side + 1));
            // The wall, wound counterclockwise as seen from the axis.
            quad([a, a + down, b + down, b], -(a + b));
            // A floor wedge, facing up, drawn as a quad with a repeated corner.
            quad([down, b + down, a + down, a + down], Vec3::Y);
        }
        buffers.into_mesh(RenderAssetUsages::RENDER_WORLD)
    }

    /// Spawns the skirt for the world being played, once its terrain material exists. It
    /// stays hidden until [`Self::follow`] places it.
    pub(crate) fn spawn(
        mut commands: Commands<'_, '_>,
        materials: Res<'_, VoxelMaterials>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
    ) {
        commands.spawn((
            Self,
            Mesh3d(meshes.add(Self::mesh())),
            MeshMaterial3d(materials.solid.clone()),
            Transform::default(),
            Visibility::Hidden,
            NotShadowCaster,
            NotShadowReceiver,
            // The skirt moves with the eye every frame; culling it would only cost time.
            NoFrustumCulling,
            DespawnOnExit(GameState::InGame),
        ));
        tracing::info!("void skirt spawned around the eye");
    }

    /// Centers the skirt on the active world camera, its rim at eye level, as wide and as
    /// deep as the border fog reaches; hidden while the world has no border.
    pub(crate) fn follow(
        settings: Res<'_, FogSettings>,
        cameras: Query<
            '_,
            '_,
            (&Camera, &GlobalTransform),
            With<CameraEnvironment>,
        >,
        skirt: Single<'_, '_, (&mut Transform, &mut Visibility), With<Self>>,
    ) {
        let (mut transform, mut visibility) = skirt.into_inner();
        let reach = settings.border.end;
        let eye = cameras
            .iter()
            .find(|(camera, _)| camera.is_active)
            .map(|(_, transform)| transform.translation());
        // The default border never fades, and leaves no void to fill.
        let (Some(eye), true) = (eye, reach < f32::MAX) else {
            visibility.set_if_neq(Visibility::Hidden);
            return;
        };
        // Untouched while the eye stands still, so the skirt is not propagated or extracted
        // again.
        transform.set_if_neq(
            Transform::from_translation(eye).with_scale(Vec3::splat(reach)),
        );
        visibility.set_if_neq(Visibility::Inherited);
    }
}
