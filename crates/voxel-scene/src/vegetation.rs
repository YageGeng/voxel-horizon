//! Select a plant grid once per chunk for both the player and all shadow views.
use bevy::{mesh::MeshTag, prelude::*};
use voxel_block::plant::layout;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_world::StreamingConfig;

use crate::{eye::RenderAnchor, fog::mesh_distance};

/// Horizontal center of a chunk's plant batch. Shadow cameras must not select
/// a coarser grid based on their own distance to the terrain.
#[derive(Component)]
pub(crate) struct PlantPatch(Vec2);

impl From<ChunkPos> for PlantPatch {
    /// Keep all vertical slices of one column at the same detail level.
    fn from(pos: ChunkPos) -> Self {
        Self(pos.origin().xz().as_vec2() + Vec2::splat(Self::HALF))
    }
}

/// The only camera state affecting vegetation. Vertical motion and looking
/// around cannot change either the grid choice or the outer fade.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct PlantView {
    eye: Vec2,
    reach: f32,
}

impl PlantView {
    /// Preserve neighboring chunks at small radii. Beyond 250 blocks most
    /// grass tips cover less than one pixel at 1080p.
    fn new(eye: Vec3, config: &StreamingConfig) -> Self {
        Self {
            eye: eye.xz(),
            reach: mesh_distance(config).clamp(80., 250.),
        }
    }
}

impl PlantPatch {
    const HALF: f32 = Chunk::SIZE as f32 * 0.5;
    const CUTS: [f32; layout::SIDES.len() - 1] = [0.15, 0.35, 0.50, 0.75];
    const BLEND: f32 = 0.04;

    /// The shader uses bits 0..3 for the finer grid, 3..11 for the outer
    /// fade and 11..19 for the proportion switching to the next grid.
    fn detail(&self, view: PlantView) -> Option<MeshTag> {
        let delta = (self.0 - view.eye).abs();
        if delta.length_squared() >= view.reach * view.reach {
            return None;
        }
        let nearest = (delta - Self::HALF).max(Vec2::ZERO).length();
        let fraction = nearest / view.reach;
        let lod = Self::CUTS
            .partition_point(|&limit| limit + Self::BLEND <= fraction);
        let mix = Self::CUTS.get(lod).map_or(0., |limit| {
            (fraction - (limit - Self::BLEND)) / (2. * Self::BLEND)
        });
        let fade = 1. - (view.reach - delta.length()) / Chunk::SIZE as f32;
        // A full transition advances the base grid. Clamp just below it so
        // rounding never spills into the next bit field.
        #[expect(clippy::cast_sign_loss, reason = "Clamped to one byte.")]
        let threshold = |n: f32| (n * 256.).clamp(0., 255.) as u32;
        Some(MeshTag::new(
            lod as u32 | threshold(fade) << 3 | threshold(mix) << 11,
        ))
    }

    /// Initialize late meshes immediately, even when the eye has stopped.
    pub(crate) fn bundle(
        self,
        eye: Option<Vec3>,
        config: &StreamingConfig,
    ) -> impl Bundle {
        let detail = eye.and_then(|p| self.detail(PlantView::new(p, config)));
        let visibility = if detail.is_some() {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        (self, detail.unwrap_or_default(), visibility)
    }

    /// Only changed horizontal views visit the patch query. No vertex buffer
    /// changes when switching grids or fading out distant plants.
    pub(crate) fn update(
        anchor: RenderAnchor<'_, '_>,
        config: Res<'_, StreamingConfig>,
        mut last: Local<'_, Option<PlantView>>,
        mut patches: Query<'_, '_, (&Self, &mut MeshTag, &mut Visibility)>,
    ) {
        let Some(eye) = anchor.eye() else {
            *last = None;
            return;
        };
        let view = PlantView::new(eye, &config);
        if last.replace(view) == Some(view) {
            return;
        }
        for (patch, mut tag, mut visibility) in &mut patches {
            if let Some(detail) = patch.detail(view) {
                tag.set_if_neq(detail);
                visibility.set_if_neq(Visibility::Inherited);
            } else {
                visibility.set_if_neq(Visibility::Hidden);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_world::StreamingAnchor;

    /// A completed mesh can arrive several frames after the camera stops.
    /// Its initial tag and visibility must not depend on another camera move.
    #[test]
    fn new_plant_patch_respects_a_stationary_eye_then_follows_it() {
        let mut world = World::new();
        world.init_resource::<StreamingConfig>();
        let anchor = world
            .spawn((StreamingAnchor, GlobalTransform::default()))
            .id();
        let mut schedule = Schedule::default();
        schedule.add_systems(PlantPatch::update);
        schedule.run(&mut world);
        let pos = ChunkPos(IVec3::X * 10);
        let bundle = PlantPatch::from(pos)
            .bundle(Some(Vec3::ZERO), world.resource::<StreamingConfig>());
        let patch = world.spawn(bundle).id();
        assert_eq!(world.get::<Visibility>(patch), Some(&Visibility::Hidden));
        schedule.run(&mut world);
        assert_eq!(world.get::<Visibility>(patch), Some(&Visibility::Hidden));

        world
            .entity_mut(anchor)
            .insert(GlobalTransform::from_translation(pos.origin().as_vec3()));
        schedule.run(&mut world);
        assert_eq!(
            world.get::<Visibility>(patch),
            Some(&Visibility::Inherited)
        );
        assert_eq!(world.get::<MeshTag>(patch).unwrap().value, 0);
    }

    /// Test each blend band from a negative chunk. The fraction of plants
    /// using the next LOD must increase without disturbing the outer fade.
    #[test]
    fn grid_transitions_stagger_before_the_outer_fade() {
        let patch = PlantPatch::from(ChunkPos(IVec3::new(-1, 0, -2)));
        let tag = |distance| {
            patch
                .detail(PlantView {
                    eye: Vec2::new(distance, -48.),
                    reach: 200.,
                })
                .map(|tag| tag.value)
        };
        assert_eq!(tag(0.), Some(0));
        for (lod, cut) in [30., 70., 100., 150.].into_iter().enumerate() {
            assert_eq!(tag(cut - 9.), Some(lod as u32));
            let mid = tag(cut).unwrap();
            assert_eq!(mid & 2047, lod as u32);
            assert!((127..=129).contains(&(mid >> 11)));
            // The final transition can overlap the independent distance fade.
            let after = tag(cut + 9.).unwrap();
            assert_eq!(after & 7, lod as u32 + 1);
            assert_eq!(after >> 11, 0);
        }
        let edge = tag(168.).unwrap();
        assert_eq!(edge & 7, 4);
        assert!((120..=136).contains(&(edge >> 3)));
        assert!(tag(184.).is_none());
    }
}
