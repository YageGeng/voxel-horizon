//! Reliable wildlife lifetimes, private feeding replies and per-life pose watermarks.

use super::*;
use voxel_core::{AnimalAction, AnimalKind};
use voxel_physics::{PlayerMotion, Ray, SolidQuery, VoxelCollider};
use voxel_player::{
    AnimalMotion, AnimalTarget, FeedNotice, Gesture, Hand, HandGesture,
    LocalPlayer,
};
use voxel_world::{Animal, ChunkMap, ReadVoxels, VoxelReader};

/// Request IDs and pending clicks die with the connection, independently of the block ACK FIFO.
#[derive(Default)]
pub(super) struct Wildlife {
    lives: HashMap<NetEntityId, Entity>,
    pending: HashMap<NetEntityId, u64>,
    sequence: u64,
}

impl Wildlife {
    /// Allocate an ID once at enqueue time; retransmitting the same blocked head keeps its ID.
    pub(super) fn request(
        &mut self,
        id: NetEntityId,
        slot: u8,
        item: u16,
    ) -> Option<ControlC2S> {
        if self.pending.contains_key(&id)
            || self.pending.len() >= AnimalPose::MAX_VISIBLE
        {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        self.pending.insert(id, self.sequence);
        Some(ControlC2S::FeedAnimal {
            id,
            request_id: self.sequence,
            slot,
            item,
        })
    }

    /// Complete even a vanished target's request, never turning a refusal into a block action.
    pub(super) fn result(
        &mut self,
        world: &mut World,
        id: NetEntityId,
        request: u64,
        result: FeedOutcome,
    ) {
        if self.pending.get(&id) != Some(&request) {
            return;
        }
        self.pending.remove(&id);
        let key = match result {
            FeedOutcome::Fed => {
                world.remove_resource::<FeedNotice>();
                let time = world.resource::<Time>().elapsed();
                let mut hands = world
                    .query_filtered::<&mut HandGesture, With<LocalPlayer>>();
                if let Ok(mut gesture) = hands.single_mut(world) {
                    gesture.gesture(Gesture::Interact, Hand::Main, time);
                }
                return;
            },
            FeedOutcome::Full => "hud.animal.full",
            FeedOutcome::Busy => "hud.animal.busy",
            FeedOutcome::Gone
            | FeedOutcome::OutOfReach
            | FeedOutcome::WrongFood => "hud.animal.unavailable",
        };
        let until = world.resource::<Time<Real>>().elapsed_secs_f64() + 1.25;
        world.insert_resource(FeedNotice {
            id: id.0,
            key,
            until,
        });
    }

    /// Only reliable spawns create mirrors. The column may still be crossing a bulk stream.
    pub(super) fn spawn(
        &mut self,
        world: &mut World,
        server_tick: Tick,
        kind: AnimalKind,
        pose: AnimalPose,
        feed_cooldown: u16,
    ) -> Result<(), String> {
        if self.lives.contains_key(&pose.id)
            || self.lives.len() >= AnimalPose::MAX_VISIBLE
        {
            return Err("duplicate or excess wildlife baseline".into());
        }
        let now = world.resource::<Time<Real>>().elapsed_secs_f64();
        // A restored or re-entering life can still be full without any Eat sample.
        let mut track = Track::builder()
            .kind(kind)
            .full_until(server_tick.0.saturating_add(u64::from(feed_cooldown)))
            .build();
        track.push(server_tick, pose, now);
        let entity = world
            .spawn((
                Name::new(format!("Wildlife {}", kind.name())),
                AnimalTarget {
                    id: pose.id.0,
                    kind,
                    full: feed_cooldown != 0,
                },
                AnimalMotion::default(),
                track,
                Transform::from_translation(pose.position.into()),
                Visibility::Hidden,
            ))
            .id();
        self.lives.insert(pose.id, entity);
        Ok(())
    }

    /// Retire the visible lifetime and its children only on a reliable departure.
    pub(super) fn despawn(&mut self, world: &mut World, id: NetEntityId) {
        if let Some(entity) = self.lives.remove(&id) {
            world.despawn(entity);
        }
    }

    /// Merge a reliable meal into an existing track without creating a missing mirror.
    pub(super) fn ate(
        &self,
        world: &mut World,
        id: NetEntityId,
        started: Tick,
    ) {
        if let Some(&entity) = self.lives.get(&id)
            && let Some(mut track) = world.get_mut::<Track>(entity)
        {
            track.ate(started);
        }
    }

    /// Filter ticks independently, so datagrams split on one server step can arrive in any order.
    pub(super) fn poses(
        &self,
        world: &mut World,
        tick: Tick,
        poses: Vec<AnimalPose>,
    ) {
        let now = world.resource::<Time<Real>>().elapsed_secs_f64();
        for pose in poses {
            if let Some(&entity) = self.lives.get(&pose.id)
                && let Some(mut track) = world.get_mut::<Track>(entity)
            {
                track.push(tick, pose, now);
            }
        }
    }

    /// Recursive hierarchy despawn also releases the individual joints and mesh instances.
    pub(super) fn clear(&mut self, world: &mut World) {
        for (_, entity) in self.lives.drain() {
            world.despawn(entity);
        }
        self.pending.clear();
        world.remove_resource::<FeedNotice>();
    }
}

/// Separate the latest accepted server data from the transform selected by the local eye.
#[derive(Component, TypedBuilder)]
pub(in crate::net) struct Track {
    kind: AnimalKind,
    #[builder(default)]
    samples: VecDeque<(Tick, AnimalPose)>,
    #[builder(default)]
    received: f64,
    /// A delayed monotonic server clock prevents jitter from replaying an action.
    #[builder(default = -Track::DELAY)]
    cursor: f64,
    // Keep action time separate from the per-life pose cursor and its teleport resets.
    #[builder(default)]
    action_clock: Option<(f64, f64)>,
    #[builder(default)]
    // Retain the start watermark even when recovery shortens the playback interval.
    meal: Option<(Tick, u64)>,
    #[builder(default)]
    full_until: u64,
    #[builder(default)]
    reset: bool,
}

impl Track {
    const DELAY: f64 = 3.;

    /// Advance from the most recent observed authority time even when no more packets
    /// arrive. Ticks belonging to another entity never participate in pose rejection.
    fn action_tick(&mut self, now: f64, roster: Option<Tick>) -> f64 {
        let tps = f64::from(DayTime::TPS);
        let from_poses = self.samples.back().map_or(0., |(tick, _)| {
            tick.0 as f64 + (now - self.received) * tps
        });
        let predicted = self
            .action_clock
            .map_or(0., |(tick, at)| tick + (now - at) * tps);
        let clock = predicted
            .max(from_poses)
            .max(roster.map_or(0., |t| t.0 as f64));
        self.action_clock = Some((clock, now));
        clock
    }

    /// The same action can arrive in a reliable event, in the baseline and in several poses.
    fn ate(&mut self, started: Tick) {
        if self.meal.is_some_and(|(old, _)| old.0 >= started.0) {
            return;
        }
        self.full_until = self.full_until.max(
            started
                .0
                .saturating_add(u64::from(AnimalAction::FEED_COOLDOWN)),
        );
        let mut end = started.0.saturating_add(AnimalAction::EAT_TICKS);
        // A newer action may have overtaken the reliable notification.
        if let Some((_, pose)) = self.samples.back()
            && pose.action != AnimalAction::Eat
            && pose.started.0 > started.0
        {
            end = end.min(pose.started.0);
        }
        self.meal = Some((started, end));
    }

    /// Ignore stale traffic and start a fresh gait after a discontinuous position correction.
    fn push(&mut self, tick: Tick, pose: AnimalPose, now: f64) {
        if pose.action == AnimalAction::Wade
            && self.kind != AnimalKind::Reedheron
        {
            return;
        }
        if let Some((previous, last)) = self.samples.back() {
            if previous.0 >= tick.0 {
                return;
            }
            if Vec3::from(last.position).distance_squared(pose.position.into())
                > 9.
            {
                self.samples.clear();
                self.cursor = tick.0 as f64;
                self.reset = true;
            }
        }
        if pose.action == AnimalAction::Eat {
            self.ate(pose.started);
        } else if let Some((start, end)) = &mut self.meal
            && pose.started.0 > start.0
        {
            // Retire only playback. The separate feeding gate and watermark survive.
            *end = (*end).min(pose.started.0);
        }
        if self.samples.len() == 8 {
            self.samples.pop_front();
        }
        self.samples.push_back((tick, pose));
        self.received = now;
    }

    /// Intersect a translating torso with real collision boxes along its straight segment.
    /// Expanding each obstacle by the local body avoids axis-order corner cuts on diagonals.
    fn obstruction(
        &self,
        view: &voxel_world::WorldView<'_, '_>,
        from: Vec3,
        to: Vec3,
    ) -> Option<f32> {
        let local = Animal::bounds_at(self.kind, Vec3::ZERO);
        let swept = local.translated(from).union(&local.translated(to));
        let ray = Ray {
            origin: from,
            dir: to - from,
        };
        let mut first: Option<f32> = None;
        for cell in swept.collision_cells() {
            for shape in view.collision_boxes(cell) {
                let obstacle = shape.translated(cell.as_vec3());
                // Tangency at a resting support is legal, including exact integral feet.
                let expanded = voxel_block::Aabb {
                    // One representable step works even where a fixed decimal rounds away.
                    min: (obstacle.min - local.max).map(f32::next_up),
                    max: (obstacle.max - local.min).map(f32::next_down),
                };
                if let Some((t, _)) = ray.enter(&expanded)
                    && t < 1.
                {
                    first = Some(first.map_or(t, |old| old.min(t)));
                }
            }
        }
        first
    }

    /// Raise the feet before crossing a supported ledge, or reverse that path on descent.
    /// If terrain changed across a packet gap, hold the previous valid pose until correction.
    fn interpolate(
        &self,
        view: &voxel_world::WorldView<'_, '_>,
        from: Vec3,
        to: Vec3,
        t: f32,
    ) -> Option<Vec3> {
        if from == to || t <= 0. {
            return Some(from);
        }
        let collider = VoxelCollider::new(view);
        let clear = |p| {
            collider.separation(Animal::bounds_at(self.kind, p))
                == Some(Vec3::ZERO)
        };
        if !clear(from) {
            return None;
        }
        let linear = from.lerp_monotonic(to, t);
        if self.obstruction(view, from, to).is_none() && clear(linear) {
            return Some(linear);
        }
        let rise = (to.y - from.y).abs();
        if !(0.001..=PlayerMotion::STEP_HEIGHT + 0.001).contains(&rise) {
            return Some(from);
        }
        let (low, high, progress) = if from.y < to.y {
            (from, to, t)
        } else {
            (to, from, 1. - t)
        };
        let raised = low.with_y(high.y);
        let grounded = |p| {
            collider
                .sweep(Animal::bounds_at(self.kind, p), Vec3::NEG_Y * 0.02)
                .blocked
                .y
        };
        if !grounded(low)
            || !grounded(high)
            || self.obstruction(view, low, raised).is_some()
            || self.obstruction(view, raised, high).is_some()
        {
            return Some(from);
        }
        let contact = self
            .obstruction(view, low, high.with_y(low.y))
            .unwrap_or(1.);
        let height = low.y + rise * (progress / contact.max(0.0001)).min(1.);
        let stand = linear.with_y(height);
        Some(if clear(stand) { stand } else { from })
    }

    /// Interpolate about three ticks behind the authority. Extrapolation is capped at three
    /// more ticks and clipped to the installed solid geometry at column and wall boundaries.
    fn sample(
        &mut self,
        now: f64,
        chunks: &ChunkMap,
        reader: &VoxelReader<'_, '_>,
    ) -> Option<(Vec3, f32, AnimalPose)> {
        let &(tick, newest) = self.samples.back()?;
        let column = |feet: Vec3| {
            voxel_chunk::ChunkPos::from_world(feet.floor().as_ivec3())
                .0
                .0
                .xz()
        };
        if !chunks.0.ready(column(newest.position.into())) {
            return None;
        }
        let tps = f64::from(DayTime::TPS);
        let time = tick.0 as f64 + (now - self.received) * tps - Self::DELAY;
        self.cursor = self.cursor.max(time);
        while self
            .samples
            .get(1)
            .is_some_and(|(t, _)| t.0 as f64 <= self.cursor)
        {
            self.samples.pop_front();
        }
        let &(start, a) = self.samples.front()?;
        let origin = Vec3::from(a.position);
        let convert = std::f32::consts::TAU / 65536.;
        let (feet, yaw) = if let Some(&(end, b)) = self.samples.get(1) {
            let t = ((self.cursor - start.0 as f64) / (end.0 - start.0) as f64)
                .clamp(0., 1.) as f32;
            let arc = b.yaw.wrapping_sub(a.yaw).cast_signed();
            (
                self.interpolate(&reader.view(), origin, b.position.into(), t)?,
                (f32::from(a.yaw) + t * f32::from(arc)) * convert,
            )
        } else {
            let dt =
                ((self.cursor - start.0 as f64) / tps).clamp(0., 0.1) as f32;
            let delta = Vec3::from(a.velocity.map(f32::from)) * (dt / 256.);
            let mut at = origin;
            if delta.length_squared() > 0.
                && chunks.0.ready(column(origin + delta))
            {
                let view = reader.view();
                let step = VoxelCollider::new(&view)
                    .sweep(Animal::bounds_at(self.kind, origin), delta);
                at += step.delta;
            }
            (at, f32::from(a.yaw) * convert)
        };
        chunks.0.ready(column(feet)).then_some((feet, yaw, a))
    }
}

impl NetSession {
    /// Gate presentation and picking on the client's actual installed mirror.
    pub(in crate::net) fn present_animals(
        session: Res<'_, NetSession>,
        time: Res<'_, Time<Real>>,
        chunks: Res<'_, ChunkMap>,
        reader: VoxelReader<'_, '_>,
        mut animals: Query<
            '_,
            '_,
            (
                &mut Track,
                &mut Transform,
                &mut Visibility,
                &mut AnimalTarget,
                &mut AnimalMotion,
            ),
        >,
    ) {
        let now = time.elapsed_secs_f64();
        for (
            mut track,
            mut transform,
            mut visibility,
            mut target,
            mut motion,
        ) in &mut animals
        {
            let clock = track.action_tick(now, session.last_tick);
            let Some((feet, yaw, pose)) = track.sample(now, &chunks, &reader)
            else {
                visibility.set_if_neq(Visibility::Hidden);
                continue;
            };
            visibility.set_if_neq(Visibility::Inherited);
            // A stationary root does not need hierarchy propagation or a change tick.
            let next = Transform {
                translation: feet,
                rotation: Quat::from_rotation_y(yaw),
                ..*transform
            };
            transform.set_if_neq(next);
            // Only animation is delayed. Food eligibility follows the undelayed clock.
            let at = clock - Track::DELAY;
            let full = clock < track.full_until as f64;
            if target.full != full {
                target.full = full;
            }
            let (action, elapsed) = if let Some((start, end)) = track.meal
                && (start.0 as f64..end as f64).contains(&at)
                && pose.action != AnimalAction::Recover
            {
                (AnimalAction::Eat, at - start.0 as f64)
            } else if pose.action == AnimalAction::Eat {
                (AnimalAction::Idle, 0.)
            } else {
                (pose.action, (at - pose.started.0 as f64).max(0.))
            };
            motion.action = action;
            motion.elapsed = elapsed as f32 / DayTime::TPS as f32;
            motion.reset = std::mem::take(&mut track.reset);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use std::sync::Arc;
    use voxel_chunk::{Chunk, ChunkPos};
    use voxel_world::ChunkData;

    /// Both directions across a half slab must remain selectable without penetrating its face.
    #[test]
    fn interpolation_lifts_before_crossing_a_slab_and_holds_at_a_wall() {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        for wall in [false, true] {
            let mut world = World::new();
            let mut chunks = ChunkMap::default();
            let mut layer = Chunk::Uniform(voxel_block::BlockId::AIR);
            let stone = rules.blocks.0.state_by_name("stone").unwrap();
            for x in 7..=11 {
                layer.set(ChunkPos::from_world(IVec3::new(x, 7, 8)).1, stone);
            }
            let obstacle = if wall {
                stone
            } else {
                rules.blocks.0.state_by_name("stone_slab").unwrap()
            };
            layer.set(ChunkPos::from_world(IVec3::new(9, 8, 8)).1, obstacle);
            for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                let chunk = if y == 0 || y == ChunkPos::MAX_Y - 1 {
                    layer.clone()
                } else {
                    Chunk::Uniform(voxel_block::BlockId::AIR)
                };
                chunks.0.insert(
                    ChunkPos(IVec3::Y * y),
                    world.spawn(ChunkData(Arc::new(chunk))).id(),
                );
            }
            world.insert_resource(chunks);
            world.insert_resource(rules.blocks.clone());
            world
                .run_system_once(
                    move |chunks: Res<'_, ChunkMap>,
                          reader: VoxelReader<'_, '_>| {
                        let view = reader.view();
                        let collider = VoxelCollider::new(&view);
                        let kind = AnimalKind::Sailbuck;
                        // At high elevations a decimal skin may round away. A supporting
                        // face exactly tangent to the feet must not stop level interpolation.
                        let y =
                            ((ChunkPos::MAX_Y - 1) * Chunk::SIZE + 8) as f32;
                        let from = Vec3::new(7.5, y, 8.5);
                        let track = Track::builder().kind(kind).build();
                        assert_eq!(
                            track.interpolate(&view, from, from + Vec3::X, 0.5),
                            Some(from + Vec3::X * 0.5)
                        );
                        let low = [8.60, 8.0001, 8.5];
                        let high = if wall {
                            [10.5, 8.0001, 8.5]
                        } else {
                            [9.08, 8.5001, 8.5]
                        };
                        for (start, end) in [(low, high), (high, low)] {
                            let mut track = Track::builder().kind(kind).build();
                            for (tick, position) in [(20, start), (23, end)] {
                                let pose = AnimalPose::builder()
                                    .id(NetEntityId(3))
                                    .position(position)
                                    .velocity([0; 3])
                                    .yaw(0)
                                    .action(AnimalAction::Walk)
                                    .started(Tick(20))
                                    .build();
                                track.push(Tick(tick), pose, 1.);
                            }
                            for i in 1..10 {
                                let now = 1. + f64::from(i) * 0.01;
                                let (feet, _, _) = track
                                    .sample(now, &chunks, &reader)
                                    .unwrap();
                                assert_eq!(
                                    collider.separation(Animal::bounds_at(
                                        kind, feet
                                    )),
                                    Some(Vec3::ZERO),
                                    "{feet}"
                                );
                                if wall {
                                    assert!(
                                        feet.distance(start.into()) < 0.001
                                    );
                                } else if i == 5 {
                                    assert!(
                                        (feet.x - 8.84).abs() < 0.002
                                            && (feet.y - 8.5).abs() < 0.002,
                                        "{feet}"
                                    );
                                }
                            }
                            let (feet, _, _) =
                                track.sample(1.1, &chunks, &reader).unwrap();
                            assert!(feet.distance(end.into()) < 0.001);
                        }
                    },
                )
                .unwrap();
        }
    }

    /// A lost update permits at most 100 ms of extrapolation and never crosses a wall.
    #[test]
    fn bounded_pose_history_clips_motion_and_resets_discontinuities() {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let mut world = World::new();
        let mut chunks = ChunkMap::default();
        let mut layer = Chunk::Uniform(voxel_block::BlockId::AIR);
        for y in 8..=9 {
            layer.set(
                ChunkPos::from_world(IVec3::new(9, y, 8)).1,
                rules.blocks.0.state_by_name("stone").expect("wall"),
            );
        }
        for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
            let chunk = if y == 0 {
                layer.clone()
            } else {
                Chunk::Uniform(voxel_block::BlockId::AIR)
            };
            chunks.0.insert(
                ChunkPos(IVec3::Y * y),
                world.spawn(ChunkData(Arc::new(chunk))).id(),
            );
        }
        world.insert_resource(chunks);
        world.insert_resource(rules.blocks);
        world
            .run_system_once(
                |chunks: Res<'_, ChunkMap>, reader: VoxelReader<'_, '_>| {
                    let mut track =
                        Track::builder().kind(AnimalKind::Sailbuck).build();
                    let mut pose = AnimalPose::builder()
                        .id(NetEntityId(1))
                        .position([8.5, 8., 8.5])
                        .velocity([1024, 0, 0])
                        .yaw(0)
                        .action(AnimalAction::Walk)
                        .started(Tick(1))
                        .build();
                    for tick in 1..=30 {
                        track.push(Tick(tick), pose, 1.);
                    }
                    assert_eq!(track.samples.len(), 8);
                    let (clipped, _, _) =
                        track.sample(2., &chunks, &reader).unwrap();
                    let wall_limit =
                        9. - AnimalKind::Sailbuck.size().x * 0.5 + 0.001;
                    assert!(
                        clipped.x > 8.5 && clipped.x < wall_limit,
                        "wall clip {clipped}"
                    );
                    pose.position = [16.5, 8., 8.5];
                    track.push(Tick(66), pose, 2.);
                    assert!(track.reset && track.samples.len() == 1);
                    let (moved, _, _) =
                        track.sample(6., &chunks, &reader).unwrap();
                    assert!((moved.x - 16.9).abs() < 0.001);
                    pose.position = [31.9, 8., 8.5];
                    track.push(Tick(200), pose, 6.);
                    let (edge, _, _) =
                        track.sample(7., &chunks, &reader).unwrap();
                    assert!((edge.x - 31.9).abs() < 0.001);
                },
            )
            .unwrap();
    }
}
