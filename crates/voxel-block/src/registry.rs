//! The immutable block registry shared by every engine layer.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use glam::Vec3;
use typed_builder::TypedBuilder;

use crate::tags::TagTable;
use crate::{
    BlockId, BlockState, Face, FacePaint, Paint, ResourceLocation, TagId,
    ViewMedium,
};

/// One block kind and its contiguous range of state ids.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub struct BlockDef {
    /// Resistance to mining, shared by every state.
    #[builder(default)]
    pub hardness: crate::Hardness,
    /// Whether the block drops only when mined with a tool made for it.
    #[builder(default)]
    pub requires_tool: bool,
    /// Item that mining the block yields when harvested; `None` yields its own item.
    #[builder(default)]
    pub drop: Option<ResourceLocation>,
    /// Exact-state rules are resolved after every target item has a number.
    #[builder(default)]
    pub state_drops: Vec<crate::StateDrop>,
    /// Block id, e.g. `horizon:stone`.
    pub name: ResourceLocation,
    /// First state id of the block (its default state).
    pub first_state: BlockId,
    /// Mixed-radix states followed by the sparse placement forms below.
    pub state_count: u16,
    /// Sorted by source offset. The original species always occupy the first slots.
    #[builder(default)]
    pub(crate) forms: Vec<(usize, crate::placement::PlacedForm)>,
    /// Properties in key order; the first property varies fastest.
    #[builder(default)]
    pub properties: Vec<(String, Vec<String>)>,
    /// Whether faces between two blocks of this kind are hidden.
    #[builder(default)]
    pub cull_same: bool,
    /// Eligible near-field biome seams. Item models never use terrain adjacency.
    #[builder(default)]
    pub biome_blend: Option<crate::BiomeTint>,
    /// Optical medium inside the rendered volume.
    #[builder(default)]
    pub view_medium: ViewMedium,
    /// Rendered height below air, in cell units; collision and selection use the baked model.
    #[builder(default = 1.0)]
    pub exposed_height: f32,
    /// Flowing-surface texture of a fluid, a layer of the fluid texture array.
    #[builder(default)]
    pub flow_texture: Option<crate::TextureRef>,
    /// Linear RGB of the light the block emits; `None` takes
    /// [`BlockRegistry::DEFAULT_LIGHT_COLOR`].
    #[builder(default)]
    pub light_color: Option<Vec3>,
    /// Optional interactions compiled once all block tags are available.
    #[builder(default, setter(skip))]
    pub(crate) behavior: Option<Box<crate::behavior::BlockBehavior>>,
}

impl BlockDef {
    /// Highest block-light level supported by propagation and the vertex format.
    pub const MAX_LIGHT: u8 = 15;

    /// Returns the species in state order when a sprite alone defines each state.
    /// Orientation and connectivity properties must never split inventory stacks.
    #[must_use]
    pub fn sprite_variants(&self) -> Option<&[String]> {
        match self.properties.as_slice() {
            [(property, values)] if property == "source_sprite" => Some(values),
            _ => None,
        }
    }

    /// Decodes the value index of every property for state offset
    /// `offset`, in property order.
    fn value_indices(&self, offset: usize) -> impl Iterator<Item = usize> {
        let mut rest = offset;
        self.properties.iter().map(move |(_, values)| {
            let len = values.len().max(1);
            let index = rest % len;
            rest /= len;
            index
        })
    }

    /// `(property, value)` of every property in state offset `offset`,
    /// in property order; the one decode shared by baking and lookups.
    pub(crate) fn state_values(
        &self,
        offset: usize,
    ) -> impl Iterator<Item = (&str, &str)> {
        // Sparse placement forms reuse the species' predicates and emitted light.
        let (base, _) = self.state_parts(offset);
        self.properties.iter().zip(self.value_indices(base)).map(
            |((name, values), index)| {
                (name.as_str(), values.get(index).map_or("", String::as_str))
            },
        )
    }

    /// Offset contribution (stride) of property number `position`.
    pub(crate) fn stride(&self, position: usize) -> usize {
        self.properties
            .iter()
            .take(position)
            .map(|(_, values)| values.len().max(1))
            .product()
    }
}

/// Immutable light levels indexed by state ID, shared with chunk snapshots.
#[derive(Clone, Debug)]
pub struct EmissionTable {
    levels: Arc<[u8]>,
    maximum: u8,
}

impl FromIterator<u8> for EmissionTable {
    /// Records the maximum while compiling the registry's state lookup.
    fn from_iter<I: IntoIterator<Item = u8>>(levels: I) -> Self {
        let levels: Arc<[u8]> = levels.into_iter().collect();
        Self {
            maximum: levels.iter().copied().max().unwrap_or(0),
            levels,
        }
    }
}

impl EmissionTable {
    /// Compares content-pack identity without inspecting the level array.
    #[must_use]
    pub fn shares_levels(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.levels, &other.levels)
    }

    /// Identifies this pack in secondary caches without retaining its contents.
    #[must_use]
    pub fn weak_levels(&self) -> Weak<[u8]> {
        Arc::downgrade(&self.levels)
    }

    /// Unknown states have the same emission as air.
    #[must_use]
    #[inline]
    pub fn level(&self, id: BlockId) -> u8 {
        self.levels.get(usize::from(id.0)).copied().unwrap_or(0)
    }
}

impl PartialEq for EmissionTable {
    /// Snapshots of the same registry compare in constant time.
    fn eq(&self, other: &Self) -> bool {
        self.shares_levels(other) || self.levels == other.levels
    }
}

/// All blocks and baked states; state `0` is air.
#[derive(Clone, Debug, TypedBuilder)]
pub struct BlockRegistry {
    /// Precomputed rotations shared by all states referencing a plant row.
    #[builder(default)]
    pub(crate) plant_shapes: Vec<crate::plant::Shape>,
    /// Emission for every baked state.
    pub(crate) emissions: EmissionTable,
    pub(crate) blocks: Vec<BlockDef>,
    pub(crate) states: Vec<BlockState>,
    pub(crate) by_name: HashMap<ResourceLocation, u16>,
    pub(crate) tags: TagTable,
    /// Optional ice exception to the downward pull of water beside a sturdy face.
    #[builder(default)]
    pub(crate) ice: Option<TagId>,
    /// Pre-resolved shared replacement rule for client and authority placement.
    #[builder(default)]
    pub(crate) replaceable: Option<TagId>,
    /// Distinct face paints; entry `i` is the paint of [`FacePaint`] index `i`.
    pub(crate) paints: Vec<Paint>,
}

impl BlockRegistry {
    /// Warm color of block light from sources that author none; the voxel shaders'
    /// `LAMP_COLOR` holds the same value.
    pub const DEFAULT_LIGHT_COLOR: Vec3 = Vec3::new(1.0, 0.73, 0.40);

    /// Linear RGB of the light a state's block emits.
    #[must_use]
    pub fn light_color(&self, id: BlockId) -> Vec3 {
        self.block_of(id)
            .light_color
            .unwrap_or(Self::DEFAULT_LIGHT_COLOR)
    }

    /// Maximum propagation radius supported by the loaded content.
    #[must_use]
    pub fn max_light_emission(&self) -> u8 {
        self.emissions.maximum
    }

    /// Face paints indexed by [`FacePaint::index`], uploaded for packed vertices.
    #[must_use]
    pub fn paints(&self) -> &[Paint] {
        &self.paints
    }

    /// The palette entry of a baked face's paint.
    #[must_use]
    pub fn paint(&self, paint: FacePaint) -> Paint {
        self.paints
            .get(usize::from(paint.index()))
            .copied()
            .unwrap_or_default()
    }

    /// Shared state lookup used to index and update light sources.
    #[must_use]
    pub fn emissions(&self) -> &EmissionTable {
        &self.emissions
    }

    /// Baked data of a state; unknown ids resolve to air so that corrupt
    /// data can never index out of bounds.
    #[must_use]
    #[inline]
    pub fn state(&self, id: BlockId) -> &BlockState {
        self.states
            .get(usize::from(id.0))
            .or_else(|| self.states.first())
            .unwrap_or(&AIR_STATE)
    }

    /// Share the precipitation boundary between full sky scans and incremental edits.
    /// Glass and water can intercept rain without closing a light path.
    #[must_use]
    pub fn catches_rain(&self, id: BlockId) -> bool {
        if id == BlockId::AIR {
            return false;
        }
        let state = self.state(id);
        state.solid
            || state.fluid.is_some()
            || self.block(state.block).view_medium == ViewMedium::Water
    }

    /// Resolve the same visible cover for meshing and picking. Delay the sparse
    /// lookup until a fluid host actually needs it, even in a decorated chunk.
    #[must_use]
    #[inline]
    pub fn visible_overlay(
        &self,
        host: &BlockState,
        read: impl FnOnce() -> Option<BlockId>,
    ) -> Option<(BlockId, &BlockState)> {
        host.fluid?;
        let id = read()?;
        let model = self.state(id);
        (model.layer == crate::Layer::Cutout).then_some((id, model))
    }

    /// Block owning a state.
    #[must_use]
    pub fn block_of(&self, id: BlockId) -> &BlockDef {
        self.block(self.state(id).block)
    }

    /// Block by index; unknown indices resolve to air.
    #[must_use]
    #[inline]
    pub fn block(&self, index: u16) -> &BlockDef {
        self.blocks
            .get(usize::from(index))
            .or_else(|| self.blocks.first())
            .unwrap_or(&AIR_DEF)
    }

    /// Index of the block with id `id`.
    #[must_use]
    pub fn block_by_id(&self, id: &ResourceLocation) -> Option<u16> {
        self.by_name.get(id).copied()
    }

    /// Index of the block named `name` (`ns:path`, or a path in the
    /// default namespace); `None` for unknown or malformed names.
    #[must_use]
    pub fn block_by_name(&self, name: &str) -> Option<u16> {
        self.block_by_id(&name.parse().ok()?)
    }

    /// Index of block tag `id`.
    #[must_use]
    pub fn tag(&self, id: &ResourceLocation) -> Option<TagId> {
        self.tags.tag(id)
    }

    /// Whether `state` belongs to `tag`; O(1).
    #[must_use]
    pub fn has_tag(&self, state: BlockId, tag: TagId) -> bool {
        self.tags.contains(tag, state)
    }

    /// Default (first) state of a block.
    #[must_use]
    pub fn default_state(&self, block: u16) -> BlockId {
        self.block(block).first_state
    }

    /// Total number of states including air.
    #[must_use]
    pub fn state_count(&self) -> usize {
        self.states.len()
    }

    /// Stable item pose shared by inventory icons and the three-dimensional dropped model.
    #[must_use]
    pub fn item_model(&self, block: u16) -> &BlockState {
        self.item_model_at(self.default_state(block))
    }

    /// Show the front to the isometric viewer without changing placement or saved facing.
    #[must_use]
    pub fn item_model_at(&self, id: BlockId) -> &BlockState {
        let default = if self.property(id, "facing") == Some("north")
            || self.block_of(id).sprite_variants().is_some()
        {
            self.with_property(id, "facing", "south").unwrap_or(id)
        } else {
            id
        };
        // A connected span shows both the post and the rails in an isolated fence model.
        self.state(self.connected_state(default, |side| {
            matches!(side, Face::East | Face::West).then_some(default)
        }))
    }

    /// Number of blocks including air.
    #[must_use]
    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    /// Whether two states belong to the same block.
    #[must_use]
    pub fn same_block(&self, a: BlockId, b: BlockId) -> bool {
        self.state(a).block == self.state(b).block
    }

    /// Surface height of fluid state `id` in cell units with `above` on top, like vanilla
    /// `LiquidBlockRenderer.getHeight`: a full cell under the same fluid, `amount / 9`
    /// otherwise. `None` when `id` is not a fluid.
    #[must_use]
    // Corner sampling asks for this on every neighboring water cell during meshing.
    #[inline]
    pub fn fluid_height(&self, id: BlockId, above: BlockId) -> Option<f32> {
        let state = self.state(id);
        let level = state.fluid?;
        Some(if self.state(above).block == state.block {
            1.0
        } else {
            level.height()
        })
    }

    /// Value of property `name` in state `id`.
    #[must_use]
    pub fn property(&self, id: BlockId, name: &str) -> Option<&str> {
        let def = self.block_of(id);
        let offset = usize::from(id.0.checked_sub(def.first_state.0)?);
        // The optional suffix belongs only to its original species.
        def.state_values(offset)
            .chain(def.state_parts(offset).1.map(|form| form.property()))
            .find_map(|(key, value)| (key == name).then_some(value))
    }

    /// Water is a potential host, never an ordinary replacement. The selected
    /// material must pass the separate waterlogging check at the final destination.
    #[must_use]
    pub fn placement_target(&self, id: BlockId) -> bool {
        id == BlockId::AIR
            || self.block_of(id).view_medium == ViewMedium::Water
            || self.replaceable.is_some_and(|tag| self.has_tag(id, tag))
    }

    /// Name of state `id` that survives renumbering when a pack changes: the block id,
    /// followed by `[property=value,...]` in property order when the block has properties,
    /// like `horizon:water[level=3]`.
    #[must_use]
    pub fn state_name(&self, id: BlockId) -> String {
        let def = self.block_of(id);
        let offset = usize::from(id.0.saturating_sub(def.first_state.0));
        let form = def.state_parts(offset).1;
        if def.properties.is_empty() && form.is_none() {
            return def.name.to_string();
        }
        let values: Vec<String> = def
            .state_values(offset)
            .chain(form.map(|form| form.property()))
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        format!("{}[{}]", def.name, values.join(","))
    }

    /// Look up a block state, rejecting every malformed or unknown assignment.
    #[must_use]
    pub fn state_by_name(&self, name: &str) -> Option<BlockId> {
        let Some((block, suffix)) = name.split_once('[') else {
            return Some(self.default_state(self.block_by_name(name)?));
        };
        let id = self.default_state(self.block_by_name(block)?);
        suffix
            .strip_suffix(']')?
            .split(',')
            .try_fold(id, |id, pair| {
                let (property, value) = pair.split_once('=')?;
                self.with_property(id, property, value)
            })
    }

    /// State equal to `id` except that property `name` is `value`.
    #[must_use]
    pub fn with_property(
        &self,
        id: BlockId,
        name: &str,
        value: &str,
    ) -> Option<BlockId> {
        let def = self.block_of(id);
        let offset = usize::from(id.0.checked_sub(def.first_state.0)?);
        let (offset, form) = def.state_parts(offset);
        // Do not create a facing or season for species that do not declare it.
        if !def.forms.is_empty() && matches!(name, "facing" | "season") {
            return def.form_state(offset, name, value);
        }
        let position = def.properties.iter().position(|(p, _)| p == name)?;
        let (_, values) = def.properties.get(position)?;
        let new_index = values.iter().position(|v| v == value)?;
        let old_index = def.value_indices(offset).nth(position)?;
        let stride = def.stride(position);
        let new_offset = offset - old_index * stride + new_index * stride;
        if let Some(form) = form {
            let (key, value) = form.property();
            return def.form_state(new_offset, key, value);
        }
        let new_id = usize::from(def.first_state.0) + new_offset;
        u16::try_from(new_id).ok().map(BlockId)
    }

    /// State to place for `block` when the player clicked a face with
    /// outward normal `hit_normal` while looking along `look`.
    ///
    /// A face-only caller has no sub-cell hit. Use the midpoint for this preview.
    #[must_use]
    pub fn placement_state(
        &self,
        block: u16,
        hit_normal: Face,
        look: Vec3,
    ) -> BlockId {
        self.place_from(self.default_state(block), hit_normal, look, 0.5)
    }
}

/// Fallback air state for an (impossible) empty registry.
static AIR_STATE: BlockState = BlockState {
    plant: None,
    snow_cover: false,
    block: 0,
    faces: crate::state::StateModel::EMPTY,
    overlapping_tiles: 0,
    occludes: [false; 6],
    partial_sides: None,
    collision: Vec::new(),
    selection: Vec::new(),
    layer: crate::Layer::Opaque,
    solid: false,
    fluid: None,
};

/// Fallback air block for an (impossible) empty registry.
static AIR_DEF: BlockDef = BlockDef {
    hardness: crate::Hardness::ZERO,
    requires_tool: false,
    drop: None,
    state_drops: Vec::new(),
    name: ResourceLocation::EMPTY,
    first_state: BlockId::AIR,
    state_count: 1,
    forms: Vec::new(),
    properties: Vec::new(),
    cull_same: false,
    biome_blend: None,
    exposed_height: 1.0,
    view_medium: ViewMedium::Air,
    flow_texture: None,
    light_color: None,
    behavior: None,
};
