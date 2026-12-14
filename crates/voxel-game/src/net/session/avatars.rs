//! Verified server model catalog, one bounded download and pending player appearances.

use bevy::{
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::PathBuf,
};
use typed_builder::TypedBuilder;
use voxel_avatar::{AvatarAppearance, AvatarLibrary};
use voxel_player::{LocalIdentity, LocalPlayer};
use voxel_protocol::*;
use voxel_ui::GameSettings;
use voxel_world::SaveRoot;

#[derive(Default, TypedBuilder)]
pub(super) struct RemoteAvatars {
    #[builder(default)]
    cache: Option<PathBuf>,
    entries: HashMap<String, YsmPackEntry>,
    ready: HashSet<PackHash>,
    #[builder(default)]
    actions: HashMap<PlayerId, RemoteActionState>,
    pending: HashMap<PlayerId, PlayerAppearanceWire>,
    #[builder(default, setter(skip))]
    download: Option<Download>,
    // Keep requests gated until the existing file or completed transfer has been verified.
    #[builder(default, setter(skip))]
    cache_checks: HashMap<PackHash, Task<Option<PathBuf>>>,
    #[builder(default, setter(skip))]
    publishing: Option<Task<Result<(PackHash, PathBuf), String>>>,
    #[builder(default)]
    local_clip: Option<(String, u64, bool)>,
    #[builder(default)]
    local_swing: Option<std::time::Duration>,
    #[builder(default)]
    preference: Option<PlayerAppearanceWire>,
}

#[derive(TypedBuilder)]
struct Download {
    hash: PackHash,
    length: u32,
    bytes: Vec<u8>,
    #[builder(default)]
    received: Vec<(u32, u32)>,
}

impl From<&YsmPackEntry> for Download {
    /// Allocates one bounded buffer with initially empty coverage from validated catalog metadata.
    fn from(entry: &YsmPackEntry) -> Self {
        let length = entry.byte_len as usize;
        Self::builder()
            .hash(entry.pack_hash)
            .length(entry.byte_len)
            .bytes(vec![0; length])
            .build()
    }
}

impl Download {
    /// Assembles disjoint independently delivered slices, rejecting overlap before retaining data.
    fn receive(
        &mut self,
        offset: u32,
        total: u32,
        data: Vec<u8>,
    ) -> Result<bool, String> {
        if data.is_empty()
            || data.len() > MAX_YSM_CHUNK_BYTES
            || total != self.length
        {
            return Err("invalid YSM chunk length".into());
        }
        let end = offset
            .checked_add(data.len() as u32)
            .filter(|end| *end <= total)
            .ok_or("invalid YSM chunk offset")?;
        // Only the neighbors of the insertion point can overlap a new half-open range.
        let i = self.received.partition_point(|&(start, _)| start < offset);
        let (before, after) = self.received.split_at_mut(i);
        let left = before.last_mut();
        let right = after.first_mut();
        if left.as_ref().is_some_and(|range| range.1 > offset)
            || right.as_ref().is_some_and(|range| range.0 < end)
        {
            return Err("overlapping YSM chunks".into());
        }
        let target = self
            .bytes
            .get_mut(offset as usize..end as usize)
            .ok_or("invalid YSM chunk offset")?;
        match (
            left.filter(|range| range.1 == offset),
            right.filter(|range| range.0 == end),
        ) {
            (Some(left), Some(right)) => {
                left.1 = right.1;
                self.received.remove(i);
            },
            (Some(left), None) => left.1 = end,
            (None, Some(right)) => right.0 = offset,
            (None, None) => self.received.insert(i, (offset, end)),
        }
        target.copy_from_slice(&data);
        Ok(self.received.as_slice() == [(0, total)])
    }

    /// Verifies the assembled bytes before atomically replacing the cache entry on an I/O worker.
    fn publish(self, cache: PathBuf) -> Result<(PackHash, PathBuf), String> {
        if blake3::hash(&self.bytes).as_bytes() != &self.hash.0 {
            return Err("YSM archive digest mismatch".into());
        }
        let path = cache.join(format!("{}.zip", self.hash.to_hex()));
        fs::create_dir_all(&cache).map_err(|e| {
            format!("create YSM cache {}: {e}", cache.display())
        })?;
        let temp = cache.join(format!("{:032x}.part", fastrand::u128(..)));
        let mut file = fs::File::create_new(&temp)
            .map_err(|e| format!("create {}: {e}", temp.display()))?;
        if let Err(error) = file.write_all(&self.bytes).and_then(|()| {
            drop(file);
            fs::rename(&temp, &path)
        }) {
            let _ = fs::remove_file(&temp);
            return Err(format!(
                "publish YSM archive {}: {error}",
                path.display()
            ));
        }
        Ok((self.hash, path))
    }
}

impl RemoteAvatars {
    /// Swings at least this old have already finished and should not be replayed.
    const MAX_SWING_AGE_MS: u128 = 300;

    /// Opens this session's catalog and revalidates existing disk entries before use.
    pub(super) fn catalog(
        &mut self,
        world: &mut World,
        entries: Vec<YsmPackEntry>,
    ) -> Result<(), String> {
        if self.cache.is_some() {
            return Err("duplicate YSM catalog".into());
        }
        let cache = world
            .get_resource::<SaveRoot>()
            .map_or_else(
                || std::env::temp_dir().join("voxel-horizon"),
                |root| root.0.clone(),
            )
            .join(SaveRoot::YSM_CACHE);

        let mut hashes = HashMap::new();
        for entry in entries {
            if entry.model_id == "default"
                || entry.model_id.is_empty()
                || entry.byte_len == 0
                || entry.byte_len as usize > MAX_YSM_PACK_BYTES
                || hashes
                    .insert(entry.pack_hash, entry.byte_len)
                    .is_some_and(|old| old != entry.byte_len)
                || self.entries.insert(entry.model_id.clone(), entry).is_some()
            {
                return Err("invalid YSM catalog".into());
            }
        }
        AvatarLibrary::set_remote_catalog(
            world,
            Some(self.entries.keys().cloned().collect()),
        );
        for (hash, length) in hashes {
            let path = cache.join(format!("{}.zip", hash.to_hex()));
            let task = IoTaskPool::get().spawn(async move {
                let file = fs::File::open(&path).ok()?;
                let mut hasher = blake3::Hasher::new();
                // Bound the read even when another process enlarges the cache file.
                let size = io::copy(
                    &mut file.take(u64::from(length) + 1),
                    &mut hasher,
                )
                .ok()?;
                (size == u64::from(length)
                    && hasher.finalize().as_bytes() == &hash.0)
                    .then_some(path)
            });
            self.cache_checks.insert(hash, task);
        }
        self.cache = Some(cache);
        Ok(())
    }

    /// Exposes each model sharing the verified bytes through the avatar library.
    fn register(
        &mut self,
        world: &mut World,
        hash: PackHash,
        path: &std::path::Path,
    ) -> Result<(), String> {
        let mut library = world.resource_mut::<AvatarLibrary>();
        for entry in self
            .entries
            .values()
            .filter(|entry| entry.pack_hash == hash)
        {
            library.register_remote_pack(&entry.model_id, path)?;
        }
        self.ready.insert(hash);
        Ok(())
    }

    /// Replaces any older choice, including one currently waiting for a download.
    pub(super) fn select(
        &mut self,
        id: PlayerId,
        appearance: PlayerAppearanceWire,
    ) {
        self.pending.insert(id, appearance);
    }

    /// Drops the pending swap when its wearer disconnects.
    pub(super) fn forget(&mut self, id: &PlayerId) {
        self.pending.remove(id);
        self.actions.remove(id);
    }

    /// Projects an ordered server frame onto the remote body independently of model loading.
    pub(super) fn action(
        &mut self,
        world: &mut World,
        entity: Entity,
        id: PlayerId,
        action: RemoteActionState,
        tick: Tick,
    ) -> Result<(), String> {
        use voxel_player::{HandSwing, HotbarSelection, Inventory};
        let previous = self.actions.get(&id);
        let equipment_changed = previous.is_none_or(|p| {
            p.main_hand != action.main_hand || p.off_hand != action.off_hand
        });
        let slots = if equipment_changed {
            Some(
                [(0, action.main_hand), (Inventory::OFFHAND, action.off_hand)]
                    .into_iter()
                    .filter_map(|(slot, wire)| {
                        wire.map(|w| {
                            super::possessions::Possessions::resolve(world, w)
                                .map(|stack| (slot, stack))
                        })
                    })
                    .collect::<Result<_, _>>()?,
            )
        } else {
            None
        };
        let now = world.resource::<Time<Virtual>>().elapsed();
        let received = world.resource::<Time<Real>>().elapsed();
        let age = |start: Tick| {
            std::time::Duration::from_secs_f64(
                tick.0.saturating_sub(start.0) as f64
                    / f64::from(voxel_physics::PLAYER_FIXED_HZ),
            )
        };
        let mut player = world.entity_mut(entity);
        // Swing and clip changes leave the grip meshes and their inventory change ticks intact.
        if let Some(slots) = slots {
            player.insert((
                Inventory { slots, ..default() },
                HotbarSelection::default(),
            ));
        }
        if let Some(start) = action.swing_tick
            && previous
                .and_then(|p| p.swing_tick)
                .is_none_or(|old| start.0 > old.0)
            && age(start).as_millis() < Self::MAX_SWING_AGE_MS
            && let Some(mut swing) = player.get_mut::<HandSwing>()
        {
            swing.replay(now.saturating_sub(age(start)));
        }
        match &action.extra_anim {
            Some((name, start, locked)) => {
                player.insert(voxel_avatar::ExtraLock(*locked));
                if !previous
                    .and_then(|p| p.extra_anim.as_ref())
                    .is_some_and(|(old, at, _)| old == name && at == start)
                {
                    player.insert(voxel_avatar::RemoteAvatarClip {
                        name: Some(name.clone()),
                        received,
                        age: age(*start),
                    });
                }
            },
            None => {
                player.insert((
                    voxel_avatar::RemoteAvatarClip {
                        name: None,
                        received,
                        age: std::time::Duration::ZERO,
                    },
                    voxel_avatar::ExtraLock(false),
                ));
            },
        }
        self.actions.insert(id, action);
        Ok(())
    }

    /// Registers finished workers on the main thread before scheduling any missing digest.
    pub(super) fn poll_tasks(
        &mut self,
        world: &mut World,
    ) -> Result<(), String> {
        let mut hits = Vec::new();
        self.cache_checks
            .retain(|hash, task| match check_ready(task) {
                Some(path) => {
                    if let Some(path) = path {
                        hits.push((*hash, path));
                    }
                    false
                },
                None => true,
            });
        if let Some(result) = self.publishing.as_mut().and_then(check_ready) {
            self.publishing = None;
            hits.push(result?);
        }
        for (hash, path) in hits {
            self.register(world, hash, &path)?;
        }
        Ok(())
    }

    /// Convert changed settings only when the selected wire appearance differs.
    fn preference_update(&mut self, world: &World) -> Option<ControlC2S> {
        let settings = world.get_resource_ref::<GameSettings>()?;
        if self.preference.is_some() && !settings.is_changed() {
            return None;
        }
        let saved = &settings.avatar;
        let pref = PlayerAppearanceWire::builder()
            .model(saved.model.clone())
            .texture(saved.texture.clone())
            .config_values(
                saved
                    .configs
                    .get(&saved.model)
                    .into_iter()
                    .flatten()
                    .map(|(k, v)| (k.clone(), ConfigValueWire::Float(*v)))
                    .collect(),
            )
            .build();
        if self.preference.as_ref() == Some(&pref) {
            return None;
        }
        self.preference = Some(pref.clone());
        Some(ControlC2S::SetAppearance(pref))
    }

    /// Apply available selections and pick one missing pack across all waiters.
    fn apply_pending(
        &mut self,
        world: &mut World,
        players: &HashMap<PlayerId, Entity>,
    ) -> Option<ControlC2S> {
        if self.pending.is_empty() {
            return None;
        }
        let local = world.resource::<LocalIdentity>().0.clone();
        let local_entity = world
            .query_filtered::<Entity, With<LocalPlayer>>()
            .single(world)
            .ok();
        let mut request = None;
        self.pending.retain(|id, appearance| {
            let entry = self.entries.get(&appearance.model);
            let missing = entry.filter(|e| !self.ready.contains(&e.pack_hash));
            if let Some(entry) = missing
                && self.download.is_none()
                && self.publishing.is_none()
                && !self.cache_checks.contains_key(&entry.pack_hash)
            {
                self.download = Some(Download::from(entry));
                request = Some(ControlC2S::RequestYsmPack {
                    pack_hash: entry.pack_hash,
                });
            }
            let entity = if *id == local {
                local_entity
            } else {
                players.get(id).copied()
            };
            let Some(entity) = entity else { return true };
            let selection = if missing.is_none()
                && (appearance.model == "default" || entry.is_some())
            {
                AvatarAppearance {
                    model: appearance.model.clone(),
                    texture: appearance.texture.clone(),
                }
            } else {
                AvatarAppearance::default()
            };
            if world.get::<AvatarAppearance>(entity) != Some(&selection) {
                world.entity_mut(entity).insert(selection);
            }
            if *id != local
                && world
                    .get::<voxel_avatar::AvatarConfigValues>(entity)
                    .is_none_or(|values| {
                        values.0 != appearance.model || missing.is_none()
                    })
            {
                let values = appearance
                    .config_values
                    .iter()
                    .map(|(key, value)| {
                        let number = match value {
                            ConfigValueWire::Float(v) => *v,
                            ConfigValueWire::Bool(v) => f32::from(*v),
                            ConfigValueWire::Int(v) => *v as f32,
                        };
                        (key.clone(), number)
                    })
                    .collect();
                world.entity_mut(entity).insert(
                    voxel_avatar::AvatarConfigValues(
                        appearance.model.clone(),
                        values,
                    ),
                );
            }
            missing.is_some()
        });
        request
    }

    /// Hands the completed transfer to a worker so hashing and disk writes cannot stall a frame.
    pub(super) fn chunk(
        &mut self,
        hash: PackHash,
        offset: u32,
        total: u32,
        data: Vec<u8>,
    ) -> Result<(), String> {
        let download = self
            .download
            .as_mut()
            .filter(|d| d.hash == hash)
            .ok_or("unsolicited YSM pack")?;
        if download.receive(offset, total, data)? {
            let download =
                self.download.take().ok_or("missing YSM download")?;
            let cache = self.cache.clone().ok_or("missing YSM cache")?;
            self.publishing = Some(
                IoTaskPool::get().spawn(async move { download.publish(cache) }),
            );
        }
        Ok(())
    }
}

impl super::NetSession {
    /// Resolve cache hits before selecting a download and preserve the
    /// ordering between local preferences and requests for remote models.
    pub(super) fn sync_avatars(
        &mut self,
        world: &mut World,
    ) -> Result<(), String> {
        self.avatars.poll_tasks(world)?;
        if self.avatars.cache.is_some() {
            if let Some(update) = self.avatars.preference_update(world) {
                self.enqueue_control(update)?;
            }
            if let Some(request) =
                self.avatars.apply_pending(world, &self.players)
            {
                self.enqueue_control(request)?;
            }
        }
        Ok(())
    }

    /// Publishes changes after gameplay and animation have both completed their frame.
    pub(in crate::net) fn collect_avatar_actions(
        mut session: ResMut<'_, Self>,
        wearer: Query<
            '_,
            '_,
            (&voxel_player::HandSwing, Option<&voxel_avatar::ExtraLock>),
            With<LocalPlayer>,
        >,
        roots: Query<
            '_,
            '_,
            &voxel_avatar::AvatarRoot,
            With<voxel_avatar::LocalAvatar>,
        >,
    ) {
        let Ok((swing, lock)) = wearer.single() else {
            return;
        };
        let locked = lock.is_some_and(|lock| lock.0);
        let clip = roots.single().ok().and_then(|root| {
            let animator = root.animator();
            Some((
                animator.extra_playing()?,
                animator.extra_generation(),
                locked,
            ))
        });
        let previous = session.avatars.local_clip.as_ref().map(
            |(name, generation, locked)| (name.as_str(), *generation, *locked),
        );
        let animation = (clip != previous).then(|| {
            let name = clip.map(|(name, _, _)| name.to_owned());
            session.avatars.local_clip =
                clip.map(|(name, generation, locked)| {
                    (name.to_owned(), generation, locked)
                });
            ControlC2S::TriggerExtraAnim { name, locked }
        });
        let start = swing.start();
        let swing = (start != session.avatars.local_swing && start.is_some())
            .then_some(ControlC2S::TriggerSwing);
        session.avatars.local_swing = start;
        if animation.is_some() || swing.is_some() {
            session.forward_controls(animation.into_iter().chain(swing));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A settings change can arrive while the previous frame's intents
    /// still fill the queue, before the gameplay systems run again.
    #[test]
    fn appearance_update_retries_the_old_head_before_overflow() {
        use crate::net::session::NetSession;
        use voxel_net::{NetServer, ServerEvent, local_pair};

        let (mut server, client) = local_pair(1);
        let mut session = NetSession::new(Box::new(client), None);
        let mut world = World::new();
        world.init_resource::<GameSettings>();
        session.avatars.cache = Some(PathBuf::new());
        for _ in 0..512 {
            session.enqueue_control(ControlC2S::TriggerSwing).unwrap();
        }
        session.sync_avatars(&mut world).unwrap();
        session.sync_avatars(&mut world).unwrap();
        let mut events = Vec::new();
        server.poll_events(&mut events);
        assert!(matches!(
            events.as_slice(),
            [
                ServerEvent::Connected(_),
                ServerEvent::Control {
                    message: ControlC2S::TriggerSwing,
                    ..
                }
            ]
        ));
        assert_eq!(session.pending_controls.len(), 512);
        assert!(matches!(
            session.pending_controls.back(),
            Some(ControlC2S::SetAppearance(_))
        ));
    }

    /// Rejects overlaps without mutating coverage and bridges out-of-order slices exactly once.
    #[test]
    fn download_merges_disjoint_ranges_and_rejects_overlap() {
        let mut download = Download::builder()
            .hash(PackHash([0; 32]))
            .length(8)
            .bytes(vec![0; 8])
            .build();
        for (start, bytes) in [(5, &b"fg"[..]), (1, b"b"), (7, b"h"), (0, b"a")]
        {
            assert_eq!(download.receive(start, 8, bytes.to_vec()), Ok(false));
        }
        for (start, bytes) in
            [(1, &b"xx"[..]), (4, b"xx"), (5, b"xx"), (0, b"xxxxxxxx")]
        {
            assert_eq!(
                download.receive(start, 8, bytes.to_vec()),
                Err(String::from("overlapping YSM chunks"))
            );
            assert_eq!(download.received, [(0, 2), (5, 8)]);
        }
        assert_eq!(download.receive(2, 8, b"cde".to_vec()), Ok(true));
        assert_eq!(download.received, [(0, 8)]);
        assert_eq!(download.bytes, b"abcdefgh");
    }
}
