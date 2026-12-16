//! Bounded admission, view changes and ordered column lifetimes.
use super::*;

impl ChunkReplicator {
    /// Match the planner's 1.5-column lighting halo, including unload hysteresis.
    fn data_radius_sq(&self, margin: u8) -> u64 {
        (2 * (u64::from(self.radius) + u64::from(margin)) + 3).pow(2) / 4
    }

    /// Both terrain and landmark interest use widened coordinates so opposite world edges never wrap.
    pub(super) fn horizontal_sq(key: IVec2, center: IVec2) -> u64 {
        u64::from(key.x.abs_diff(center.x)).pow(2)
            + u64::from(key.y.abs_diff(center.y)).pow(2)
    }

    /// Terrain and visible items share the authoritative interest circle.
    pub(crate) fn sees_drop(&self, center: ChunkPos, position: Vec3) -> bool {
        let key = ChunkPos::from_world(position.floor().as_ivec3()).0.0.xz();
        Self::horizontal_sq(key, center.0.xz()) <= self.data_radius_sq(0)
    }

    /// Animals require a complete accepted column baseline and an unexpired subscription.
    pub(crate) fn sees_animal(&self, position: Vec3) -> bool {
        let key = ChunkPos::from_world(position.floor().as_ivec3()).0.0.xz();
        self.installed.contains_key(&key)
            && self.subscriptions.contains_key(&key)
    }

    /// Admit new columns in client order without granting access to distant or duplicate terrain.
    pub fn request_columns(
        &mut self,
        epoch: ChunkEpoch,
        center: ChunkPos,
        keys: &[[i32; 2]],
    ) {
        if self.epoch != epoch || keys.len() > MAX_COLUMN_REQUESTS {
            return;
        }
        let reach = self.data_radius_sq(0);
        for &[x, z] in keys {
            if self.pending.len() >= Self::PENDING_LIMIT {
                break;
            }
            let key = IVec2::new(x, z);
            if ChunkPos(IVec3::new(x, 0, z)).in_world()
                && Self::horizontal_sq(key, center.0.xz()) <= reach
                && !self.installed.contains_key(&key)
                && !self.pending.contains(&key)
            {
                self.pending.push_back(key);
            }
        }
    }

    /// Only repair a previously published baseline in the current subscription.
    pub fn request(&mut self, epoch: ChunkEpoch, pos: ChunkPos) {
        let key = pos.0.xz();
        if self.epoch == epoch
            && pos.in_world()
            && self.installed.contains_key(&key)
            && !self.pending.contains(&key)
        {
            if self.pending.len() < Self::PENDING_LIMIT {
                self.repairs.remove(&key);
                self.pending.push_front(key);
            } else {
                self.repairs.insert(key);
            }
        }
    }

    /// Prioritize repairs when capacity returns without evicting an in-flight encoder.
    pub(super) fn refill(&mut self) {
        let free = Self::PENDING_LIMIT - self.pending.len();
        // A saturated initial transfer must complete before recapturing its latest state.
        let ready: Vec<_> = self
            .repairs
            .extract_if(|key| !self.pending.contains(key))
            .take(free)
            .collect();
        for key in ready {
            self.pending.push_front(key);
        }
    }

    /// Announce a column once, including when a transfer spans multiple ticks.
    pub(super) fn open_column(
        &mut self,
        ctx: &mut ChunkDelivery<'_, '_, '_>,
        key: IVec2,
    ) -> Result<u64, NetError> {
        use std::collections::hash_map::Entry;
        // Advance the sequence only after the transport accepts the ordered announcement.
        let id = match self.subscriptions.entry(key) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let id = self.next_subscription;
                ctx.host.send_control(
                    ctx.conn,
                    ControlS2C::OpenColumn {
                        epoch: self.epoch,
                        key: key.to_array(),
                        subscription: id,
                    },
                )?;
                self.next_subscription += 1;
                entry.insert(id);
                id
            },
        };
        Ok(id)
    }

    /// Recenter only on horizontal movement. A small proactive safety ring avoids a handshake RTT.
    pub(super) fn recenter(
        &mut self,
        ctx: &mut ChunkDelivery<'_, '_, '_>,
    ) -> Result<(), NetError> {
        let center = ctx.center.0.xz();
        if self.last_center == Some(center) {
            return Ok(());
        }
        // A partial unload can fill the control queue. Even a return to the previous center
        // must recompute its bootstrap ring after any keys have been retired.
        self.last_center = None;
        let keep = self.data_radius_sq(ctx.margin);
        let mut expired: Vec<_> = self
            .subscriptions
            .keys()
            .copied()
            .filter(|&key| Self::horizontal_sq(key, center) > keep)
            .collect();
        expired.sort_unstable_by_key(|key| key.to_array());

        // Evict complete columns on the ordered control stream, including any partly sent column.
        for batch in expired.chunks(MAX_COLUMN_UNLOADS) {
            // One key retires the entire stack, avoiding 116 repeated coordinates.
            ctx.host.send_control(
                ctx.conn,
                ControlS2C::UnloadColumns {
                    epoch: self.epoch,
                    keys: batch.iter().map(|key| key.to_array()).collect(),
                },
            )?;
            for key in batch {
                self.subscriptions.remove(key);
                self.repairs.remove(key);
                self.installed.remove(key);
                self.jobs.remove(key);
            }
        }
        self.deltas.retain(|d| {
            self.subscriptions.get(&IVec2::new(d.pos[0], d.pos[2]))
                == Some(&d.subscription)
        });
        let reach = self.data_radius_sq(0);
        self.pending.retain(|key| {
            Self::horizontal_sq(*key, center) <= reach
                || self.subscriptions.contains_key(key)
        });
        let radius = ChunkPlanner::spawn_radius(self.radius);
        let mut nearby: Vec<_> = ChunkPlanner::columns(ctx.center, radius)
            .filter(|k| !self.installed.contains_key(k))
            .collect();
        nearby.sort_unstable_by_key(|&k| {
            (Self::horizontal_sq(k, center), k.to_array())
        });
        // A missing dependency of the first visible mesh precedes distant prefetch.
        self.pending.retain(|key| !nearby.contains(key));
        // Only unannounced prefetch can be displaced. Retry bootstrap after the next drain.
        let mut complete = true;
        for key in nearby.into_iter().rev() {
            if self.pending.len() == Self::PENDING_LIMIT {
                let Some(index) = self.pending.iter().rposition(|k| {
                    !self.subscriptions.contains_key(k)
                        && Self::horizontal_sq(*k, center) as f32
                            > radius * radius
                }) else {
                    complete = false;
                    continue;
                };
                self.pending.remove(index);
            }
            self.pending.push_front(key);
        }
        self.last_center = complete.then_some(center);
        Ok(())
    }
}
