//! Local view demand and retries for missing terrain.
use super::*;
/// Receive the negotiated near ring automatically. Order the remaining missing columns by
/// distance band and viewing direction without sorting on every frame.
#[derive(Default, TypedBuilder)]
pub(in crate::net::session) struct ColumnRequests {
    pub(in crate::net::session) radius: u8,
    #[builder(default)]
    view: Option<(IVec2, IVec2)>,
    complete: HashSet<IVec2>,
    outstanding: HashMap<IVec2, Duration>,
    queue: VecDeque<IVec2>,
}

impl ColumnRequests {
    /// A complete column releases a request slot even if its last fragment arrived first.
    pub(super) fn installed(&mut self, key: IVec2) {
        self.complete.insert(key);
        self.outstanding.remove(&key);
    }

    /// Forget both received and requested data when the ordered subscription ends.
    pub(super) fn forget(&mut self, key: &IVec2) {
        self.complete.remove(key);
        self.outstanding.remove(key);
        self.view = None;
    }

    /// Bound retries independently of frame rate and forget obsolete demand after a teleport.
    pub(super) fn next(
        &mut self,
        center: ChunkPos,
        yaw: f32,
        now: Duration,
    ) -> Vec<[i32; 2]> {
        let ray = (Quat::from_rotation_y(yaw) * Vec3::NEG_Z).xz();
        let view = (center.0.xz(), ray.round().as_ivec2());
        let radius = ChunkPlanner::data_radius(self.radius.into());
        let previous = self.outstanding.len();
        self.outstanding.retain(|key, sent| {
            (*key - view.0).as_vec2().length_squared() <= radius * radius
                && now.saturating_sub(*sent) < Duration::from_secs(3)
        });
        if self.view != Some(view) || previous != self.outstanding.len() {
            self.view = Some(view);
            let bootstrap = ChunkPlanner::spawn_radius(self.radius);
            self.queue = ChunkPlanner::columns(center, radius)
                .filter(|key| {
                    // The server seeds the lighting halo and four adjacent meshes on each move.
                    (*key - view.0).as_vec2().length_squared()
                        > bootstrap * bootstrap
                        && !self.complete.contains(key)
                        && !self.outstanding.contains_key(key)
                })
                .collect();
            self.queue.make_contiguous().sort_unstable_by_key(|key| {
                let delta = *key - view.0;
                let band = delta.abs().max_element();
                (
                    band,
                    -delta.dot(view.1),
                    delta.length_squared(),
                    key.to_array(),
                )
            });
        }
        let free = MAX_COLUMN_REQUESTS.saturating_sub(self.outstanding.len());
        let mut keys = Vec::new();
        while keys.len() < free.min(6) {
            let Some(key) = self.queue.pop_front() else {
                break;
            };
            if !self.complete.contains(&key) {
                self.outstanding.insert(key, now);
                keys.push(key.to_array());
            }
        }
        keys
    }
}

impl NetSession {
    /// Send one bounded request after gameplay traffic. Replan if the reliable link is full.
    pub(in crate::net) fn request_columns(
        mut session: ResMut<'_, Self>,
        spawn: Res<'_, RemoteSpawn>,
        local: Query<'_, '_, (&PhysicsPos, Option<&Look>), With<LocalPlayer>>,
        time: Res<'_, Time<Real>>,
    ) {
        let Some(epoch) = session.epoch else {
            return;
        };
        if !session.pending_controls.is_empty() {
            return;
        }
        let (position, yaw) =
            local.single().map_or((spawn.0, 0.), |(p, look)| {
                (p.curr, look.map_or(0., |look| look.yaw))
            });
        let center = ChunkPos::from_world(position.floor().as_ivec3()).0;
        let keys = session.terrain.requests.next(center, yaw, time.elapsed());
        if keys.is_empty() {
            return;
        }
        let request = ControlC2S::RequestColumns { epoch, keys };
        match session.client.send_control_ref(&request) {
            Ok(()) => {},
            Err(voxel_net::NetError::Full) => {
                // Hints depend on the current view. Replan on the next
                // frame instead of queuing stale demand ahead of gameplay.
                if let ControlC2S::RequestColumns { keys, .. } = request {
                    let demand = &mut session.terrain.requests;
                    for key in keys {
                        demand.outstanding.remove(&IVec2::from_array(key));
                    }
                    demand.view = None;
                }
            },
            Err(error) => {
                tracing::warn!("could not request terrain columns: {error}");
                session.client.disconnect(error.to_string());
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Prioritize the facing side within each distance band and retry only missing data.
    #[test]
    fn view_demand_is_bounded_directional_and_retried() {
        let center = ChunkPos(IVec3::new(-3, 9, 7));
        let mut demand = ColumnRequests::builder()
            .radius(6)
            .complete(default())
            .outstanding(default())
            .queue(default())
            .build();
        let front = demand.next(center, 0., Duration::ZERO);
        assert_eq!(front.len(), 6);
        assert!(front[0][1] < center.0.z);
        let second = demand.next(center, 0., Duration::ZERO);
        assert!(second.iter().all(|key| !front.contains(key)));
        assert_eq!(demand.outstanding.len(), MAX_COLUMN_REQUESTS);
        assert!(demand.next(center, 0., Duration::from_secs(2)).is_empty());
        let loaded = IVec2::from_array(front[0]);
        demand.complete.insert(loaded);
        let retry = demand.next(center, 0., Duration::from_secs(3));
        assert!(retry.contains(&front[1]));
        assert!(!retry.contains(&front[0]));
        // A distant jump must free all outstanding slots without waiting for timeouts.
        let moved = ChunkPos(IVec3::new(500, 9, 500));
        let back =
            demand.next(moved, std::f32::consts::PI, Duration::from_secs(3));
        assert!(back[0][1] > moved.0.z);
        assert!(back.iter().all(|key| {
            (IVec2::from_array(*key) - moved.0.xz()).length_squared() <= 56
        }));
    }
}
