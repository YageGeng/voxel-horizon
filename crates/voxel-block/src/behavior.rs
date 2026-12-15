//! Data-driven state transitions and collision shapes compiled with the registry.

use std::collections::BTreeMap;

use glam::Vec3;
use serde::Deserialize;
use typed_builder::TypedBuilder;

use crate::placement::PlacedForm;
use crate::tags::TagTable;
use crate::{
    Aabb, BlockDataFile, BlockDef, BlockId, BlockRegistry, Face, RegistryError,
    ResourceLocation, SupportType, TagId,
};

/// Movement shape for a block. Selection always comes from the visual model.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CollisionShape {
    #[default]
    Model,
    Fence,
    Gate,
}

/// Optional, composable behaviors in a block data file.
#[derive(Clone, Debug, Default, Deserialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct BehaviorFile {
    /// Property initialized from the player's horizontal look direction.
    #[builder(default)]
    pub look_facing: Option<String>,
    /// Opens independent single-chest storage at the placed block's position.
    #[serde(default)]
    #[builder(default)]
    pub chest: bool,
    /// Opens a 3×3 crafting grid, like vanilla crafting table; the block stores nothing.
    #[serde(default)]
    #[builder(default)]
    pub crafting_table: bool,
    /// Boolean property switched by using the block.
    #[builder(default)]
    pub toggle: Option<String>,
    /// Opens a furnace, like vanilla `FurnaceBlock`; the named boolean property shows
    /// whether it burns.
    #[builder(default)]
    pub furnace: Option<String>,
    /// Tag of compatible fences and gates; full solid sides connect as well.
    #[builder(default)]
    pub connects_to: Option<ResourceLocation>,
    /// Shape used for movement; the model remains selectable when a gate opens.
    #[serde(default)]
    #[builder(default)]
    pub collision: CollisionShape,
    /// Stands on the block below: it cannot be placed without a sturdy top there, and
    /// breaks into its drop once that support goes away, like vanilla plants.
    #[serde(default)]
    #[builder(default)]
    pub needs_support: bool,
    /// Named sprite variants held by the face above instead of the floor.
    #[serde(default)]
    #[builder(default)]
    pub ceiling_sprites: Vec<String>,
    /// Ceiling sprites that may continue below an identical, non-solid segment.
    #[serde(default)]
    #[builder(default)]
    pub chain_sprites: Vec<String>,
    /// Authored fronts are independent of each species' position in the pack.
    #[serde(default)]
    #[builder(default)]
    pub sprite_facing: BTreeMap<String, crate::SpriteFacing>,
    /// Explicit opt-in for a standalone volume. Shared families must mark individual species.
    #[serde(default)]
    #[builder(default)]
    pub waterloggable: bool,
    /// The only species in a shared sprite block allowed to occupy a water cell.
    #[serde(default)]
    #[builder(default)]
    pub waterloggable_sprites: Vec<String>,
    /// Property (`up`, `north`, `east`, `south`, `west`) naming the way the block points
    /// away from what holds it, like vanilla torch and wall torch: `up` stands on the
    /// middle of the top below, a side hangs on the whole face behind it. Placement tries
    /// the sides in vanilla order, and the block breaks into its drop once its holder goes.
    #[builder(default)]
    pub attach: Option<String>,
}

/// A mixed-radix property digit. Indices map semantic values to the file's order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Property<const N: usize> {
    base: u16,
    stride: u16,
    indices: [u16; N],
}

impl<const N: usize> Property<N> {
    /// Validates a behavior's entire property domain and compiles constant-time transitions.
    fn resolve(
        def: &BlockDef,
        name: &str,
        domain: [&str; N],
    ) -> Result<Self, RegistryError> {
        let invalid = || RegistryError::BadBehavior {
            block: def.name.to_string(),
            reason: format!(
                "property `{name}` must contain exactly {}",
                domain.join(", ")
            ),
        };
        let (position, (_, values)) = def
            .properties
            .iter()
            .enumerate()
            .find(|(_, (p, _))| p == name)
            .ok_or_else(invalid)?;
        if values.len() != N {
            return Err(invalid());
        }
        let mut indices = [0; N];
        for (index, value) in indices.iter_mut().zip(domain) {
            *index = values
                .iter()
                .position(|v| v == value)
                .and_then(|i| u16::try_from(i).ok())
                .ok_or_else(invalid)?;
        }
        Ok(Self {
            base: def.first_state.0,
            stride: u16::try_from(def.stride(position))
                .map_err(|_overflow| invalid())?,
            indices,
        })
    }

    /// Reads the underlying value index from an id belonging to this block.
    fn digit(&self, id: BlockId) -> u16 {
        ((id.0 - self.base) / self.stride) % N as u16
    }

    /// Replaces only this digit, retaining the other properties of the state.
    fn set(&self, id: BlockId, index: u16) -> BlockId {
        BlockId(id.0 - self.digit(id) * self.stride + index * self.stride)
    }
}

/// Compiled tag lookup and boolean properties in horizontal face order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FenceLinks {
    tag: TagId,
    sides: [Property<2>; 4],
}

/// Only blocks which opt into behaviors allocate one of these descriptors.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub(crate) struct BlockBehavior {
    #[builder(default)]
    facing: Option<Property<4>>,
    #[builder(default)]
    toggle: Option<Property<2>>,
    /// A furnace's lit property.
    #[builder(default)]
    furnace: Option<Property<2>>,
    #[builder(default)]
    links: Option<FenceLinks>,
    /// The attached side's property, in [`BlockBehavior::ATTACH`] order.
    #[builder(default)]
    attach: Option<Property<5>>,
    shape: CollisionShape,
    chest: bool,
    crafting_table: bool,
    needs_support: bool,
    /// Indexed by state offset; ordinary plants and torches allocate no table.
    mounts: Box<[SpriteMount]>,
}

/// A chain can carry its own next segment without making its whole face sturdy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpriteMount {
    Floor,
    Waterloggable,
    Ceiling,
    Chain,
}

impl BehaviorFile {
    /// Resolve per-species support and explicit waterlogging once, keeping
    /// placement, replication and later support checks free of string lookups.
    fn sprite_mounts(
        &self,
        def: &BlockDef,
        solid: bool,
    ) -> Result<Box<[SpriteMount]>, RegistryError> {
        let bad = |reason| RegistryError::BadBehavior {
            block: def.name.to_string(),
            reason,
        };
        if let Some(name) = self
            .chain_sprites
            .iter()
            .find(|n| !self.ceiling_sprites.contains(n))
        {
            return Err(bad(format!(
                "chain sprite {name} must be a ceiling sprite"
            )));
        }
        if self.ceiling_sprites.is_empty()
            && self.waterloggable_sprites.is_empty()
            && !self.waterloggable
        {
            return Ok(Box::default());
        }
        if !self.needs_support || self.attach.is_some() {
            return Err(bad(
                "sprite mounts require a supported block without attach".into(),
            ));
        }
        if solid
            && (self.waterloggable || !self.waterloggable_sprites.is_empty())
        {
            return Err(bad(
                "waterloggable covers must have no collision".into()
            ));
        }
        if self.waterloggable {
            // Shared families must opt in per species. A block-wide switch
            // must not enable every terrestrial flower beside a reed.
            if !def.properties.is_empty()
                || !self.waterloggable_sprites.is_empty()
                || !self.ceiling_sprites.is_empty()
            {
                return Err(bad(
                    "waterloggable requires a standalone floor plant".into(),
                ));
            }
            return Ok(Box::new([SpriteMount::Waterloggable]));
        }
        let sprites = def
            .sprite_variants()
            .ok_or_else(|| bad("sprite mounts require source_sprite".into()))?;
        let mut mounts = vec![SpriteMount::Floor; sprites.len()];
        for name in &self.ceiling_sprites {
            let mount = sprites
                .iter()
                .position(|s| s == name)
                .and_then(|i| mounts.get_mut(i))
                .ok_or_else(|| bad(format!("unknown ceiling sprite {name}")))?;
            *mount = if self.chain_sprites.contains(name) {
                SpriteMount::Chain
            } else {
                SpriteMount::Ceiling
            };
        }
        for name in &self.waterloggable_sprites {
            let mount = sprites
                .iter()
                .position(|s| s == name)
                .and_then(|i| mounts.get_mut(i))
                .filter(|mount| **mount == SpriteMount::Floor)
                .ok_or_else(|| {
                    bad(format!("invalid waterloggable floor sprite {name}"))
                })?;
            *mount = SpriteMount::Waterloggable;
        }
        Ok(mounts.into_boxed_slice())
    }
}

impl BlockBehavior {
    /// Horizontal state values in the same order as Face::HORIZONTAL.
    const DIRECTIONS: [&'static str; 4] = ["north", "east", "south", "west"];
    /// Values of an attach property, pointing away from the holder.
    const ATTACH: [&'static str; 5] = ["up", "north", "east", "south", "west"];
    /// The directions the [`Self::ATTACH`] values name.
    const ATTACH_SIDES: [Face; 5] =
        [Face::Up, Face::North, Face::East, Face::South, Face::West];

    /// Resolves content references while the registry is still being built.
    fn compile(
        file: &BehaviorFile,
        def: &BlockDef,
        tags: &TagTable,
        solid: bool,
    ) -> Result<Self, RegistryError> {
        let boolean =
            |name: &str| Property::resolve(def, name, ["false", "true"]);
        let facing = file
            .look_facing
            .as_deref()
            .map(|name| Property::resolve(def, name, Self::DIRECTIONS))
            .transpose()?;
        let toggle = file.toggle.as_deref().map(boolean).transpose()?;
        let furnace = file.furnace.as_deref().map(boolean).transpose()?;
        let attach = file
            .attach
            .as_deref()
            .map(|name| Property::resolve(def, name, Self::ATTACH))
            .transpose()?;
        // Compile the floor/ceiling and waterlogging capabilities together to
        // reject contradictions before an item can reach either placement path.
        let mounts = file.sprite_mounts(def, solid)?;
        let links = if let Some(tag) = &file.connects_to {
            // Neighbor updates rewrite every side, so a user toggle needs its own property.
            if let Some(property) = file.toggle.as_deref()
                && Self::DIRECTIONS.contains(&property)
            {
                return Err(RegistryError::BadBehavior {
                    block: def.name.to_string(),
                    reason: format!(
                        "toggle cannot write property `{property}` because connects_to manages it"
                    ),
                });
            }
            let tag =
                tags.tag(tag).ok_or_else(|| RegistryError::BadBehavior {
                    block: def.name.to_string(),
                    reason: format!("connection tag `{tag}` does not exist"),
                })?;
            let [north, east, south, west] = Self::DIRECTIONS;
            Some(FenceLinks {
                tag,
                sides: [
                    boolean(north)?,
                    boolean(east)?,
                    boolean(south)?,
                    boolean(west)?,
                ],
            })
        } else {
            None
        };
        let valid = match file.collision {
            CollisionShape::Model => true,
            CollisionShape::Fence => solid && links.is_some(),
            CollisionShape::Gate => {
                solid && facing.is_some() && toggle.is_some()
            },
        };
        if !valid {
            return Err(RegistryError::BadBehavior {
                block: def.name.to_string(),
                reason: format!(
                    "{:?} collision requires a solid block with matching behavior properties",
                    file.collision
                ),
            });
        }
        Ok(Self::builder()
            .facing(facing)
            .toggle(toggle)
            .furnace(furnace)
            .links(links)
            .attach(attach)
            .shape(file.collision)
            .chest(file.chest)
            .crafting_table(file.crafting_table)
            .needs_support(file.needs_support)
            .mounts(mounts)
            .build())
    }

    /// Whether this gate admits passage along Z (and accepts fence arms along X).
    fn passage_along_z(&self, id: BlockId) -> bool {
        self.facing.as_ref().is_some_and(|p| {
            let facing = p.digit(id);
            facing == p.indices[0] || facing == p.indices[2]
        })
    }

    /// Bakes 24/16-high movement shapes independently of the model's selection boxes.
    fn bake_collision(&self, id: BlockId, boxes: &mut Vec<Aabb>) {
        const LO: f32 = 6.0 / 16.0;
        const HI: f32 = 10.0 / 16.0;
        const HEIGHT: f32 = 24.0 / 16.0;
        let slab = |x, z, xx, zz| Aabb {
            min: Vec3::new(x, 0., z),
            max: Vec3::new(xx, HEIGHT, zz),
        };
        match self.shape {
            CollisionShape::Model => {},
            CollisionShape::Gate => {
                boxes.clear();
                if self
                    .toggle
                    .as_ref()
                    .is_some_and(|p| p.digit(id) == p.indices[0])
                {
                    boxes.push(if self.passage_along_z(id) {
                        slab(0., LO, 1., HI)
                    } else {
                        slab(LO, 0., HI, 1.)
                    });
                }
            },
            CollisionShape::Fence => {
                let Some(links) = &self.links else { return };
                let [north, east, south, west] =
                    links.sides.each_ref().map(|p| p.digit(id) == p.indices[1]);
                // Grow the central post along Z, then add only the X arms that exist.
                boxes.clear();
                boxes.push(slab(
                    LO,
                    if north { 0. } else { LO },
                    HI,
                    if south { 1. } else { HI },
                ));
                if west {
                    boxes.push(slab(0., LO, LO, HI));
                }
                if east {
                    boxes.push(slab(HI, LO, 1., HI));
                }
            },
        }
    }
}

impl BlockRegistry {
    /// Resolves behavior tags after tag expansion and precomputes movement shapes once.
    pub(crate) fn install_behaviors(
        &mut self,
        files: &BTreeMap<ResourceLocation, BlockDataFile>,
    ) -> Result<(), RegistryError> {
        for def in &mut self.blocks {
            let Some(data) = files.get(&def.name) else {
                continue;
            };
            let Some(file) = &data.behaviors else {
                continue;
            };
            let behavior =
                BlockBehavior::compile(file, def, &self.tags, data.solid)?;
            let states = self
                .states
                .iter_mut()
                .skip(usize::from(def.first_state.0))
                .take(usize::from(def.state_count));
            for (id, state) in (def.first_state.0..=u16::MAX).zip(states) {
                // The sparse plane currently represents non-colliding plant volumes only.
                let (base, _) =
                    def.state_parts(usize::from(id - def.first_state.0));
                if behavior.mounts.get(base)
                    == Some(&SpriteMount::Waterloggable)
                    && state.plant.is_none()
                {
                    return Err(RegistryError::BadBehavior {
                        block: def.name.to_string(),
                        reason: "waterloggable requires a volume plant".into(),
                    });
                }
                behavior.bake_collision(BlockId(id), &mut state.collision);
            }
            def.behavior = Some(Box::new(behavior));
        }
        Ok(())
    }

    /// Sets a declared facing property from the direction the placing player looks.
    pub(crate) fn orient_by_look(&self, id: BlockId, look: Vec3) -> BlockId {
        let Some(p) = self
            .block_of(id)
            .behavior
            .as_ref()
            .and_then(|b| b.facing.as_ref())
        else {
            return id;
        };
        let [north, east, south, west] = p.indices;
        let value = if look.x.abs() > look.z.abs() {
            if look.x > 0.0 { east } else { west }
        } else if look.z > 0.0 {
            south
        } else {
            north
        };
        p.set(id, value)
    }

    /// Whether interacting with this state opens its block-local single chest.
    #[must_use]
    pub fn is_chest(&self, id: BlockId) -> bool {
        self.block_of(id)
            .behavior
            .as_ref()
            .is_some_and(|behavior| behavior.chest)
    }

    /// Whether interacting with this state opens a crafting table's 3×3 grid.
    #[must_use]
    pub fn is_crafting_table(&self, id: BlockId) -> bool {
        self.block_of(id)
            .behavior
            .as_ref()
            .is_some_and(|behavior| behavior.crafting_table)
    }

    /// Whether interacting with this state opens a furnace.
    #[must_use]
    pub fn is_furnace(&self, id: BlockId) -> bool {
        self.block_of(id)
            .behavior
            .as_ref()
            .is_some_and(|behavior| behavior.furnace.is_some())
    }

    /// This furnace state shown burning or not; `None` for a state that is no furnace.
    #[must_use]
    pub fn furnace_lit(&self, id: BlockId, lit: bool) -> Option<BlockId> {
        let p = self.block_of(id).behavior.as_ref()?.furnace.as_ref()?;
        let [off, on] = p.indices;
        Some(p.set(id, if lit { on } else { off }))
    }

    /// Whether this state hangs on a neighbor and breaks without it.
    #[must_use]
    pub fn needs_support(&self, id: BlockId) -> bool {
        self.support(id).is_some()
    }

    /// Apply the same support rule to local previews, staged edits and newly loaded seams.
    /// Unknown terrain is provisional until its chunk arrives.
    pub fn is_supported(
        &self,
        id: BlockId,
        neighbor: impl FnOnce(Face) -> Option<BlockId>,
    ) -> bool {
        self.support(id).is_none_or(|(side, support)| {
            neighbor(side).is_none_or(|holder| {
                // Never grant other attachments a solid face on a hanging plant.
                self.state(holder).is_face_sturdy(side.opposite(), support)
                    || (holder == id
                        && self.sprite_mount(id) == SpriteMount::Chain)
            })
        })
    }

    /// Look up the sprite's mount without parsing properties on each neighbor edit.
    fn sprite_mount(&self, id: BlockId) -> SpriteMount {
        let def = self.block_of(id);
        // A rotated sign still hangs from the ceiling; appended forms share the base mount.
        let (offset, _) =
            def.state_parts(usize::from(id.0 - def.first_state.0));
        def.behavior
            .as_ref()
            .and_then(|behavior| behavior.mounts.get(offset))
            .copied()
            .unwrap_or(SpriteMount::Floor)
    }

    /// Only an explicit pack marker permits sharing water with a placed species.
    #[must_use]
    pub fn waterloggable(&self, id: BlockId) -> bool {
        self.sprite_mount(id) == SpriteMount::Waterloggable
    }

    /// Apply the same water host and explicit-marker checks to edits and remote replay.
    #[must_use]
    pub fn accepts_waterlogged(&self, host: BlockId, cover: BlockId) -> bool {
        self.block_of(host).view_medium == crate::ViewMedium::Water
            && self.state(host).fluid.is_some()
            && self.waterloggable(cover)
    }

    /// The side of the cell whose neighbor holds this state, and how much of that
    /// neighbor's face toward it must be sturdy; `None` for states that need no holder.
    #[must_use]
    pub fn support(&self, id: BlockId) -> Option<(Face, SupportType)> {
        let def = self.block_of(id);
        let behavior = def.behavior.as_ref()?;
        // A wall plate is held by the face directly behind its rotated front.
        if let Some(PlacedForm::Facing(front, crate::SpriteFacing::Wall)) =
            self.form(id)
        {
            return Some((front.opposite(), SupportType::Full));
        }
        let Some(p) = &behavior.attach else {
            // Stand on a sturdy top or hang from a sturdy underside, using the same
            // rule for placement and for later edits to the holder.
            let side = match self.sprite_mount(id) {
                SpriteMount::Floor | SpriteMount::Waterloggable => Face::Down,
                SpriteMount::Ceiling | SpriteMount::Chain => Face::Up,
            };
            return behavior.needs_support.then_some((side, SupportType::Full));
        };
        let value = p.indices.iter().position(|&i| i == p.digit(id))?;
        Some(match BlockBehavior::ATTACH_SIDES.get(value)? {
            Face::Up => (Face::Down, SupportType::Center),
            facing => (facing.opposite(), SupportType::Full),
        })
    }

    /// States to try, best first, when placing `id` against the face `clicked`, or into a
    /// replaced block for `None`, while looking along `look`. A block with an attach
    /// property follows vanilla `StandingAndWallBlockItem`: sides nearest the look first,
    /// the clicked block's side ahead of them; below stands it up and above never holds
    /// it. Vanilla tries every wall at the first wall side, so it stands first only when
    /// below comes before all walls. Any other block has just its own state.
    #[must_use]
    pub fn attachments(
        &self,
        id: BlockId,
        clicked: Option<Face>,
        look: Vec3,
    ) -> Vec<BlockId> {
        let Some(p) = self
            .block_of(id)
            .behavior
            .as_ref()
            .and_then(|b| b.attach.as_ref())
        else {
            return vec![id];
        };
        // Vanilla `BlockPlaceContext.getNearestLookingDirections`.
        let mut order = Face::ALL;
        // `partial_cmp`, unlike `total_cmp`, ties -0 with 0 for sides across the look.
        order.sort_by(|a, b| {
            look.dot(b.normal().as_vec3())
                .partial_cmp(&look.dot(a.normal().as_vec3()))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if let Some(face) = clicked
            && let Some(at) = order.iter().position(|&s| s == face.opposite())
            && let Some(ahead) = order.get_mut(..=at)
        {
            ahead.rotate_right(1);
        }
        let pointing = |facing: Face| {
            let value = BlockBehavior::ATTACH_SIDES
                .iter()
                .position(|&side| side == facing)?;
            Some(p.set(id, *p.indices.get(value)?))
        };
        let horizontal = |side: &Face| Face::HORIZONTAL.contains(side);
        let walls = order
            .iter()
            .filter(|side| horizontal(side))
            .filter_map(|side| pointing(side.opposite()));
        let standing = pointing(Face::Up);
        if order.iter().position(|&side| side == Face::Down)
            < order.iter().position(horizontal)
        {
            standing.into_iter().chain(walls).collect()
        } else {
            walls.chain(standing).collect()
        }
    }

    /// State reached on use, or None if a right click should place the held block.
    #[must_use]
    pub fn toggled(&self, id: BlockId) -> Option<BlockId> {
        let p = self.block_of(id).behavior.as_ref()?.toggle.as_ref()?;
        Some(p.set(id, 1 - p.digit(id)))
    }

    /// Whether horizontal changes in the neighborhood affect this state.
    #[must_use]
    pub fn has_connections(&self, id: BlockId) -> bool {
        self.block_of(id)
            .behavior
            .as_ref()
            .is_some_and(|b| b.links.is_some())
    }

    /// Resolves a fence's four connections, preserving the stored bit for unavailable neighbors.
    #[must_use]
    pub fn connected_state(
        &self,
        mut id: BlockId,
        mut neighbor: impl FnMut(Face) -> Option<BlockId>,
    ) -> BlockId {
        let block = self.state(id).block;
        let Some(links) = self
            .block(block)
            .behavior
            .as_ref()
            .and_then(|b| b.links.as_ref())
        else {
            return id;
        };
        for (side, prop) in Face::HORIZONTAL.into_iter().zip(&links.sides) {
            let Some(other) = neighbor(side) else {
                continue;
            };
            let state = self.state(other);
            let tagged = self.has_tag(other, links.tag);
            let connects = if let Some(gate) = self
                .block(state.block)
                .behavior
                .as_ref()
                .filter(|b| b.shape == CollisionShape::Gate)
            {
                tagged
                    && (gate.passage_along_z(other)
                        == matches!(side, Face::East | Face::West))
            } else {
                tagged
                    || block == state.block
                    || (state.solid
                        && state.occludes.get(side.opposite().index())
                            == Some(&true))
            };
            let [off, on] = prop.indices;
            id = prop.set(id, if connects { on } else { off });
        }
        id
    }
}
