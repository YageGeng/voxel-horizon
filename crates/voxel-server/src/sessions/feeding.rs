//! Ordered feeding settlement with one cached result per connection.

use super::*;
use voxel_physics::Ray;
use voxel_world::{Animal, ReadVoxels};

impl SessionContext<'_, '_> {
    /// Replay only the latest response. Neither inventory, cooldown nor observer actions repeat.
    pub(super) fn feed(
        &mut self,
        conn: ConnectionId,
        id: NetEntityId,
        request_id: u64,
        slot: u8,
        item: u16,
    ) {
        let Some(peer) = self.sessions.peers.get_mut(&conn) else {
            return;
        };
        let Some(session) = &mut peer.session else {
            return;
        };
        let last = session.last_feed.map_or(0, |record| record.0);
        if request_id <= last {
            if let Some((previous, target, result)) = session.last_feed
                && request_id == previous
            {
                peer.controls.push_back(ControlS2C::FeedResult {
                    id: target,
                    request_id,
                    result,
                });
            }
            return;
        }
        let anchor = session.anchor;
        // A guessed ID cannot target a baseline still blocked in the reliable FIFO.
        let known = session.known_animals.get(&id).is_some_and(Option::is_some);
        let tick = Tick(self.sessions.tick);
        let result = if request_id != last + 1 {
            FeedOutcome::Busy
        } else if !known {
            FeedOutcome::Gone
        } else {
            self.offer(conn, anchor, id, slot, item)
        };
        if let Some(peer) = self.sessions.peers.get_mut(&conn)
            && let Some(session) = &mut peer.session
        {
            if request_id == last + 1 {
                session.last_feed = Some((request_id, id, result));
            }
            if result == FeedOutcome::Fed
                && let Ok((player, _)) = self.players.get(anchor)
            {
                peer.controls.push_back(player.inventory_sync());
            }
            peer.controls.push_back(ControlS2C::FeedResult {
                id,
                request_id,
                result,
            });
        }
        if result == FeedOutcome::Fed {
            for peer in self.sessions.peers.values_mut() {
                if peer.session.as_ref().is_some_and(|session| {
                    session.known_animals.contains_key(&id)
                }) {
                    peer.controls
                        .push_back(ControlS2C::AnimalAte { id, started: tick });
                }
            }
        }
    }

    /// Verify the exact stack and recast against every active body before the one atomic debit.
    fn offer(
        &mut self,
        conn: ConnectionId,
        anchor: Entity,
        id: NetEntityId,
        slot: u8,
        item: u16,
    ) -> FeedOutcome {
        let Ok((mut player, _)) = self.players.get_mut(anchor) else {
            return FeedOutcome::Busy;
        };
        if player.menu.is_some() || player.mining.is_some() {
            return FeedOutcome::Busy;
        }
        let Some(target) = self
            .animals
            .active()
            .values()
            .find(|animal| animal.replication_id == Some(id.0))
        else {
            return FeedOutcome::Gone;
        };
        let selected = usize::from(slot);
        if slot >= 9
            || player.hotbar != slot
            || !self.diets.accepts(target.kind(), item)
            || !player.inventory.stack(selected).is_some_and(|stack| {
                stack.is_valid() && stack.item.id() == item
            })
        {
            return FeedOutcome::WrongFood;
        }
        let ray = Ray {
            origin: player.eye(),
            dir: *player.facing(),
        };
        let terrain = self.actions.world();
        let view = terrain.view();
        if view.block(ray.origin.floor().as_ivec3()).is_none() {
            return FeedOutcome::OutOfReach;
        }
        let recast = |ray: Ray, tolerance| {
            let block = ray
                .cast_boxes(Animal::REACH, |cell| {
                    if view.block(cell).is_none() {
                        return &[voxel_block::Aabb::FULL];
                    }
                    view.selection(cell).map_or(&[], |pick| pick.bounds)
                })
                .map(|hit| ray.origin.distance(hit.point));
            let bodies = self.animals.active().values().filter_map(|animal| {
                let id = animal.replication_id?;
                Some((id, animal.kind(), animal.position(), id))
            });
            Animal::pick(ray, block, bodies, tolerance)
        };
        // Aim tolerance can suggest a point on a real face. Only an unobstructed
        // strict recast to that same life can authorize spending food.
        let Some((visible, corrected)) = recast(ray, 0.08) else {
            return FeedOutcome::OutOfReach;
        };
        if visible != id.0
            || corrected.is_some_and(|witness| {
                recast(witness, 0.).map(|(hit, _)| hit) != Some(id.0)
            })
        {
            return FeedOutcome::OutOfReach;
        }
        if target.cooldown() != 0
            || target.action == voxel_core::AnimalAction::Eat
        {
            return FeedOutcome::Full;
        }
        if target.action == voxel_core::AnimalAction::Recover {
            return FeedOutcome::Busy;
        }
        let Some(target) = self
            .animals
            .live_mut()
            .find(|animal| animal.replication_id == Some(id.0))
        else {
            return FeedOutcome::Gone;
        };
        if player.inventory.take_one(selected).is_none() {
            return FeedOutcome::WrongFood;
        }
        let tick = self.sessions.tick;
        player.swing_tick = Some(Tick(tick));
        target.fed(conn.0, tick);
        FeedOutcome::Fed
    }
}
