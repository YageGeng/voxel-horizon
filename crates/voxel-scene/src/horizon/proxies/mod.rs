//! Resolve proxy coverage before upload. A plane match never changes clip-space depth.
//! Terrain and edited chunks have independent lifetimes, so keep the original source of a
//! clipped batch and restore its faces when a competing batch is hidden or removed.

mod clip;

use super::{
    HorizonMaterial,
    landmarks::{LandmarkPanels, LandmarkSlice},
    mesh::TileShape,
};
use bevy::{
    ecs::{message::MessageCursor, system::SystemParam},
    mesh::{MeshAccessError, VertexAttributeValues},
    platform::collections::{HashMap, HashSet},
    prelude::*,
    shape::{Aabb3d, IntersectsVolume},
};
use clip::{Cut, Panels, Patches, Planes};
use std::{
    borrow::Cow,
    hash::{BuildHasher, Hash, Hasher},
};
use typed_builder::TypedBuilder;
use voxel_world::DistantTile;

/// The fixed vertical offset of a crown in horizon.wesl. Ground alone has a moving skirt.
pub(super) const CROWN_DROP: f32 = 0.68;

/// An asset ID alone cannot distinguish two revisions of an editable source.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct MeshStamp {
    indices: usize,
    digest: u64,
}

impl MeshStamp {
    /// Hash the borrowed buffers directly so even equal-size edits invalidate interpolated data.
    pub(super) fn read(mesh: &Mesh) -> Option<Self> {
        let indices = mesh.try_indices().ok()?;
        if indices.len() < 3 {
            return None;
        }
        let mut hash = bevy::platform::hash::FixedHasher.build_hasher();
        mesh.primitive_topology().hash(&mut hash);
        // The index width and count disambiguate equal byte sequences.
        hash.write(mesh.get_index_buffer_bytes()?);
        for (key, values) in mesh.try_attributes().ok()? {
            key.id.hash(&mut hash);
            key.format.hash(&mut hash);
            values.len().hash(&mut hash);
            hash.write(values.get_bytes());
        }
        Some(Self {
            indices: indices.len(),
            digest: hash.finish(),
        })
    }

    /// Verify a derived draw against its publication stamp before reusing it.
    /// Once Bevy has taken the buffers, asset events invalidate the stamp instead.
    fn matches(self, mesh: Option<&Mesh>) -> bool {
        mesh.is_some_and(|mesh| {
            matches!(
                mesh.try_indices_option(),
                Err(MeshAccessError::ExtractedToRenderWorld)
            ) || Self::read(mesh) == Some(self)
        })
    }
}

/// Retain a resident tile's last GPU copy across a transient hide of its covering draws.
#[derive(TypedBuilder)]
struct Suspended {
    mesh: Handle<Mesh>,
    external: Patches,
    joined: Patches,
    // Only a verified upload can enter the suspended cache.
    stamp: MeshStamp,
}

/// Only an unchanged worker result can replay a tile or use the painted panel index.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceKind {
    Natural,
    Landmark,
    Editable,
}

/// A draw references its original geometry whenever no other batch covers any part of it.
#[derive(TypedBuilder)]
struct Batch {
    source: Handle<Mesh>,
    stamp: MeshStamp,
    kind: SourceKind,
    displayed: AssetId<Mesh>,
    origin: Vec3,
    visible: bool,
    bounds: Aabb3d,
    // Local polygons live as long as the source. Only cross-batch coverage and
    // segmentation can change when neighbors move or visibility toggles.
    local: Patches,
    #[builder(default)]
    displayed_stamp: Option<MeshStamp>,
    #[builder(default)]
    cuts: Vec<Cut>,
    #[builder(default)]
    external: Patches,
    #[builder(default)]
    joined: Patches,
    #[builder(default)]
    suspended: Option<Suspended>,
}

impl Batch {
    /// Query the original triangles, even when the displayed mesh has already lost a region.
    fn collect(
        &self,
        planes: &mut Planes,
        entity: Entity,
        scene: &Sources<'_, '_>,
        region: Aabb3d,
    ) {
        if self.kind == SourceKind::Natural {
            let Some(tile) =
                scene.canopies.get(entity).ok().and_then(|c| c.0.as_ref())
            else {
                return;
            };
            // Once the GPU owns the tile, only the touching crowns need to be reconstructed.
            let shift = Vec3A::from(self.origin);
            let local =
                Aabb3d::from_min_max(region.min - shift, region.max - shift);
            for (first, mesh) in tile.shape.touching(local) {
                planes.add(
                    (entity, first),
                    &mesh,
                    self.origin,
                    region,
                    Panels::All,
                );
            }
        } else if let Some((mesh, panels)) =
            scene.geometry(entity, self.source.id())
        {
            // A detached or edited certificate must never supply indices for a new mesh.
            let selection = panels
                .filter(|panels| panels.stamp == self.stamp)
                .map_or(Panels::All, Panels::Landmark);
            planes.add((entity, 0), mesh, self.origin, region, selection);
        }
    }
}

/// Unclipped tile inputs and local intersections, computed once on the terrain worker.
#[derive(TypedBuilder)]
struct Tile {
    stamp: MeshStamp,
    shape: TileShape,
    bounds: Aabb3d,
    local: Patches,
}

/// Treeless tiles have no proxy coverage and need no retained CPU source.
#[derive(Component, Default)]
pub(super) struct Canopies(Option<Tile>);

impl Canopies {
    /// Compare the tile's static planes once, before transferring its mesh to the renderer.
    pub(super) fn prepare(shape: TileShape, mesh: &Mesh, key: IVec2) -> Self {
        let base = key.as_vec2() * DistantTile::SIZE as f32;
        let origin = Vec3::new(base.x, 0., base.y);
        let Some((bounds, first)) = shape.bounds(origin) else {
            return Self::default();
        };
        let local = Planes::crowns(mesh, origin, first, bounds);
        // An empty replacement is a real edit even when the entity still has Canopies.
        let stamp = MeshStamp::read(mesh).expect("indexed natural source");
        Self(Some(
            Tile::builder()
                .stamp(stamp)
                .shape(shape)
                .bounds(bounds)
                .local(local)
                .build(),
        ))
    }
}

/// Borrow the compact terrain shapes and the provenance of editable slices for one frame.
#[derive(SystemParam, TypedBuilder)]
pub(super) struct Sources<'w, 's> {
    meshes: ResMut<'w, Assets<Mesh>>,
    events: ResMut<'w, Messages<AssetEvent<Mesh>>>,
    cursor: Local<'s, MessageCursor<AssetEvent<Mesh>>>,
    // Only generated, dependency-free copies are announced after the regular asset flush.
    published: Local<'s, HashSet<AssetId<Mesh>>>,
    canopies: Query<'w, 's, &'static Canopies>,
    // In-place edits revoke the painter's guarantee even when the handle stays the same.
    landmarks: Query<'w, 's, &'static mut LandmarkSlice>,
    draws: Query<
        'w,
        's,
        (
            Entity,
            &'static mut Mesh3d,
            &'static Transform,
            &'static Visibility,
        ),
        With<MeshMaterial3d<HorizonMaterial>>,
    >,
}

impl Sources<'_, '_> {
    /// Use a worker snapshot only after Bevy has taken the original landmark buffers.
    /// Empty or replaced CPU meshes always take precedence over the old geometry.
    fn geometry(
        &self,
        entity: Entity,
        id: AssetId<Mesh>,
    ) -> Option<(&Mesh, Option<&LandmarkPanels>)> {
        let asset = self.meshes.get(id)?;
        let panels = self
            .landmarks
            .get(entity)
            .ok()
            .and_then(|slice| slice.panels(id));
        let mesh = match asset.try_indices_option() {
            Err(MeshAccessError::ExtractedToRenderWorld) => {
                panels.and_then(|p| p.retained.as_deref()).unwrap_or(asset)
            },
            _ => asset,
        };
        Some((mesh, panels))
    }

    /// Consume source edits and finish the previous frame's freshly published copies.
    fn edits(
        &mut self,
        batches: &ProxyBatches,
    ) -> (HashSet<AssetId<Mesh>>, HashSet<AssetId<Mesh>>) {
        let mut modified = HashSet::default();
        let mut added = HashSet::default();
        for event in self.cursor.read_mut(&mut self.events) {
            match *event {
                AssetEvent::Modified { id } | AssetEvent::Removed { id } => {
                    modified.insert(id);
                },
                AssetEvent::Added { id } if self.published.remove(&id) => {
                    // Extraction already received this copy. Do not take its GPU data twice.
                    *event = AssetEvent::LoadedWithDependencies { id };
                },
                AssetEvent::Added { id } => {
                    // A new worker mesh has a valid certificate, but a reinserted copy
                    // can no longer be trusted when a hidden neighbor returns.
                    added.insert(id);
                },
                AssetEvent::Unused { .. }
                | AssetEvent::LoadedWithDependencies { .. } => {},
            }
        }
        self.published.clear();
        // A queued edit to one mesh says nothing about untracked writes to another.
        // Test only readable sources. Uploaded terrain and landmarks have no mutable
        // vertex buffers here, so this never hashes their immutable worker snapshots.
        if self.meshes.is_changed() {
            for (&entity, batch) in &batches.0 {
                let id = batch.source.id();
                if !modified.contains(&id)
                    && let Some(mesh) = self.meshes.get(id)
                    && mesh.try_indices_option().is_ok()
                    && self.draws.get(entity).is_ok_and(|(_, draw, ..)| {
                        draw.id() == batch.displayed || draw.id() == id
                    })
                    && MeshStamp::read(mesh) != Some(batch.stamp)
                {
                    modified.insert(id);
                    self.events.write(AssetEvent::Modified { id });
                }
            }
        }
        // A landmark marker may outlive its draw or temporarily accompany another handle.
        if !modified.is_empty() {
            for mut marker in &mut self.landmarks {
                if marker
                    .0
                    .as_ref()
                    .is_some_and(|(id, _)| modified.contains(id))
                {
                    marker.0 = None;
                }
            }
        }
        (modified, added)
    }

    /// Resolve local coverage from the current source without tracking detached uploads.
    fn batch(&self, entity: Entity, source: &Handle<Mesh>) -> Option<Batch> {
        let (_, draw, pose, visibility) = self.draws.get(entity).ok()?;
        let (mesh, panels) = self.geometry(entity, source.id())?;
        let tile = self.canopies.get(entity).ok().and_then(|c| c.0.as_ref());
        // Only a real GPU handoff can substitute the worker's revision. Missing indices
        // and empty triangle lists retire a draw even if its old tile metadata survives.
        let stamp = match mesh.try_indices_option() {
            Err(MeshAccessError::ExtractedToRenderWorld) => tile?.stamp,
            _ => MeshStamp::read(mesh)?,
        };
        let (bounds, local, kind) =
            if let Some(tile) = tile.filter(|tile| tile.stamp == stamp) {
                (tile.bounds, tile.local.clone(), SourceKind::Natural)
            } else if let Some(panels) = panels.filter(|p| p.stamp == stamp) {
                let shift = Vec3A::from(pose.translation);
                let bounds = Aabb3d::from_min_max(
                    panels.bounds.min + shift,
                    panels.bounds.max + shift,
                );
                (bounds, Patches::default(), SourceKind::Landmark)
            } else {
                let VertexAttributeValues::Float32x3(points) =
                    mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()?
                else {
                    return None;
                };
                if points.is_empty() {
                    return None;
                };
                let mut bounds = Aabb3d::from_point_cloud(
                    pose.translation,
                    points.iter().copied().map(Vec3::from_array),
                );
                // An uncertified batch may contain both a wall and a lowered crown.
                bounds.min -= Vec3A::Y * CROWN_DROP;
                let local = Planes::local(mesh, pose.translation, bounds, None);
                (bounds, local, SourceKind::Editable)
            };
        Some(
            Batch::builder()
                .source(source.clone())
                .stamp(stamp)
                .kind(kind)
                .displayed(draw.id())
                .origin(pose.translation)
                .bounds(bounds)
                .local(local)
                .visible(*visibility != Visibility::Hidden)
                .build(),
        )
    }

    /// Restore the source handle when the last mask leaves, without another GPU upload.
    fn publish(&mut self, entity: Entity, batch: &mut Batch) {
        // An intact wall can still need new endpoints along its shared contour.
        let handle = if batch.local.is_empty()
            && batch.external.is_empty()
            && batch.joined.is_empty()
        {
            batch.displayed_stamp = None;
            batch.source.clone()
        } else if let Some(saved) = batch.suspended.take().filter(|old| {
            // Revalidate coverage, split-only neighbors and the derived asset itself.
            old.external == batch.external
                && old.joined == batch.joined
                && old.stamp.matches(self.meshes.get(&old.mesh))
        }) {
            batch.displayed_stamp = Some(saved.stamp);
            saved.mesh
        } else {
            // An absent index buffer is distinct from a render-only tile's extracted data.
            let source = self.geometry(entity, batch.source.id()).and_then(
                |(mesh, _)| match mesh.try_indices_option() {
                    Ok(Some(indices)) if indices.len() >= 3 => {
                        Some(Cow::Borrowed(mesh))
                    },
                    Err(MeshAccessError::ExtractedToRenderWorld)
                        if batch.kind == SourceKind::Natural =>
                    {
                        let tile =
                            self.canopies.get(entity).ok()?.0.as_ref()?;
                        Some(Cow::Owned(tile.shape.restore()))
                    },
                    _ => None,
                },
            );
            match source {
                Some(mesh) => {
                    // Added would normally arrive a frame late because sync follows the
                    // asset flush. Only natural tiles reuse derived uploads. Hashing a
                    // temporary landmark copy would read every vertex a second time.
                    let clipped = batch.clipped(mesh);
                    batch.displayed_stamp = match batch.kind {
                        SourceKind::Natural => MeshStamp::read(&clipped),
                        _ => None,
                    };
                    let handle = self.meshes.add(clipped);
                    let id = handle.id();
                    self.published.insert(id);
                    self.events.write(AssetEvent::Added { id });
                    handle
                },
                None => {
                    batch.displayed_stamp = None;
                    batch.source.clone()
                },
            }
        };
        let (_, mut draw, ..) =
            self.draws.get_mut(entity).expect("current batch");
        batch.displayed = handle.id();
        draw.set_if_neq(Mesh3d(handle));
    }
}

/// Track the independent installation, visibility and removal of tiles and landmark slices.
#[derive(Default)]
pub(super) struct ProxyBatches(HashMap<Entity, Batch>);

impl ProxyBatches {
    /// Intersect distinct visible batches once. Local coverage follows the source lifetime.
    fn install(
        &mut self,
        entity: Entity,
        scene: &Sources<'_, '_>,
        dirty: &mut HashSet<Entity>,
    ) {
        let current = self.0.get(&entity).expect("installing batch");
        let mut changes = Vec::new();
        for (&key, other) in &self.0 {
            if key == entity
                || !other.visible
                || !current.bounds.intersects(&other.bounds)
            {
                continue;
            }
            let region = Aabb3d::from_min_max(
                current.bounds.min.max(other.bounds.min),
                current.bounds.max.min(other.bounds.max),
            );
            let mut planes = Planes::default();
            // Start with the few crowns touching this region, or the smaller editable
            // source, so the large side never materializes its unrelated plane groups.
            let size = |batch: &Batch| {
                (batch.kind != SourceKind::Natural, batch.stamp.indices)
            };
            let ((first, left), (second, right)) =
                if size(current) <= size(other) {
                    ((current, entity), (other, key))
                } else {
                    ((other, key), (current, entity))
                };
            first.collect(&mut planes, left, scene, region);
            if planes.begin_second() {
                second.collect(&mut planes, right, scene, region);
                changes.extend(planes.resolve());
            }
        }
        for (target, cut) in changes {
            self.0
                .get_mut(&target)
                .expect("overlapping batch")
                .cuts
                .push(cut);
            dirty.insert(target);
        }
    }

    /// Retire cuts whose owner has left the visible set, preserving a reversible tile upload.
    fn retire(
        &mut self,
        removed: &HashSet<Entity>,
        scene: &Sources<'_, '_>,
        dirty: &mut HashSet<Entity>,
    ) {
        // Only a pure visibility transition can preserve the prior tile upload.
        // Any retirement or edit releases it, even if its owner was already hidden.
        let hiding = removed.iter().all(|entity| self.0.contains_key(entity));
        for (&entity, batch) in &mut self.0 {
            batch.suspended = None;
            let before = batch.cuts.len();
            batch
                .cuts
                .retain(|cut| batch.visible && !removed.contains(&cut.owner));
            if batch.cuts.len() != before {
                if hiding
                    && batch.visible
                    && batch.kind == SourceKind::Natural
                    && batch.local.is_empty()
                    && batch.cuts.is_empty()
                {
                    let (_, draw, ..) =
                        scene.draws.get(entity).expect("resident tile");
                    // An upload replaced on any prior frame has lost its trusted digest.
                    if let Some(stamp) = batch.displayed_stamp.take()
                        && stamp.matches(scene.meshes.get(draw.id()))
                    {
                        batch.suspended = Some(
                            Suspended::builder()
                                .mesh(draw.0.clone())
                                .external(std::mem::take(&mut batch.external))
                                .joined(std::mem::take(&mut batch.joined))
                                .stamp(stamp)
                                .build(),
                        );
                    }
                }
                dirty.insert(entity);
            }
        }
    }

    /// Handle each mesh revision after the asset flush and before render extraction.
    pub(super) fn sync(
        mut batches: Local<'_, Self>,
        mut scene: Sources<'_, '_>,
    ) {
        let (modified, added_assets) = scene.edits(&batches);
        let mut removed = HashSet::<Entity>::default();
        let mut dirty = HashSet::default();
        let mut added = Vec::new();
        let mut resumed = Vec::new();
        batches.0.retain(|&entity, batch| {
            let Ok((_, draw, pose, visibility)) = scene.draws.get(entity)
            else {
                removed.insert(entity);
                return false;
            };
            // Remember a replacement even if the copy is still visible. Once extracted,
            // the replacement no longer has CPU buffers to compare at hide time.
            if modified.contains(&batch.displayed)
                || added_assets.contains(&batch.displayed)
            {
                batch.displayed_stamp = None;
            }
            // Every instance of a changed source retires before any new pair is installed.
            let edited = draw.id() != batch.displayed
                || batch.origin != pose.translation
                || scene.meshes.get(&batch.source).is_none_or(|mesh| {
                    modified.contains(&batch.source.id())
                        && (batch.kind != SourceKind::Natural
                            || mesh.try_indices_option().is_ok())
                });
            if edited {
                removed.insert(entity);
                let source = if draw.id() == batch.displayed {
                    batch.source.clone()
                } else {
                    draw.0.clone()
                };
                added.push((entity, source));
                return false;
            }
            // Hiding retires only external contacts. Keep the original bounds, local cuts
            // and the displayed handle when no other batch contributed to it.
            if batch.visible && *visibility == Visibility::Hidden {
                batch.visible = false;
                removed.insert(entity);
            } else if !batch.visible && *visibility != Visibility::Hidden {
                resumed.push(entity);
            }
            true
        });
        if !removed.is_empty() {
            batches.retire(&removed, &scene, &mut dirty);
        }
        if !modified.is_empty()
            || !added_assets.is_empty()
            || scene.meshes.is_changed()
        {
            for batch in batches.0.values_mut() {
                if batch.suspended.as_ref().is_some_and(|saved| {
                    let id = saved.mesh.id();
                    modified.contains(&id)
                        || added_assets.contains(&id)
                        || !saved.stamp.matches(scene.meshes.get(id))
                }) {
                    batch.suspended = None;
                }
            }
        }
        for (entity, draw, ..) in &scene.draws {
            if !batches.0.contains_key(&entity)
                && !removed.contains(&entity)
                && !scene.canopies.get(entity).is_ok_and(|c| c.0.is_none())
            {
                added.push((entity, draw.0.clone()));
            }
        }
        for (entity, source) in added {
            let Some(batch) = scene.batch(entity, &source) else {
                // An in-place edit can empty the original while the draw still points
                // at a clipped copy. Retire that copy even without new proxy bounds.
                let (_, mut draw, ..) =
                    scene.draws.get_mut(entity).expect("current draw");
                draw.set_if_neq(Mesh3d(source));
                continue;
            };
            // A reattached handle may have been cleared or reinserted while detached.
            // Refresh readable geometry at installation if extraction has no event for
            // this ID, even when an edit arrived after the regular asset flush.
            let id = source.id();
            if !modified.contains(&id)
                && !added_assets.contains(&id)
                && scene
                    .meshes
                    .get(id)
                    .is_some_and(|m| m.try_indices_option().is_ok())
            {
                scene.events.write(AssetEvent::Modified { id });
            }
            let visible = batch.visible;
            batches.0.insert(entity, batch);
            dirty.insert(entity);
            if visible {
                batches.install(entity, &scene, &mut dirty);
            }
        }
        // Activate one at a time so two simultaneous reveals cannot install the same pair twice.
        let visibility_changed = !removed.is_empty() || !resumed.is_empty();
        for entity in resumed {
            batches.0.get_mut(&entity).expect("retained batch").visible = true;
            batches.install(entity, &scene, &mut dirty);
        }
        // Share plane-edge breakpoints before publishing either side of a new seam.
        if visibility_changed || !dirty.is_empty() {
            batches.stitch(&scene, &mut dirty);
        }
        for entity in dirty {
            scene.publish(
                entity,
                batches.0.get_mut(&entity).expect("dirty batch"),
            );
        }
        // Advance only this system's cursor past its own immediate notifications.
        scene.cursor.clear(&scene.events);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{HorizonMaterial, HorizonMaterials, mesh};
    use bevy::{asset::RenderAssetUsages, prelude::*};
    use voxel_world::{DistantResolution, Generator};

    /// Exercise the production batch system without a window or render device.
    fn batch_scene() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .add_plugins(HorizonMaterials);
        app
    }

    /// Install a mixed source whose off-center overlap splits both the wall and its diagonal.
    fn mixed_source() -> (App, Entity, Handle<Mesh>, Mesh) {
        let mut app = batch_scene();
        let panel = |size, layer| {
            Mesh::from(Rectangle::new(size, size)).with_inserted_attribute(
                Mesh::ATTRIBUTE_COLOR,
                vec![
                    Vec3::ONE.extend(mesh::TEXTURED_WALL + layer).to_array();
                    4
                ],
            )
        };
        let base = panel(4., 234.);
        let mut mixed = base.clone();
        mixed
            .merge(&panel(2., 105.).translated_by(Vec3::X * 0.5))
            .unwrap();
        let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mixed);
        let entity = app
            .world_mut()
            .spawn((
                Mesh3d(handle.clone()),
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
            ))
            .id();
        app.update();
        assert_ne!(
            app.world().get::<Mesh3d>(entity).unwrap().id(),
            handle.id()
        );
        (app, entity, handle, base)
    }

    /// No local polygon may survive an edit made on the very update that reveals the mesh.
    #[test]
    fn first_reveal_uses_the_edited_quad() {
        let (mut app, entity, handle, base) = mixed_source();
        app.world_mut()
            .entity_mut(entity)
            .insert(Visibility::Hidden);
        app.update();
        *app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&handle)
            .unwrap() = base;
        app.world_mut()
            .entity_mut(entity)
            .insert(Visibility::Inherited);
        app.update();
        let world = app.world();
        let draw = world.get::<Mesh3d>(entity).unwrap();
        let mesh = world.resource::<Assets<Mesh>>().get(draw.id()).unwrap();
        let area = mesh.triangles().unwrap().map(|t| t.area()).sum::<f32>();
        assert!((area - 16.).abs() < 1e-5, "first frame area {area}");
        assert_eq!(draw.id(), handle.id());
    }

    /// A position edit must invalidate an installed mask even without a queued message.
    #[test]
    fn same_size_mask_edit_and_removal_restore_the_source_immediately() {
        let mut app = batch_scene();
        let panel = |size, layer| {
            Mesh::from(Rectangle::new(size, size)).with_inserted_attribute(
                Mesh::ATTRIBUTE_COLOR,
                vec![
                    Vec3::ONE.extend(mesh::TEXTURED_WALL + layer).to_array();
                    4
                ],
            )
        };
        let mut assets = app.world_mut().resource_mut::<Assets<Mesh>>();
        let base = assets.add(panel(4., 234.));
        let mask = assets.add(panel(2., 105.));
        let spare = assets.add(panel(1., 105.));
        let [entity, _] = [base.clone(), mask.clone()].map(|handle| {
            app.world_mut()
                .spawn((
                    Mesh3d(handle),
                    MeshMaterial3d::<HorizonMaterial>::default(),
                    Visibility::Inherited,
                ))
                .id()
        });
        let displayed =
            |app: &App| app.world().get::<Mesh3d>(entity).unwrap().id();
        app.update();
        assert_ne!(displayed(&app), base.id());
        for (delta, mixed) in
            [(8., false), (-8., false), (8., true), (-8., true)]
        {
            // Another asset's notification must not hide the untracked edit of the mask.
            let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
            meshes
                .get_mut_untracked(&mask)
                .unwrap()
                .translate_by(Vec3::X * delta);
            if mixed {
                meshes.get_mut(&spare).unwrap().translate_by(Vec3::X);
            }
            app.update();
            assert_eq!(displayed(&app) == base.id(), delta > 0.);
        }
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .remove(mask.id());
        app.update();
        assert_eq!(displayed(&app), base.id());
    }

    /// Revealing a neighbor must retire a cleared certificate even during unrelated edits.
    #[test]
    fn mixed_edits_retire_empty_landmark_before_reveal() {
        let mut app = batch_scene();
        let mut block = mesh::Geometry::default();
        for side in voxel_block::Face::ALL {
            block.landmark_face(
                IVec3::ZERO,
                side,
                Vec3::ONE.extend(mesh::TEXTURED_WALL + 105.),
            );
        }
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let cube = Mesh::from(block);
        let (tag, draw) =
            super::LandmarkSlice::store(cube.clone(), &mut meshes);
        let source = draw.id();
        let other = meshes.add(cube);
        let spare = meshes.add(Mesh::from(Rectangle::default()));
        let material = MeshMaterial3d::<HorizonMaterial>::default();
        // MinimalPlugins does not install the renderer's required visibility component.
        let wall = app
            .world_mut()
            .spawn((tag, draw, material.clone(), Visibility::Inherited))
            .id();
        let neighbor = app
            .world_mut()
            .spawn((Mesh3d(other.clone()), material, Visibility::Hidden))
            .id();
        app.update();
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        *meshes.get_mut_untracked(source).unwrap() =
            Mesh::from(mesh::Geometry::default());
        meshes.get_mut(&spare).unwrap().translate_by(Vec3::X);
        app.world_mut()
            .entity_mut(neighbor)
            .insert(Visibility::Inherited);
        app.update();
        assert!(
            app.world()
                .get::<super::LandmarkSlice>(wall)
                .unwrap()
                .0
                .is_none()
        );
        assert_eq!(
            app.world().get::<Mesh3d>(neighbor).unwrap().id(),
            other.id()
        );
    }

    /// Clear an indexed source without leaving a GPU-only tile or a stale clipped draw.
    fn clear_source(app: &mut App, entity: Entity, handle: &Handle<Mesh>) {
        *app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(handle)
            .unwrap() = Mesh::new(
            bevy::mesh::PrimitiveTopology::TriangleList,
            RenderAssetUsages::all(),
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            Vec::<[f32; 3]>::new(),
        );
        app.update();
        let world = app.world();
        let draw = world.get::<Mesh3d>(entity).unwrap();
        assert_eq!(draw.id(), handle.id());
        let mesh = world.resource::<Assets<Mesh>>().get(draw.id()).unwrap();
        assert_eq!(mesh.count_vertices(), 0);
        assert!(mesh.indices().is_none());
    }

    /// A revealed empty source must immediately retire its cached shared edge vertices.
    #[test]
    fn first_reveal_of_cleared_mesh_has_no_triangles() {
        let (mut app, entity, handle, _) = mixed_source();
        app.world_mut()
            .entity_mut(entity)
            .insert(Visibility::Hidden);
        app.update();
        app.world_mut()
            .entity_mut(entity)
            .insert(Visibility::Inherited);
        clear_source(&mut app, entity, &handle);
    }

    /// Removing an external mask must not republish local cuts against an empty mesh.
    #[test]
    fn first_frame_after_clearing_and_retiring_a_mask_has_no_triangles() {
        let (mut app, entity, handle, base) = mixed_source();
        let cover = base.scaled_by(Vec3::splat(0.75)).with_inserted_attribute(
            Mesh::ATTRIBUTE_COLOR,
            vec![Vec3::ONE.extend(mesh::TEXTURED_WALL + 55.).to_array(); 4],
        );
        let overlay = app.world_mut().resource_mut::<Assets<Mesh>>().add(cover);
        let other = app
            .world_mut()
            .spawn((
                Mesh3d(overlay),
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
            ))
            .id();
        app.update();
        app.world_mut().despawn(other);
        clear_source(&mut app, entity, &handle);
    }

    /// Hiding a mixed mesh must preserve its local winner until the source actually changes.
    #[test]
    fn visibility_reuses_local_clipping_and_replacement_invalidates_it() {
        let mut app = batch_scene();
        let face = |layer| {
            Mesh::from(Rectangle::new(2., 2.)).with_inserted_attribute(
                Mesh::ATTRIBUTE_COLOR,
                vec![
                    Vec3::ONE.extend(mesh::TEXTURED_WALL + layer).to_array();
                    4
                ],
            )
        };
        let mut mixed = face(234.);
        mixed.merge(&face(105.)).unwrap();
        let mut assets = app.world_mut().resource_mut::<Assets<Mesh>>();
        let original = assets.add(mixed);
        let replacement = assets.add(face(255.));
        let entity = app
            .world_mut()
            .spawn((
                Mesh3d(original.clone()),
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
            ))
            .id();
        app.update();
        let draw = |app: &App| app.world().get::<Mesh3d>(entity).unwrap().id();
        let resolved = draw(&app);
        assert_ne!(resolved, original.id());
        let mesh = app
            .world()
            .resource::<Assets<Mesh>>()
            .get(resolved)
            .unwrap();
        assert_eq!(mesh.indices().unwrap().len(), 6);
        let Some(bevy::mesh::VertexAttributeValues::Float32x4(colors)) =
            mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            unreachable!()
        };
        assert!(
            mesh.indices()
                .unwrap()
                .iter()
                .all(|i| colors[i][3].to_bits()
                    == (mesh::TEXTURED_WALL + 105.).to_bits())
        );
        for visibility in [Visibility::Hidden, Visibility::Inherited] {
            app.world_mut().entity_mut(entity).insert(visibility);
            app.update();
            assert_eq!(
                draw(&app),
                resolved,
                "local mesh rebuilt on {visibility:?}"
            );
        }
        // A new source can arrive while the old slice is outside the view.
        app.world_mut()
            .entity_mut(entity)
            .insert((Visibility::Hidden, Mesh3d(replacement.clone())));
        app.update();
        app.world_mut()
            .entity_mut(entity)
            .insert(Visibility::Visible);
        app.update();
        assert_eq!(draw(&app), replacement.id());
        // Edit only after hiding so there is no spare update to invalidate cached cuts.
        app.world_mut()
            .entity_mut(entity)
            .insert(Visibility::Hidden);
        app.update();
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&replacement)
            .unwrap()
            .merge(&face(105.))
            .unwrap();
        app.world_mut()
            .entity_mut(entity)
            .insert(Visibility::Inherited);
        app.update();
        let edited = draw(&app);
        assert_ne!(
            edited,
            replacement.id(),
            "the old local coverage was reused after an edit"
        );
        assert_eq!(
            app.world()
                .resource::<Assets<Mesh>>()
                .get(edited)
                .unwrap()
                .indices()
                .unwrap()
                .len(),
            6
        );
        // Clearing an edited source must not leave its last clipped copy on screen.
        *app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&replacement)
            .unwrap() = Mesh::new(
            bevy::mesh::PrimitiveTopology::TriangleList,
            RenderAssetUsages::all(),
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            Vec::<[f32; 3]>::new(),
        );
        // A single update must restore the empty source handle before extraction.
        app.update();
        assert_eq!(draw(&app), replacement.id());
    }

    /// The unique-cell shortcut must still compare two landmarks and a locally clipped crown.
    #[test]
    fn marked_slices_resolve_cross_batch_ownership_on_simultaneous_reveal() {
        let mut app = batch_scene();
        let wall = |cells: std::ops::Range<i32>, layer| {
            let mut face = mesh::Geometry::default();
            for x in cells {
                face.landmark_face(
                    IVec3::X * x,
                    voxel_block::Face::South,
                    Vec3::ONE.extend(layer),
                );
            }
            Mesh::from(face)
        };
        // The mixed batch owns the middle cell over its own canopy. A second landmark
        // wins the right cell, and the lowest layer wins the middle over both others.
        let mut mixed = wall(0..1, mesh::CANOPY)
            .scaled_by(Vec3::new(3., 1., 1.))
            .translated_by(Vec3::Y * super::CROWN_DROP);
        mixed
            .merge(&wall(1..2, mesh::TEXTURED_WALL + 234.))
            .unwrap();
        let mut assets = app.world_mut().resource_mut::<Assets<Mesh>>();
        let source = assets.add(mixed);
        let others = [
            wall(1..3, mesh::TEXTURED_WALL + 255.),
            wall(1..2, mesh::TEXTURED_WALL + 105.),
        ]
        // Use the real certification path so the stamp and handle always match.
        .map(|m| super::LandmarkSlice::store(m, &mut assets));
        let tree = app
            .world_mut()
            .spawn((
                Mesh3d(source),
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
            ))
            .id();
        let [a, b] = others.map(|slice| {
            app.world_mut()
                .spawn((
                    slice,
                    MeshMaterial3d::<HorizonMaterial>::default(),
                    Visibility::Inherited,
                ))
                .id()
        });
        for expected in [
            [1, 1, 1],
            [2, 1, 0],
            [3, 0, 0],
            [0, 0, 0],
            [1, 1, 1],
            [3, 0, 0],
        ] {
            for (id, n) in [tree, a, b].into_iter().zip(expected) {
                app.world_mut().entity_mut(id).insert(if n == 0 {
                    Visibility::Hidden
                } else {
                    Visibility::Inherited
                });
            }
            app.update();
            let world = app.world();
            for (id, n) in [tree, a, b]
                .into_iter()
                .zip(expected)
                .filter(|(_, n)| *n > 0)
            {
                let draw = world.get::<Mesh3d>(id).unwrap();
                let area: f32 = world
                    .resource::<Assets<Mesh>>()
                    .get(draw.id())
                    .unwrap()
                    .triangles()
                    .unwrap()
                    .map(|t| t.area())
                    .sum();
                assert!(
                    (area - n as f32).abs() < 1e-5,
                    "{id} has area {area} for {expected:?}"
                );
            }
        }
    }

    /// Measure watertightness after the same f32 translation as the vertex shader.
    #[test]
    fn cross_origin_splits_pair_every_interior_edge() {
        use super::super::tests::{CONTACTS, Contact};
        use std::collections::{BTreeMap, BTreeSet};
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let mut defects = Vec::new();
        for (seed, cell, aim) in CONTACTS {
            let mut app = batch_scene();
            let Contact {
                meshes,
                origins,
                bounds,
            } = Contact::new(seed, cell, &rules.worldgen, &rules.blocks);
            let [min, max] = bounds.map(|p| (p + origins[0]).xz());
            let pair = meshes
                .into_iter()
                .zip(origins)
                .map(|(mesh, origin)| {
                    let handle = app
                        .world_mut()
                        .resource_mut::<Assets<Mesh>>()
                        .add(mesh);
                    app.world_mut()
                        .spawn((
                            Mesh3d(handle),
                            MeshMaterial3d::<HorizonMaterial>::default(),
                            Visibility::Inherited,
                            Transform::from_translation(origin),
                        ))
                        .id()
                })
                .collect::<Vec<_>>();
            app.update();
            let world = app.world();
            let mut edges = BTreeMap::new();
            let mut points = BTreeSet::new();
            for (i, (entity, origin)) in
                pair.into_iter().zip(origins).enumerate()
            {
                let draw = world.get::<Mesh3d>(entity).unwrap();
                let mesh =
                    world.resource::<Assets<Mesh>>().get(draw.id()).unwrap();
                for t in mesh.triangles().unwrap() {
                    let [a, b, c] = t.vertices.map(|p| p + origin);
                    // The six-sided block has only its roof on the plane being checked.
                    if i == 1
                        && [a, b, c]
                            .iter()
                            .any(|p| p.y.to_bits() != aim.y.to_bits())
                    {
                        continue;
                    }
                    assert!((b - a).cross(c - a).y > 0.);
                    for (u, v) in [(a, b), (b, c), (c, a)] {
                        let [p, q] = [u, v].map(|p| {
                            p.xz().to_array().map(|v| (v + 0.).to_bits())
                        });
                        points.insert(p);
                        if (0..2).any(|axis| {
                            p[axis] == q[axis]
                                && [min[axis].to_bits(), max[axis].to_bits()]
                                    .contains(&p[axis])
                        }) {
                            continue;
                        }
                        *edges.entry((p, q)).or_insert(0) += 1;
                    }
                }
            }
            let decode = |k: [u32; 2]| {
                Vec2::from_array(k.map(f32::from_bits)).as_dvec2()
            };
            let mut open = 0;
            let mut junctions = BTreeSet::new();
            for (&(p, q), &n) in &edges {
                open += usize::from(n != 1 || edges.get(&(q, p)) != Some(&1));
                let (a, b) = (decode(p), decode(q));
                for &v in &points {
                    let c = decode(v);
                    if (b - a).perp_dot(c - a) == 0. && (c - a).dot(c - b) < 0.
                    {
                        junctions.insert(v);
                    }
                }
            }
            assert!(!edges.is_empty());
            eprintln!(
                "seed={seed} edges={} open={open} junctions={}",
                edges.len(),
                junctions.len()
            );
            if open != 0 || !junctions.is_empty() {
                defects.push((seed, open, junctions.len()));
            }
        }
        assert!(
            defects.is_empty(),
            "unpaired edges and T-junctions: {defects:?}"
        );
    }

    /// On a vertical contact the crown drop is applied after the f32 world translation.
    #[test]
    fn vertical_split_uses_the_rendered_crown_height() {
        use std::collections::BTreeSet;
        let mut app = batch_scene();
        let panel = |cell, layer| {
            let mut geometry = mesh::Geometry::default();
            geometry.landmark_face(
                cell,
                voxel_block::Face::South,
                Vec3::ONE.extend(layer),
            );
            Mesh::from(geometry)
        };
        let origin = Vec3::new(-256., 0., -256.);
        let center =
            Vec3::new(-59., 167., -59.) + Vec3::new(0.08572445, 0.18959045, 0.);
        let crown = panel(IVec3::ZERO, mesh::CANOPY)
            .translated_by(Vec3::new(-0.5, -0.5, -1.))
            .scaled_by(Vec3::new(13.75, 11.25, 1.))
            .translated_by(center - origin + Vec3::Y * super::CROWN_DROP);
        let wall = panel(IVec3::new(5, 7, 4), mesh::TEXTURED_WALL + 127.);
        let draws = [
            (crown, origin, super::CROWN_DROP),
            (wall, Vec3::new(-64., 160., -64.), 0.),
        ]
        .map(|(mesh, shift, drop)| {
            let handle =
                app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
            let entity = app
                .world_mut()
                .spawn((
                    Mesh3d(handle),
                    MeshMaterial3d::<HorizonMaterial>::default(),
                    Visibility::Inherited,
                    Transform::from_translation(shift),
                ))
                .id();
            (entity, shift, drop)
        });
        app.update();
        let world = app.world();
        // Compare the internal diagonal break on the left edge of the one-cell wall.
        let [crown, wall] = draws.map(|(entity, shift, drop)| {
            let draw = world.get::<Mesh3d>(entity).unwrap();
            world
                .resource::<Assets<Mesh>>()
                .get(draw.id())
                .unwrap()
                .triangles()
                .unwrap()
                .flat_map(|t| t.vertices)
                .map(|p| p + shift - Vec3::Y * drop)
                .filter(|p| {
                    p.x.to_bits() == (-59_f32).to_bits()
                        && p.y > 167.
                        && p.y < 168.
                })
                .map(|p| p.y.to_bits())
                .collect::<BTreeSet<_>>()
        });
        assert!(!crown.is_empty());
        assert_eq!(crown, wall);
    }

    /// All internal edges, including the wall boundary, must have an exact reversed partner.
    #[test]
    fn clipped_crown_and_tiled_wall_form_a_conforming_surface() {
        use super::super::tests::cap_and_wall;
        use std::collections::BTreeMap;

        let mut app = batch_scene();
        // Exercise both a diagonal crossing and a cut wholly inside one source triangle.
        for (offset, x, z, side) in [
            (0., -1, -1, 3),
            (262144., -1, -1, 3),
            (0., -4, -4, 1),
            (262144., -4, -4, 1),
        ] {
            let ids = cap_and_wall(IVec2::new(x, z), side).map(|mesh| {
                let handle =
                    app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
                app.world_mut()
                    .spawn((
                        Mesh3d(handle),
                        MeshMaterial3d::<HorizonMaterial>::default(),
                        Visibility::Inherited,
                        Transform::from_xyz(offset, 0., -200.),
                    ))
                    .id()
            });
            app.update();
            let world = app.world();
            let mut edges = BTreeMap::new();
            let mut areas = [0.; 2];
            let mut invalid = 0;
            for (entity, total) in ids.into_iter().zip(&mut areas) {
                let mesh = world
                    .resource::<Assets<Mesh>>()
                    .get(world.get::<Mesh3d>(entity).unwrap().id())
                    .unwrap();
                for t in mesh.triangles().unwrap() {
                    let [a, b, c] = t.vertices.map(|p| p.zx().as_dvec2());
                    let area = (b - a).perp_dot(c - a) * 0.5;
                    invalid += usize::from(area <= 0.);
                    *total += area;
                    for (p, q) in [(a, b), (b, c), (c, a)] {
                        // Only the perimeter of the original cap has a single incident face.
                        let border = |a: f64, b: f64, low: f64| {
                            a.to_bits() == b.to_bits()
                                && [low, low + 13.75].contains(&a)
                        };
                        if border(p.x, q.x, -6.3125) || border(p.y, q.y, -6.625)
                        {
                            continue;
                        }
                        let [u, v] = [p, q].map(|p| {
                            p.as_vec2().to_array().map(|x| (x + 0.).to_bits())
                        });
                        *edges.entry((u, v)).or_insert(0) += 1;
                    }
                }
            }
            let unmatched = edges
                .iter()
                .filter(|&(&(p, q), &n)| {
                    n != 1 || edges.get(&(q, p)) != Some(&1)
                })
                .count();
            let covered = f64::from(side * side);
            assert!(
                (areas[0] - (13.75 * 13.75 - covered)).abs() < 1e-5
                    && (areas[1] - covered).abs() < 1e-5,
                "{areas:?}"
            );
            assert_eq!(
                (unmatched, invalid),
                (0, 0),
                "side={side}, unmatched edges and nonpositive triangles"
            );
            for id in ids {
                app.world_mut().despawn(id);
            }
        }
    }

    /// Narrow visible strips must survive quantization without emitting zero or reversed faces.
    #[test]
    fn clipped_slivers_preserve_signed_area_on_all_axes() {
        use voxel_block::Face;
        let mut app = batch_scene();
        for face in Face::ALL {
            let (u, v) = face.basis();
            let n = face.normal().as_vec3();
            let panel = |size: Vec2, layer| {
                let mut g = mesh::Geometry::default();
                g.landmark_face(
                    IVec3::ZERO,
                    face,
                    Vec3::ONE.extend(mesh::TEXTURED_WALL + layer),
                );
                Mesh::from(g)
                    .translated_by(-0.5 * (Vec3::ONE + n))
                    .scaled_by(u.abs() * size.x + v.abs() * size.y + n.abs())
            };
            let extent = Vec2::new(3.75, 3.25);
            let inset = Vec2::new(extent.x.next_down(), extent.y);
            // An off-center cut also splits the original diagonal into nearly collinear
            // points whose signed area can cancel when the determinant uses only f32.
            for (size, center, tolerance) in [
                (inset, Vec2::ZERO, 1e-9),
                (
                    Vec2::new(9. / 44. + 0.075, 6. / 29. + 0.125),
                    Vec2::new(2. - 2.1, 35. / 21. - 2.25),
                    1e-6,
                ),
            ] {
                let mut source = panel(extent, 234.);
                let cover = panel(size, 105.)
                    .translated_by(u * center.x + v * center.y);
                source.merge(&cover).unwrap();
                let handle =
                    app.world_mut().resource_mut::<Assets<Mesh>>().add(source);
                let entity = app
                    .world_mut()
                    .spawn((
                        Mesh3d(handle),
                        MeshMaterial3d::<HorizonMaterial>::default(),
                        Visibility::Inherited,
                    ))
                    .id();
                app.update();
                let world = app.world();
                let mesh = world
                    .resource::<Assets<Mesh>>()
                    .get(world.get::<Mesh3d>(entity).unwrap().id())
                    .unwrap();
                let mut area = 0.;
                for t in mesh.triangles().unwrap() {
                    let [x, y, z] = t.vertices;
                    assert!(
                        (y - x).cross(z - x).dot(n) > 0.,
                        "nonpositive f32 area on {face:?}: {t:?}"
                    );
                    let [a, b, c] = t.vertices.map(|p| p.as_dvec3());
                    let signed = (b - a).cross(c - a).dot(n.as_dvec3()) * 0.5;
                    assert!(signed > 0., "{face:?}: {signed} from {t:?}");
                    area += signed;
                }
                // Removing the one-ulp slivers would lose about 7.7e-7 square blocks.
                assert!(
                    (area - 3.75 * 3.25).abs() < tolerance,
                    "{face:?}: {area}"
                );
                app.world_mut().despawn(entity);
            }
        }
    }

    /// Two paths to the same diagonal intersection used to round to adjacent f32 values.
    #[test]
    fn a_rounded_diagonal_preserves_the_surface_and_its_uvs() {
        use bevy::mesh::VertexAttributeValues::{Float32x2, Float32x3};
        let mut app = batch_scene();
        let panels = [
            (Rectangle::new(13.75, 11.25), Vec2::new(0.125, 0.25), 234.),
            (
                Rectangle::new(2.25, 2.75),
                Vec2::new(-1.1434782, 0.7023809),
                105.,
            ),
        ];
        let ids = panels.map(|(shape, center, layer)| {
            let panel = Mesh::from(shape)
                .translated_by(center.extend(0.))
                .with_inserted_attribute(
                    Mesh::ATTRIBUTE_COLOR,
                    vec![
                        Vec3::ONE
                            .extend(mesh::TEXTURED_WALL + layer)
                            .to_array();
                        4
                    ],
                );
            let handle =
                app.world_mut().resource_mut::<Assets<Mesh>>().add(panel);
            app.world_mut()
                .spawn((
                    Mesh3d(handle),
                    MeshMaterial3d::<HorizonMaterial>::default(),
                    Visibility::Inherited,
                    Transform::from_xyz(262144., 0., -200.),
                ))
                .id()
        });
        app.update();
        let world = app.world();
        for (id, expected) in ids
            .into_iter()
            .zip([13.75 * 11.25 - 2.25 * 2.75, 2.25 * 2.75])
        {
            let mesh = world
                .resource::<Assets<Mesh>>()
                .get(world.get::<Mesh3d>(id).unwrap().id())
                .unwrap();
            let area: f64 = mesh
                .triangles()
                .unwrap()
                .map(|t| {
                    let [a, b, c] = t.vertices.map(|v| v.xy().as_dvec2());
                    (b - a).perp_dot(c - a) * 0.5
                })
                .sum();
            assert!(
                (area - expected).abs() < 1e-5,
                "lost polygon at a rounding boundary: {area}"
            );
            let Some(Float32x3(positions)) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                unreachable!()
            };
            let Some(Float32x2(uvs)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0)
            else {
                unreachable!()
            };
            let mut samples = std::collections::BTreeMap::new();
            for i in mesh.indices().unwrap().iter() {
                let key = positions[i].map(f32::to_bits);
                let uv = uvs[i].map(f32::to_bits);
                assert_eq!(*samples.entry(key).or_insert(uv), uv);
            }
        }
    }

    /// The two halves of a sloped ring band have different base widths but the same plane.
    #[test]
    fn translated_crown_bands_lose_exactly_their_shared_area() {
        let mut app = batch_scene();
        // A real bough in tile (-4, 1) and a copy one block farther along its horizontal edge.
        let positions = [
            [15.373961, 340.53848, 2.060861],
            [11.531634, 340.53848, 2.060861],
            [13.484563, 346.1059, 3.2363536],
            [14.964562, 346.1059, 3.2363536],
        ]
        .map(|[x, y, z]| [x, y + 0.68, z]);
        let mut band = Mesh::from(Rectangle::new(1., 1.))
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_POSITION,
                Vec::from(positions),
            )
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_COLOR,
                vec![Vec3::X.extend(mesh::CANOPY).to_array(); 4],
            )
            .with_inserted_indices(bevy::mesh::Indices::U16(vec![
                0, 1, 3, 1, 2, 3,
            ]));
        let area = |mesh: &Mesh| {
            mesh.triangles().unwrap().map(|t| t.area()).sum::<f32>()
        };
        // Both bases are wider than the shift. The union adds a strip one block wide.
        let span = Vec3::from(positions[2]) - Vec3::from(positions[0]);
        let expected = area(&band) + span.yz().length();
        band.merge(&band.clone().translated_by(Vec3::X)).unwrap();
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(band);
        let entity = app
            .world_mut()
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
                Transform::from_xyz(-1024., 0., 256.),
            ))
            .id();
        app.update();
        let world = app.world();
        let draw = world.get::<Mesh3d>(entity).unwrap();
        let actual =
            area(world.resource::<Assets<Mesh>>().get(draw.id()).unwrap());
        assert!(
            (actual - expected).abs() < 1e-4,
            "sloped band area {actual}, expected {expected}"
        );
    }

    /// Matching first vertices must not make the rest of a crown's color gradient order-dependent.
    #[test]
    fn coincident_crown_gradients_have_one_static_owner() {
        let mut app = batch_scene();
        let owners = [[Vec3::X, Vec3::Y], [Vec3::Y, Vec3::X]].map(|order| {
            let [mut first, second] = order.map(|tint| {
                let colors = [Vec3::Z, tint, tint, Vec3::Z]
                    .map(|rgb| rgb.extend(mesh::CANOPY).to_array());
                Mesh::from(Rectangle::new(1., 1.)).with_inserted_attribute(
                    Mesh::ATTRIBUTE_COLOR,
                    Vec::from(colors),
                )
            });
            first.merge(&second).unwrap();
            let mesh =
                app.world_mut().resource_mut::<Assets<Mesh>>().add(first);
            let entity = app
                .world_mut()
                .spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d::<HorizonMaterial>::default(),
                    Visibility::Inherited,
                    Transform::IDENTITY,
                ))
                .id();
            app.update();
            let world = app.world();
            let handle = world.get::<Mesh3d>(entity).unwrap();
            let result =
                world.resource::<Assets<Mesh>>().get(handle.id()).unwrap();
            let Some(bevy::mesh::VertexAttributeValues::Float32x4(colors)) =
                result.attribute(Mesh::ATTRIBUTE_COLOR)
            else {
                unreachable!()
            };
            let colors = result
                .indices()
                .unwrap()
                .iter()
                .map(|i| colors[i].map(f32::to_bits))
                .collect::<Vec<_>>();
            app.world_mut().despawn(entity);
            colors
        });
        assert_eq!(owners[0].len(), 6, "one rectangle should survive");
        assert_eq!(owners[0], owners[1]);
    }

    /// Only the duplicate panel should disappear. A shared diagonal has no covered area.
    #[test]
    fn coincident_panels_do_not_split_adjacent_crown_triangles() {
        let mut app = batch_scene();
        let mut mesh = Mesh::from(Rectangle::new(1., 1.))
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_COLOR,
                vec![Vec3::X.extend(mesh::CANOPY).to_array(); 4],
            );
        let duplicate = mesh.clone().with_inserted_attribute(
            Mesh::ATTRIBUTE_COLOR,
            vec![Vec3::Y.extend(mesh::CANOPY).to_array(); 4],
        );
        mesh.merge(&duplicate).unwrap();
        // An actual sloped bough band in tile (-1, 0). Normalizing its edge coordinates
        // before checking overlap rounds both endpoints of the diagonal just inside.
        let positions = [
            [-235.94354, 189.44714, 161.47374],
            [-235.94354, 189.44714, 166.47191],
            [-235.16795, 190.25705, 165.69633],
            [-235.16795, 190.25705, 162.24931],
        ]
        .map(|[x, y, z]| [x, y + 0.68, z]);
        let band = Mesh::from(Rectangle::new(1., 1.))
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_POSITION,
                Vec::from(positions),
            )
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_COLOR,
                vec![Vec3::Y.extend(mesh::CANOPY).to_array(); 4],
            )
            .with_inserted_indices(bevy::mesh::Indices::U16(vec![
                0, 1, 3, 1, 2, 3,
            ]));
        mesh.merge(&band).unwrap();
        let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        let entity = app
            .world_mut()
            .spawn((
                Mesh3d(handle),
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
                Transform::IDENTITY,
            ))
            .id();
        app.update();
        let world = app.world();
        let draw = &world.get::<Mesh3d>(entity).unwrap().0;
        let result = world.resource::<Assets<Mesh>>().get(draw).unwrap();
        assert_eq!(result.indices().unwrap().len(), 2 * 6);
        assert!(
            result.count_vertices() <= 3 * 4,
            "split at a shared edge: {}",
            result.count_vertices()
        );
        assert!(result.triangles().unwrap().all(|t| t.area() > 0.3));
    }

    /// A late overlapping landmark must cut an already extracted natural mesh, then release it.
    #[test]
    fn landmark_edits_restore_an_uploaded_canopy() {
        use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
        let mut app = batch_scene();
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let generator =
            Generator::from_settings(&rules.worldgen, &rules.blocks.0, None)
                .unwrap();
        let tile = mesh::Painter {
            blocks: &rules.blocks.0,
            generator: &generator,
            albedos: &[],
        }
        .build(IVec2::new(-1, 0), DistantResolution::Coarse)
        .unwrap();
        let origin = Transform::from_xyz(-256., 0., 0.);
        let original = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(tile.mesh);
        let landscape = app
            .world_mut()
            .spawn((
                Mesh3d(original.clone()),
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
                origin,
                tile.canopies,
            ))
            .id();
        app.update();
        // Use Bevy's actual extraction boundary, so no vertex buffers remain in the main world.
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let uploaded =
            meshes.get_mut(&original).unwrap().take_gpu_data().unwrap();
        let ground = (DistantResolution::Coarse.side() - 1).pow(2) * 2;
        let cap = uploaded
            .triangles()
            .unwrap()
            .skip(ground)
            .filter(|t| {
                let [a, b, c] = t.vertices;
                (b - a).cross(c - a).normalize_or_zero().y > 0.99999
                    && a.y.to_bits() == b.y.to_bits()
                    && b.y.to_bits() == c.y.to_bits()
            })
            .max_by(|a, b| a.area().total_cmp(&b.area()))
            .unwrap();
        let center = cap.vertices.into_iter().sum::<Vec3>() / 3.;
        // Cover the inner quarter of a real cap in its rendered, lowered plane.
        let points = cap
            .vertices
            .map(|p| (p.midpoint(center) - Vec3::Y * 0.68).to_array());
        let panel = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::all(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, Vec::from(points))
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_COLOR,
            vec![Vec3::ONE.extend(mesh::TEXTURED_WALL + 105.).to_array(); 3],
        )
        .with_inserted_indices(Indices::U16(vec![0, 1, 2]));
        let area = |mesh: &Mesh| {
            mesh.triangles()
                .unwrap()
                .map(|t| f64::from(t.area()))
                .sum::<f64>()
        };
        let expected = area(&uploaded) - area(&panel);
        let wall = meshes.add(panel);
        let landmark = app
            .world_mut()
            .spawn((
                Mesh3d(wall.clone()),
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
                origin,
            ))
            .id();
        app.update();
        let world = app.world();
        let draw = &world.get::<Mesh3d>(landscape).unwrap().0;
        assert_ne!(
            draw, &original,
            "late landmark did not remove the covered crown region"
        );
        let clipped = world.resource::<Assets<Mesh>>().get(draw).unwrap();
        assert!(
            (area(clipped) - expected).abs() < 0.001,
            "unexpected area after reconstruction"
        );
        assert!(matches!(
            clipped.attribute(Mesh::ATTRIBUTE_COLOR),
            Some(VertexAttributeValues::Float16x4(_))
        ));
        // A transient hide must restore the source without losing a reusable GPU upload.
        let displayed = draw.id();
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut_untracked(displayed)
            .unwrap()
            .take_gpu_data()
            .unwrap();
        // A new wall revision with the same footprint must not rebuild or re-upload
        // the entire forest. Only its own material changed.
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let mut repaint = meshes.get(&wall).unwrap().clone();
        repaint.insert_attribute(
            Mesh::ATTRIBUTE_COLOR,
            vec![Vec3::ONE.extend(mesh::TEXTURED_WALL + 106.).to_array(); 3],
        );
        let replacement = meshes.add(repaint);
        app.world_mut()
            .entity_mut(landmark)
            .insert(Mesh3d(replacement));
        app.update();
        assert_eq!(
            app.world().get::<Mesh3d>(landscape).unwrap().id(),
            displayed,
            "unchanged crown coverage discarded its GPU mesh"
        );
        for (visibility, expected) in [
            (Visibility::Hidden, original.id()),
            (Visibility::Inherited, displayed),
            (Visibility::Hidden, original.id()),
        ] {
            app.world_mut().entity_mut(landmark).insert(visibility);
            app.update();
            assert_eq!(
                app.world().get::<Mesh3d>(landscape).unwrap().id(),
                expected
            );
        }
        // Retiring a hidden owner must release its cached contact, too.
        app.world_mut().despawn(landmark);
        app.update();
        assert_eq!(app.world().get::<Mesh3d>(landscape).unwrap().0, original);
        app.update();
        assert!(!app.world().resource::<Assets<Mesh>>().contains(displayed));
        // Replacing an extracted tile with an empty CPU mesh must retire the compact
        // shape as well. Its old crowns must not be reconstructed on a later contact.
        app.world_mut().spawn((
            Mesh3d(wall),
            MeshMaterial3d::<HorizonMaterial>::default(),
            Visibility::Inherited,
            origin,
        ));
        app.update();
        assert_ne!(app.world().get::<Mesh3d>(landscape).unwrap().0, original);
        clear_source(&mut app, landscape, &original);
    }

    /// A translated wall with a different diagonal removes only its footprint from a crown.
    #[test]
    fn proxy_geometry_keeps_uncovered_regions_and_distinct_depths() {
        use bevy::mesh::Indices;
        let mut app = batch_scene();
        // Use different diagonals and translated origins to exercise partial coverage.
        let mut source = mesh::Geometry::default();
        source.landmark_face(
            IVec3::ZERO,
            voxel_block::Face::South,
            Vec3::X.extend(mesh::CANOPY),
        );
        let mut original = Mesh::from(source);
        original.asset_usage = RenderAssetUsages::all();
        let mut wall = original.clone();
        wall.insert_attribute(
            Mesh::ATTRIBUTE_COLOR,
            vec![Vec3::ONE.extend(mesh::TEXTURED_WALL + 127.).to_array(); 4],
        );
        wall.insert_indices(Indices::U16(vec![1, 2, 3, 3, 0, 1]));
        for (origin, gap, covered) in [
            (0., 0., 0.75),
            (0., 0.0011, 1.),
            (262144., 0., 0.75),
            (262144., 0.0011, 1.),
        ] {
            // Preserve sub-block separation in local coordinates even at a large tile origin.
            let mut areas = Vec::new();
            let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
            let crown = meshes.add(original.clone());
            let panel = meshes.add(
                wall.clone()
                    .scaled_by(Vec3::new(0.5, 0.5, 1.))
                    .translated_by(Vec3::NEG_Z * gap),
            );
            let [tree, building] = [
                (crown, Vec3::new(-256., 0., origin)),
                (panel, Vec3::new(-255.75, -0.43, origin)),
            ]
            .map(|(mesh, position)| {
                app.world_mut()
                    .spawn((
                        Mesh3d(mesh),
                        MeshMaterial3d::<HorizonMaterial>::default(),
                        Visibility::Inherited,
                        Transform::from_translation(position),
                    ))
                    .id()
            });
            for visible in [true, false, true] {
                let state = if visible {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                };
                app.world_mut().entity_mut(building).insert(state);
                app.update();
                let world = app.world();
                let handle = &world.get::<Mesh3d>(tree).unwrap().0;
                let geometry =
                    world.resource::<Assets<Mesh>>().get(handle).unwrap();
                areas.push(
                    geometry
                        .triangles()
                        .unwrap()
                        .map(|tri| tri.area())
                        .sum::<f32>(),
                );
            }
            app.world_mut().despawn(building);
            app.world_mut().despawn(tree);
            app.update();
            for (area, expected) in areas.iter().zip([covered, 1., covered]) {
                assert!(
                    (area - expected).abs() < 1e-5,
                    "origin={origin}, gap={gap}, areas={areas:?}"
                );
            }
        }
    }

    /// Tampering with a cached derived tile mesh while its covering landmark is hidden must
    /// discard the cache and rebuild the full clipped geometry upon reveal.
    #[test]
    fn suspended_tile_copy_invalidates_when_tampered() {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let generator = Generator::from_settings(
            &rules.worldgen,
            &rules.blocks.0,
            Some(voxel_core::WorldSeed(20_261_128)),
        )
        .unwrap();
        let painter = mesh::Painter {
            blocks: &rules.blocks.0,
            generator: &generator,
            albedos: &[],
        };
        for operation in [
            "untouched",
            "mutate",
            "remove",
            "reinsert",
            "edit_owner",
            "hide_mutate",
            "hide_untracked",
            "hide_gpu_only",
            "active_gpu_only",
        ] {
            let mut app = batch_scene();
            let built = painter
                .build(IVec2::new(-6, 6), DistantResolution::Fine)
                .unwrap();
            let original = app
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(built.mesh);
            let tree = app
                .world_mut()
                .spawn((
                    Mesh3d(original.clone()),
                    built.canopies,
                    MeshMaterial3d::<HorizonMaterial>::default(),
                    Visibility::Inherited,
                    Transform::from_xyz(-1536., 0., 1536.),
                ))
                .id();
            app.update();
            app.world_mut()
                .resource_mut::<Assets<Mesh>>()
                .get_mut_untracked(&original)
                .unwrap()
                .take_gpu_data()
                .unwrap();
            // TERRAIN_REVISION 14: world cell (-1511, 167, 1782) rests on the flat
            // crown cap whose dropped top lies at y = 168.
            let mut block = mesh::Geometry::default();
            for face in voxel_block::Face::ALL {
                block.landmark_face(
                    IVec3::new(25, 7, 22),
                    face,
                    Vec3::ONE.extend(mesh::TEXTURED_WALL + 105.),
                );
            }
            let (tag, draw) = super::LandmarkSlice::store(
                Mesh::from(block),
                &mut app.world_mut().resource_mut::<Assets<Mesh>>(),
            );
            let owner = draw.id();
            let wall = app
                .world_mut()
                .spawn((
                    tag,
                    draw,
                    MeshMaterial3d::<HorizonMaterial>::default(),
                    Visibility::Inherited,
                    Transform::from_xyz(-1536., 160., 1760.),
                ))
                .id();
            app.update();
            let observer = app.world().get::<Mesh3d>(tree).unwrap().0.clone();
            let cached = observer.id();
            assert_ne!(cached, original.id());
            let before = app
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .get_mut_untracked(cached)
                .unwrap()
                .take_gpu_data()
                .unwrap()
                .indices()
                .unwrap()
                .len()
                / 3;
            if operation == "active_gpu_only" {
                // Let the wrong upload finish while the covering wall is still visible.
                let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
                let mut wrong = meshes
                    .get(owner)
                    .unwrap()
                    .clone()
                    .translated_by(Vec3::X * 2000.);
                wrong.asset_usage = RenderAssetUsages::RENDER_WORLD;
                *meshes.get_mut(cached).unwrap() = wrong;
                app.update();
                app.world_mut()
                    .resource_mut::<Assets<Mesh>>()
                    .get_mut_untracked(cached)
                    .unwrap()
                    .take_gpu_data()
                    .unwrap();
            }
            app.world_mut().entity_mut(wall).insert(Visibility::Hidden);
            if !operation.starts_with("hide_") {
                app.update();
                assert_eq!(
                    app.world().get::<Mesh3d>(tree).unwrap().id(),
                    original.id()
                );
            }
            {
                let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
                match operation {
                    "mutate" => {
                        *meshes.get_mut(cached).unwrap() =
                            Mesh::from(mesh::Geometry::default());
                    },
                    "remove" => {
                        meshes.remove(cached).unwrap();
                    },
                    "reinsert" => {
                        meshes.remove(cached).unwrap();
                        meshes
                            .insert(
                                cached,
                                Mesh::from(mesh::Geometry::default()),
                            )
                            .unwrap();
                    },
                    "edit_owner" => {
                        // Emit a tracked `Modified` notification on the covering landmark
                        // without moving its geometry, exercising owner-driven cache eviction.
                        meshes.get_mut(owner).unwrap().translate_by(Vec3::ZERO);
                    },
                    "hide_mutate" | "hide_untracked" | "hide_gpu_only" => {
                        let mut wrong = meshes
                            .get(owner)
                            .unwrap()
                            .clone()
                            .translated_by(Vec3::X * 2000.);
                        if operation == "hide_gpu_only" {
                            wrong.asset_usage = RenderAssetUsages::RENDER_WORLD;
                        }
                        if operation == "hide_untracked" {
                            *meshes.get_mut_untracked(cached).unwrap() = wrong;
                        } else {
                            *meshes.get_mut(cached).unwrap() = wrong;
                        }
                    },
                    _ => {},
                }
            }
            app.update();
            app.update();
            app.world_mut()
                .entity_mut(wall)
                .insert(Visibility::Inherited);
            app.update();
            let active = app.world().get::<Mesh3d>(tree).unwrap().id();
            let mesh =
                app.world().resource::<Assets<Mesh>>().get(active).unwrap();
            let triangles = mesh.try_indices().ok().map(|v| v.len() / 3);
            if operation == "untouched" {
                assert_eq!(active, cached);
                assert_eq!(triangles, None);
            } else {
                assert_ne!(active, cached, "operation={operation}");
                assert_eq!(triangles, Some(before), "operation={operation}");
            }
            drop(observer);
        }
    }

    /// A vertical dropped crown spanning an f32 ULP boundary (1024) must keep its top edge
    /// bit-exact with its own horizontal cap when an interior landmark face clips it.
    #[test]
    fn vertical_dropped_crown_stays_welded_across_1024_boundary() {
        use voxel_block::Face;
        let mut app = batch_scene();
        let drop = super::CROWN_DROP;
        let natural = Vec3::new(-256., 0., -256.);
        let landmark = Vec3::new(-64., 992., -64.);
        let layer = Vec3::Y.extend(mesh::CANOPY);
        let mut shape = mesh::Geometry::default();
        shape.landmark_face(IVec3::ZERO, Face::South, layer);
        shape.landmark_face(IVec3::ZERO, Face::Up, layer);
        let mut crown = Mesh::from(shape);
        let x0 = -63. - natural.x;
        let x1 = -55. - natural.x;
        let z0 = -67. - natural.z;
        let z1 = -59. - natural.z;
        let y0 = 1020. + drop;
        let y1 = 1026. + drop;
        let mut positions = Vec::new();
        for side in [Face::South, Face::Up] {
            let (u, v) = side.basis();
            let n = side.normal().as_vec3();
            for shift in [-u - v, u - v, u + v, -u + v] {
                let p = n + shift;
                positions.push([
                    if p.x < 0. { x0 } else { x1 },
                    if p.y < 0. { y0 } else { y1 },
                    if p.z < 0. { z0 } else { z1 },
                ]);
            }
        }
        crown.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        let mut block = mesh::Geometry::default();
        block.landmark_face(
            IVec3::new(5, 30, 4),
            Face::South,
            Vec3::X.extend(mesh::TEXTURED_WALL + 127.),
        );
        let [crown_handle, block_handle] = [crown, Mesh::from(block)]
            .map(|m| app.world_mut().resource_mut::<Assets<Mesh>>().add(m));
        let tree = app
            .world_mut()
            .spawn((
                Mesh3d(crown_handle),
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
                Transform::from_translation(natural),
            ))
            .id();
        app.world_mut().spawn((
            Mesh3d(block_handle),
            MeshMaterial3d::<HorizonMaterial>::default(),
            Visibility::Inherited,
            Transform::from_translation(landmark),
        ));
        app.update();
        let draw = app.world().get::<Mesh3d>(tree).unwrap().id();
        let clipped = app.world().resource::<Assets<Mesh>>().get(draw).unwrap();
        let mut side_max = f32::NEG_INFINITY;
        let mut cap_min = f32::INFINITY;
        for tri in clipped.triangles().unwrap() {
            let [a, b, c] = tri.vertices.map(|p| p + natural - Vec3::Y * drop);
            let normal = (b - a).cross(c - a);
            if normal.z > 0. {
                side_max = side_max.max(a.y).max(b.y).max(c.y);
            } else if normal.y > 0. {
                cap_min = cap_min.min(a.y).min(b.y).min(c.y);
            }
        }
        assert_eq!(side_max.to_bits(), 1026.0_f32.to_bits());
        assert_eq!(cap_min.to_bits(), 1026.0_f32.to_bits());
    }

    /// Unrelated reads and writes must not hash uploaded landmarks. Editable CPU sources
    /// must still lose their certificate on the first frame of a silent or late edit.
    #[test]
    fn unrelated_mesh_edits_skip_rehashing_while_landmark_edits_reclip() {
        let mut checker = mesh::Geometry::default();
        for z in 0..32 {
            for y in 0..32 {
                for x in ((y + z) & 1..32).step_by(2) {
                    for face in voxel_block::Face::ALL {
                        checker.landmark_face(
                            IVec3::new(x, y, z),
                            face,
                            Vec3::ONE.extend(mesh::TEXTURED_WALL + 105.),
                        );
                    }
                }
            }
        }
        // Match the worker's upload policy and simulate extraction in this headless app.
        let mut checker = Mesh::from(checker);
        checker.asset_usage = RenderAssetUsages::RENDER_WORLD;
        let mut app = batch_scene();
        let off = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Rectangle::new(1., 1.)));
        let mut uploads = Vec::new();
        for n in 0..4 {
            let panel = super::LandmarkSlice::store(
                checker.clone(),
                &mut app.world_mut().resource_mut::<Assets<Mesh>>(),
            );
            uploads.push(panel.1.id());
            app.world_mut().spawn((
                panel,
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
                Transform::from_xyz(n as f32 * 64., 192., 1760.),
            ));
        }
        app.update();
        for id in uploads {
            app.world_mut()
                .resource_mut::<Assets<Mesh>>()
                .get_mut_untracked(id)
                .unwrap()
                .take_gpu_data()
                .unwrap();
        }
        for _ in 0..4 {
            app.update();
        }
        for mutate in [false, true] {
            let mut samples = Vec::with_capacity(25);
            for _ in 0..25 {
                if mutate {
                    app.world_mut()
                        .resource_mut::<Assets<Mesh>>()
                        .get_mut(&off)
                        .unwrap()
                        .translate_by(Vec3::X);
                } else {
                    std::hint::black_box(
                        app.world()
                            .resource::<Assets<Mesh>>()
                            .get(&off)
                            .unwrap()
                            .count_vertices(),
                    );
                }
                let start = std::time::Instant::now();
                app.update();
                samples.push(start.elapsed());
            }
            samples.sort_unstable();
            assert!(
                samples[12] < std::time::Duration::from_micros(600),
                "mutate={mutate} median={:?}",
                samples[12]
            );
        }

        // Include an unrelated notification both before and after the asset event flush.
        let duplicate = |mesh: &mut Mesh| match mesh.indices_mut().unwrap() {
            bevy::mesh::Indices::U16(v) => v.copy_within(..6, 6),
            bevy::mesh::Indices::U32(v) => v.copy_within(..6, 6),
        };
        for timing in ["early_untracked", "early_mixed", "late_other_event"] {
            let mut app = batch_scene();
            let mut block = mesh::Geometry::default();
            for side in voxel_block::Face::ALL {
                block.landmark_face(
                    IVec3::new(5, 7, 11),
                    side,
                    Vec3::ONE.extend(mesh::TEXTURED_WALL + 105.),
                );
            }
            let (tag, draw) = super::LandmarkSlice::store(
                Mesh::from(block),
                &mut app.world_mut().resource_mut::<Assets<Mesh>>(),
            );
            let id = draw.id();
            let spare = app
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(Mesh::from(Rectangle::new(1., 1.)));
            let other = spare.id();
            let wall = app
                .world_mut()
                .spawn((
                    tag,
                    draw,
                    MeshMaterial3d::<HorizonMaterial>::default(),
                    Visibility::Inherited,
                ))
                .id();
            let trigger =
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let gate = std::sync::Arc::clone(&trigger);
            app.add_systems(
                PostUpdate,
                (move |mut meshes: ResMut<'_, Assets<Mesh>>,
                       mut events: MessageWriter<'_, AssetEvent<Mesh>>| {
                    if gate.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        duplicate(&mut meshes.get_mut(id).unwrap());
                        meshes.get_mut(other).unwrap().translate_by(Vec3::X);
                        events.write(AssetEvent::Modified { id: other });
                    }
                })
                .after(bevy::asset::AssetEventSystems)
                .before(super::ProxyBatches::sync),
            );
            app.update();
            if timing == "late_other_event" {
                trigger.store(true, std::sync::atomic::Ordering::SeqCst);
            } else {
                let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
                duplicate(meshes.get_mut_untracked(id).unwrap());
                if timing == "early_mixed" {
                    meshes.get_mut(other).unwrap().translate_by(Vec3::X);
                }
            }
            app.update();
            let active = app.world().get::<Mesh3d>(wall).unwrap().id();
            let triangles = app
                .world()
                .resource::<Assets<Mesh>>()
                .get(active)
                .unwrap()
                .triangles()
                .unwrap()
                .count();
            assert_eq!(triangles, 10, "timing={timing}");
            assert!(
                app.world()
                    .get::<super::LandmarkSlice>(wall)
                    .unwrap()
                    .0
                    .is_none(),
                "timing={timing}"
            );
        }
    }
}
