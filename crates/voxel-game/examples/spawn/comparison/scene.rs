//! Fixed benchmark camera poses in the loaded spawn column.
use bevy::{ecs::system::SystemParam, prelude::*};
use voxel_block::BlockId;
use voxel_player::{LocalPlayer, Look, Player, PlayerCamera};
use voxel_world::{ReadVoxels, VoxelReader};

/// Named camera poses used by the in-window comparison.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Viewpoint {
    Hillside,
    Wall,
    Cave,
    Buried,
}

impl Viewpoint {
    pub(super) const SCENES: [(&'static str, Self); 4] = [
        ("hillside", Self::Hillside),
        ("wall", Self::Wall),
        ("cave", Self::Cave),
        ("buried", Self::Buried),
    ];
}

/// Selects the local body independently from the camera's transform.
type LocalBody = (With<Player>, With<LocalPlayer>);

/// All poses share the streamed columns. Only the camera moves underground.
#[derive(SystemParam)]
pub(super) struct Scene<'w, 's> {
    reader: VoxelReader<'w, 's>,
    player: Single<'w, 's, (&'static Transform, &'static mut Look), LocalBody>,
    camera: Single<
        'w,
        's,
        &'static mut Transform,
        (With<PlayerCamera>, Without<Player>),
    >,
}

impl Scene<'_, '_> {
    /// Picks the longest clear line along +Z under the spawn column, breaking ties in storage order.
    fn cave_eye(&self) -> Option<Vec3> {
        let world = self.reader.view();
        let mut best = 0;
        let mut eye = None;
        for y in -126..32 {
            for x in 1..31 {
                let mut run = 0;
                for z in 1..31 {
                    let p = IVec3::new(x, y, z);
                    if world.block(p) == Some(BlockId::AIR)
                        && world.block(p + IVec3::Y) == Some(BlockId::AIR)
                    {
                        run += 1;
                        if run > best && run >= 2 {
                            best = run;
                            eye = Some(
                                (p - IVec3::Z * (run - 1)).as_vec3()
                                    + Vec3::new(0.5, 1.5, 0.5),
                            );
                        }
                    } else {
                        run = 0;
                    }
                }
            }
        }
        eye
    }

    /// Switches the camera without changing player physics or regenerating the initial terrain.
    pub(super) fn place(
        &mut self,
        scene: Viewpoint,
    ) -> Result<(), &'static str> {
        let feet = self.player.0.translation;
        let (eye, yaw) = match scene {
            Viewpoint::Hillside => {
                (feet + Vec3::Y * Player::EYE_HEIGHT, std::f32::consts::PI)
            },
            Viewpoint::Wall => (feet + Vec3::Y * Player::EYE_HEIGHT, 0.),
            Viewpoint::Cave => (
                self.cave_eye().ok_or("no clear underground gallery")?,
                std::f32::consts::PI,
            ),
            Viewpoint::Buried => {
                let eye = Vec3::new(0.5, -110.5, 0.5);
                if !self.reader.block(eye.floor().as_ivec3()).is_some_and(
                    |id| self.reader.registry().state(id).is_full_occluder(),
                ) {
                    return Err(
                        "expected a full occluder at the buried spectator viewpoint",
                    );
                }
                (eye, 0.)
            },
        };
        self.camera.translation = eye - feet;
        self.player.1.yaw = yaw;
        self.player.1.pitch = 0.;
        Ok(())
    }
}
