//! Held light: a light source in the player's hand lights the faces around it with its own
//! color, fading out about 11 blocks away.

use voxel_render::{HandLight, HeldLight};

use super::*;

/// Ground point the tests read, under the top-down eye.
const POINT: Vec3 = Vec3::new(-1.2, 0., -1.2);
/// A torch's light in the main hand.
const TORCH: HandLight = HandLight {
    level: 14.,
    color: Vec3::new(1.0, 0.55, 0.25),
};

impl Scene {
    /// The dark top-down ground scene: no sun, sky or block light, only what hands hold.
    fn held() -> Self {
        let mut scene = Self::ambient(0.);
        scene.spawn_ground(&[ambient::quadrant(POINT, 0, 0, false)]);
        scene
    }

    /// Enable the production cubemap path without combining the two readback targets.
    pub(super) fn local_shadows(
        &mut self,
        colored: voxel_render::ColoredLight,
    ) {
        let mut options = voxel_render::ShaderProfile::Low.options();
        options.lighting.ambient = true;
        options.lighting.held_light = true;
        options.lighting.local_shadows = true;
        options.lighting.colored_light = colored;
        options.post.render_scale = 1.;
        self.app
            .world_mut()
            .entity_mut(self.views.first().expect("shadow reference view").1)
            .insert(bevy::camera::ShadowLodOrigin);
        self.app
            .insert_resource(State::new(GameState::InGame))
            .insert_resource(options)
            .insert_resource(voxel_core::DayTime {
                ticks: 0,
                advance: false,
            });
    }

    /// Holds `main` in the main hand at `origin`.
    fn hold(&mut self, origin: Vec3, main: HandLight) {
        self.app.insert_resource(HeldLight {
            origin,
            main,
            off: HandLight::default(),
        });
    }
}

/// A torch held two blocks above the ground lights it warmly; held 15 blocks away it leaves
/// the ground as dark as an empty hand.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn held_torches_light_only_nearby_faces() {
    let mut scene = Scene::held();
    let dark = scene.ground("empty hands", &[POINT]);
    scene.hold(POINT + Vec3::Y * 2., TORCH);
    let near = scene.ground("torch near", &[POINT]);
    scene.hold(POINT + Vec3::new(0., 2., -15.), TORCH);
    let far = scene.ground("torch far", &[POINT]);
    for ((view, dark), ((_, near), (_, far))) in
        dark.iter().zip(near.iter().zip(&far))
    {
        let (dark, near, far) = (dark[0], near[0], far[0]);
        assert!(
            near.element_sum() > dark.element_sum() + 0.3,
            "{view}: torch near {near}, empty hands {dark}"
        );
        assert!(
            near.x > near.z + 0.1,
            "{view}: torch light {near} is not warm"
        );
        assert!(
            far.abs_diff_eq(dark, 0.002),
            "{view}: torch far {far}, empty hands {dark}"
        );
    }
}

/// Hands without light render exactly as with held light compiled out.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn unlit_hands_match_held_light_off() {
    let mut scene = Scene::held();
    scene.hold(POINT + Vec3::Y * 2., HandLight::default());
    let empty = scene.frames("empty hands");
    scene.compile(|features| features.held_light = false);
    let off = scene.frames("held light off");
    for ((view, empty), (_, off)) in empty.iter().zip(&off) {
        let worst = empty
            .iter()
            .zip(off)
            .map(|(a, b)| (*a - *b).abs().max_element())
            .fold(0., f32::max);
        assert!(worst < 1e-3, "{view}: pixels differ by up to {worst}");
    }
}

/// A cubemap occluder between the hand and a cave floor shadows the latter
/// without hiding it from the camera. Dropping the torch releases the map.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn local_shadow_follows_the_held_source() {
    let mut scene = Scene::held();
    scene.local_shadows(voxel_render::ColoredLight::Off);
    let near = Vec3::new(-1.2, 2., POINT.z);
    let far = Vec3::new(1.2, 2., POINT.z);
    scene.hold(far, TORCH);
    let open = scene.ground("unobstructed point light", &[POINT]);
    scene.spawn_unlit(
        Color::BLACK,
        Vec3::new(0.2, 3., 4.),
        Vec3::new(0., 1.5, POINT.z),
    );
    let hidden = scene.ground("lamp behind a wall", &[POINT]);
    scene.hold(near, TORCH);
    let moved = scene.ground("lamp moves around the wall", &[POINT]);
    for (((view, clear), (_, blocked)), (_, lit)) in
        open.iter().zip(hidden).zip(moved)
    {
        let clear = clear[0].element_sum();
        let blocked = blocked[0].element_sum();
        let lit = lit[0].element_sum();
        assert!(
            clear > 0.2 && blocked < clear * 0.35 && lit > clear,
            "{view}: unobstructed {clear}, blocked {blocked}, moved {lit}"
        );
    }
    let count = |app: &mut App| {
        let world = app.world_mut();
        world.query::<&PointLight>().iter(world).count()
    };
    assert_eq!(count(&mut scene.app), 1);
    scene.hold(near, HandLight::default());
    scene.app.update();
    assert_eq!(count(&mut scene.app), 0);
}
