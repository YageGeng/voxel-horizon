//! Compile the pack's gameplay tags once and locate actual foot contacts on demand.

use std::{collections::HashMap, sync::Arc};

use bevy::{ecs::system::SystemParam, prelude::*};
use voxel_assets::Blocks;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::ChunkPos;
use voxel_core::ResourceLocation;
use voxel_physics::PlayerMotion;
use voxel_world::{ChunkData, ChunkMap, ReadVoxels, VoxelReader};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Material {
    Wood,
    Stone,
    Earth,
    Snow,
}

/// A compact state lookup shared by both paths. Event names are parsed only on content change.
#[derive(Default, Resource)]
pub struct Materials {
    states: Vec<Option<Material>>,
    // The mixer can share an identifier across repeated steps without copying its strings.
    events: HashMap<(&'static str, Material), Arc<ResourceLocation>>,
}

impl From<&BlockRegistry> for Materials {
    /// Resolve tag membership before gameplay, keeping snow ahead of the shovel tag.
    fn from(registry: &BlockRegistry) -> Self {
        let tag =
            |name: &str| registry.tag(&name.parse().expect("material tag"));
        let axe = tag("mineable/axe");
        let earth =
            [tag("mineable/shovel"), tag("ground_cover"), tag("leaves")];
        let pick = tag("mineable/pickaxe");
        let states = (0..registry.state_count())
            .map(|index| {
                let id = BlockId(u16::try_from(index).ok()?);
                let model = registry.state(id);
                if id == BlockId::AIR || model.fluid.is_some() {
                    return None;
                }
                let name = &registry.block_of(id).name;
                let builtin =
                    name.namespace() == ResourceLocation::DEFAULT_NAMESPACE;
                let tagged = |tag| registry.has_tag(id, tag);
                if builtin
                    && matches!(
                        name.path(),
                        "snow"
                            | "snowy_grass"
                            | "veloren_snow"
                            | "veloren_art_snow"
                    )
                {
                    Some(Material::Snow)
                } else if axe.is_some_and(tagged) {
                    Some(Material::Wood)
                } else if model.plant.is_some()
                    || earth.iter().flatten().copied().any(tagged)
                {
                    Some(Material::Earth)
                } else if model.solid
                    || pick.is_some_and(tagged)
                    || (builtin && name.path() == "glass")
                {
                    Some(Material::Stone)
                } else {
                    None
                }
            })
            .collect();
        let mut events = HashMap::new();
        for (material, name) in [
            (Material::Wood, "wood"),
            (Material::Stone, "stone"),
            (Material::Earth, "earth"),
            (Material::Snow, "snow"),
        ] {
            for action in ["step", "land", "hit", "break", "place"] {
                events.insert(
                    (action, material),
                    Arc::new(
                        format!("horizon:material.{action}.{name}")
                            .parse()
                            .expect("material event"),
                    ),
                );
            }
        }
        Self { states, events }
    }
}

impl Materials {
    /// Rebuild only when the client replaces its registry, including the first pack load.
    pub(super) fn refresh(
        blocks: Res<'_, Blocks>,
        mut materials: ResMut<'_, Self>,
    ) {
        *materials = Self::from(blocks.0.as_ref());
    }

    /// Missing and unknown states are silent even if the pack contains a default hard surface.
    /// Use the same event ID for pack previews and gameplay contacts.
    pub fn event(
        &self,
        state: BlockId,
        action: &'static str,
    ) -> Option<&Arc<ResourceLocation>> {
        let material =
            self.states.get(usize::from(state.0)).copied().flatten()?;
        self.events.get(&(action, material))
    }
}

/// The residency check needs no voxel reads. Only a step or landing scans collision boxes.
#[derive(SystemParam)]
pub(super) struct Ground<'w, 's> {
    map: Res<'w, ChunkMap>,
    chunks: Query<'w, 's, (), With<ChunkData>>,
    reader: VoxelReader<'w, 's>,
}

impl Ground<'_, '_> {
    const TOLERANCE: f32 = 0.03;

    /// A missing support chunk must not carry a partial stride into freshly installed terrain.
    pub(super) fn loaded(&self, feet: Vec3) -> bool {
        let cell = (feet - Vec3::Y * Self::TOLERANCE).floor().as_ivec3();
        self.map
            .0
            .get(&ChunkPos::from_world(cell).0)
            .is_some_and(|&id| self.chunks.contains(id))
    }

    /// Pick the widest actual overlap within the foot plane, including half slabs
    /// and tall fences. Ascending cell order breaks ties independently of chunk order.
    pub(super) fn contact(&self, feet: Vec3) -> Option<(BlockId, Vec3)> {
        let view = self.reader.view();
        let registry = self.reader.registry();
        let body = PlayerMotion::body_at(feet);
        let min = body.min.floor().as_ivec3();
        let max = body.max.floor().as_ivec3();
        let y = feet.y.floor() as i32;
        let mut best = None;
        let mut area = 0.;
        for x in min.x..=max.x {
            for y in y.saturating_sub(2)..=y {
                for z in min.z..=max.z {
                    let cell = IVec3::new(x, y, z);
                    let Some(state) = view.block(cell) else {
                        continue;
                    };
                    for shape in &registry.state(state).collision {
                        let bounds = shape.translated(cell.as_vec3());
                        if (bounds.max.y - feet.y).abs() > Self::TOLERANCE {
                            continue;
                        }
                        let lo = body.min.xz().max(bounds.min.xz());
                        let hi = body.max.xz().min(bounds.max.xz());
                        let overlap = (hi - lo).max(Vec2::ZERO);
                        let covered = overlap.x * overlap.y;
                        if covered > area {
                            area = covered;
                            let mid = lo + overlap * 0.5;
                            best = Some((
                                state,
                                Vec3::new(mid.x, bounds.max.y + 0.04, mid.y),
                            ));
                        }
                    }
                }
            }
        }
        best
    }
}
