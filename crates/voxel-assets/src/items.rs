//! Stable block and tool IDs followed by the individual species of shared sprite blocks.

use std::{collections::HashMap, sync::Arc};

use bevy::math::{IVec3, Vec3};
use typed_builder::TypedBuilder;
use voxel_block::{
    BlockId, BlockRegistry, Face, ItemDataFile, ItemDisplay, ItemElementBaker,
    ItemModel, ItemShape, ModelResolver, ResourceLocation, TagId, TextureTable,
    ToolFile,
};
use voxel_inventory::Item;

use crate::{ContentError, OpaqueTexels};

/// Pack-local key for immutable model data. It never enters inventory, saves or the wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ItemModelId(u16);

/// One registered item.
#[derive(Debug, TypedBuilder)]
pub struct ItemDef {
    /// Stable name used in saves and translations.
    pub name: ResourceLocation,
    /// The handle stored in stacks.
    pub item: Item,
    /// Block placed by this item; `None` for items that cannot be placed.
    #[builder(default)]
    pub block: Option<BlockItem>,
    /// Dropped and held geometry with its display poses.
    pub model: Arc<ItemModel>,
    /// Shared cache key for the complete model, independent of the stack identity.
    pub model_id: ItemModelId,
    /// The blocks this item mines faster and harvests; `None` for items that are not tools.
    #[builder(default)]
    pub tool: Option<Tool>,
}

/// Placement identity of a stack. Color belongs to the world cell, never the stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockItem {
    /// Shared block kind, also used for orientation and support rules.
    pub kind: u16,
    /// An explicit material or sprite identity seeds placement before orientation.
    variant: Option<BlockId>,
}

impl BlockItem {
    /// Chooses the harvested species or applies normal placement rules for oriented blocks.
    #[must_use]
    pub fn placement_state(
        self,
        blocks: &BlockRegistry,
        face: Face,
        look: Vec3,
    ) -> BlockId {
        // Species select a starting state; they must still follow this click's orientation.
        blocks.place_from(self.default_state(blocks), face, look, 0.5)
    }

    /// Prevents clients from substituting a different species of the same block kind.
    #[must_use]
    pub fn allows(self, blocks: &BlockRegistry, state: BlockId) -> bool {
        // Only orientation and the chosen summer pose may vary within an issued identity.
        if blocks.state(state).block != self.kind {
            return false;
        }
        match self.variant {
            Some(id) => blocks.item_source(state) == id,
            None => {
                blocks.property(state, "axis") != Some("natural")
                    && blocks.property(state, "frosted") != Some("true")
                    && blocks.property(state, "season") != Some("snow")
                    && blocks.property(state, "lit") != Some("true")
                    && blocks.property(state, "open") != Some("true")
            },
        }
    }

    /// Resolves the state to sample for held light without applying a placement orientation.
    #[must_use]
    pub fn default_state(self, blocks: &BlockRegistry) -> BlockId {
        self.variant
            .unwrap_or_else(|| blocks.default_state(self.kind))
    }
}

/// A tool's blocks, speed and tier, resolved against the block registry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tool {
    /// Tag of the blocks the tool mines faster and harvests.
    pub blocks: TagId,
    /// How many times faster than a bare hand it mines them.
    pub speed: f64,
    /// Tag of the blocks too hard for the tool's tier: mined at its speed, never harvested.
    pub incorrect: Option<TagId>,
}

impl Tool {
    /// Mining time of `state` with `tool` in hand, and whether the block then drops, like
    /// Vanilla tool rules. A tool whose tag holds the block mines it at its speed and
    /// harvests it, unless the block is too hard for the tool's tier; otherwise the block
    /// mines at hand speed. A block that does not require a tool always drops.
    pub fn breaking(
        registry: &BlockRegistry,
        state: voxel_block::BlockId,
        tool: Option<Tool>,
    ) -> (std::time::Duration, bool) {
        let block = registry.block_of(state);
        let tool = tool.filter(|tool| registry.has_tag(state, tool.blocks));
        let harvests = tool.is_some_and(|tool| {
            !tool
                .incorrect
                .is_some_and(|tag| registry.has_tag(state, tag))
        });
        let drops = harvests || !block.requires_tool;
        let speed = tool.map_or(1.0, |tool| tool.speed);
        (block.hardness.duration(speed, drops), drops)
    }

    /// Resolves item `name`'s `file` to registered tags and checks its speed.
    ///
    /// # Errors
    /// [`ContentError::Item`] for a tag the pack does not define or a speed that is not
    /// finite and positive.
    fn resolve(
        blocks: &BlockRegistry,
        name: &ResourceLocation,
        file: &ToolFile,
    ) -> Result<Self, ContentError> {
        if !(file.speed.is_finite() && file.speed > 0.0) {
            return Err(ContentError::item(
                name,
                format_args!(
                    "tool speed {} is not a finite positive number",
                    file.speed
                ),
            ));
        }
        let tag = |tag: &ResourceLocation| {
            blocks.tag(tag).ok_or_else(|| {
                ContentError::item(
                    name,
                    format_args!("tool names unknown block tag {}", tag),
                )
            })
        };
        Ok(Self {
            blocks: tag(&file.mineable)?,
            speed: file.speed,
            incorrect: file
                .incorrect_for_drops
                .as_ref()
                .map(tag)
                .transpose()?,
        })
    }
}

/// Every item of the loaded pack, numbered from 1 with block items first.
#[derive(Debug, Default)]
pub struct ItemRegistry {
    /// Definition of item `i` at index `i - 1`.
    defs: Vec<ItemDef>,
    /// Item by id.
    names: HashMap<ResourceLocation, Item>,
    /// Final drops by state, including intentional conversions such as ore to raw metal.
    drops: Vec<Option<Item>>,
}

impl ItemRegistry {
    /// Registers a block item for every non-air block, posed by `poses`, then `generated`
    /// items by name. Extra species come last to preserve existing item numbers.
    ///
    /// # Errors
    /// The errors of `poses`, and [`ContentError::Item`] for a name already taken, a stack size outside `1..=64`, a
    /// `max_damage` on a stackable item, a tool with an unknown tag or a bad speed, a block
    /// dropping an unknown item, or more items than a `u16` numbers.
    pub fn build(
        blocks: &BlockRegistry,
        poses: impl BlockItemPoses,
        generated: impl IntoIterator<
            Item = (ResourceLocation, ItemDataFile, ItemModel),
        >,
    ) -> Result<Self, ContentError> {
        let mut registry = Self::default();
        let mut families = Vec::new();
        for kind in (1..=u16::MAX).take(blocks.block_count().saturating_sub(1))
        {
            let def = blocks.block(kind);
            let display = poses.poses(&def.name)?;
            // Preserve the block's numeric slot, but always persist the species by name.
            let (variant, name) = if let Some(sprites) = def.sprite_variants() {
                let first = sprites.first().ok_or_else(|| {
                    ContentError::item(&def.name, "empty sprite list")
                })?;
                families.push((kind, sprites, display));
                (Some(def.first_state), Self::sprite_name(&def.name, first)?)
            } else {
                (None, def.name.clone())
            };
            registry.push_block(
                blocks,
                BlockItem { kind, variant },
                name,
                display,
            )?;
        }
        let mut generated: Vec<_> = generated.into_iter().collect();
        generated.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, data, model) in generated {
            let tool = data
                .tool
                .as_ref()
                .map(|file| Tool::resolve(blocks, &name, file))
                .transpose()?;
            registry.push(name, &data, None, tool, model)?;
        }
        // Append only extra species. No biome names or transient block properties
        // enter the item name, so equal harvests share both their stack and cached model.
        for (kind, sprites, display) in families {
            let def = blocks.block(kind);
            for (offset, sprite) in (0..def.state_count).zip(sprites).skip(1) {
                let id = BlockId(def.first_state.0 + offset);
                let name = Self::sprite_name(&def.name, sprite)?;
                let block = BlockItem {
                    kind,
                    variant: Some(id),
                };
                registry.push_block(blocks, block, name, display)?;
            }
        }
        registry.register_snow_plants(blocks)?;
        // Variant items are appended after all ordinary IDs, so a rule may also
        // reference a block declared later (a natural log yields its bark block).
        registry.register_state_drops(blocks, &poses)?;
        registry.share_block_models();
        Ok(registry)
    }

    /// Issue a single snow item per seasonal plant, never one per atlas row or biome.
    fn register_snow_plants(
        &mut self,
        blocks: &BlockRegistry,
    ) -> Result<(), ContentError> {
        for index in 0..self.defs.len() {
            let Some(def) = self.defs.get(index) else {
                continue;
            };
            let Some(mut block) = def.block else { continue };
            let id = block.default_state(blocks);
            if !blocks
                .state(id)
                .plant
                .is_some_and(|plant| plant.snow.is_some())
            {
                continue;
            }
            let snow = blocks.harvest_state(id, || true);
            block.variant = Some(snow);
            let name = Self::sprite_name(&def.name, "snow")?;
            self.push_block(blocks, block, name, def.model.display)?;
        }
        Ok(())
    }

    /// Validate exact selectors once and issue only explicitly placeable variants.
    /// A canonical round trip rejects missing, extra and repeated property assignments.
    fn register_state_drops(
        &mut self,
        blocks: &BlockRegistry,
        poses: &impl BlockItemPoses,
    ) -> Result<(), ContentError> {
        let mut overrides = std::collections::BTreeMap::new();
        for kind in (1..=u16::MAX).take(blocks.block_count().saturating_sub(1))
        {
            let def = blocks.block(kind);
            for rule in &def.state_drops {
                let name = format!("{}[{}]", def.name, rule.when);
                let state = blocks
                    .state_by_name(&name)
                    .filter(|&id| blocks.state_name(id) == name)
                    .ok_or_else(|| {
                        ContentError::item(
                            &def.name,
                            format_args!("invalid exact drop selector {name}"),
                        )
                    })?;
                if overrides.insert(state, &rule.item).is_some() {
                    return Err(ContentError::item(
                        &def.name,
                        format_args!("duplicate drop selector {name}"),
                    ));
                }
                if rule.placeable {
                    let block = BlockItem {
                        kind,
                        variant: Some(state),
                    };
                    self.push_block(
                        blocks,
                        block,
                        rule.item.clone(),
                        poses.poses(&def.name)?,
                    )?;
                }
            }
        }
        self.resolve_drops(blocks)?;
        // Exact pre-break facts take precedence over species and block-wide conversions.
        for (state, name) in overrides {
            let item = self.by_name(name).ok_or_else(|| {
                ContentError::item(
                    &blocks.block_of(state).name,
                    format_args!("state drops unknown item {name}"),
                )
            })?;
            *self.drops.get_mut(usize::from(state.0)).ok_or_else(|| {
                ContentError::item(name, "drop state outside registry")
            })? = Some(item);
        }
        Ok(())
    }

    /// Name every sprite identically regardless of its order in the blockstate file.
    fn sprite_name(
        family: &ResourceLocation,
        species: &str,
    ) -> Result<ResourceLocation, ContentError> {
        let path =
            format!("{}/{}", family.path(), species.to_ascii_lowercase());
        ResourceLocation::new(family.namespace(), &path)
            .map_err(|err| ContentError::item(family, err))
    }

    /// Intern block models once at load time. The first material narrows the search;
    /// all colliding candidates remain available and equality includes every face and pose.
    fn share_block_models(&mut self) {
        let mut buckets: HashMap<_, Vec<(ItemModelId, Arc<ItemModel>)>> =
            HashMap::new();
        for def in self.defs.iter_mut().filter(|d| d.block.is_some()) {
            // A previous client pass may have interned an identical fallback
            // projection. Recompute IDs after installing the real volume faces.
            def.model_id = ItemModelId(def.item.id());
            let faces = &def.model.faces;
            let key =
                (faces.len(), faces.first().map(|f| (f.texture, f.paint)));
            let candidates = buckets.entry(key).or_default();
            if let Some((id, model)) =
                candidates.iter().find(|(_, other)| **other == *def.model)
            {
                def.model = Arc::clone(model);
                def.model_id = *id;
            } else {
                candidates.push((def.model_id, Arc::clone(&def.model)));
            }
        }
    }

    /// Replace legacy crossed projections only on clients, after atlas validation.
    /// Servers keep the same IDs and selection data without decoding any pixels.
    #[cfg(feature = "client")]
    pub(crate) fn install_plant_models(
        &mut self,
        blocks: &BlockRegistry,
        mut bake: impl FnMut(
            voxel_block::PlantModel,
        )
            -> Result<Vec<voxel_block::BakedFace>, ContentError>,
    ) -> Result<(), ContentError> {
        for def in &mut self.defs {
            let Some(plant) = def.block.and_then(|block| {
                blocks.state(block.default_state(blocks)).plant
            }) else {
                continue;
            };
            // Occupied voxel faces are opaque. Empty cells never reach the mesh or the shadow pass.
            let model = Arc::make_mut(&mut def.model);
            model.faces = bake(plant)?;
            model.layer = voxel_block::Layer::Opaque;
        }
        // Shared atlas aliases can have identical geometry but different hand transforms.
        self.share_block_models();
        Ok(())
    }

    /// Resolves names after every item is registered. Ordinary items cover a whole
    /// range of orientations and sprite items cover one state before exact overrides.
    fn resolve_drops(
        &mut self,
        blocks: &BlockRegistry,
    ) -> Result<(), ContentError> {
        let mut drops = vec![None; blocks.state_count()];
        for entry in &self.defs {
            let Some(block) = entry.block else { continue };
            let def = blocks.block(block.kind);
            let drop = match &def.drop {
                Some(name) => self.by_name(name).ok_or_else(|| {
                    ContentError::item(
                        &def.name,
                        format_args!("block data drops unknown item {name}"),
                    )
                })?,
                None => entry.item,
            };
            let first = usize::from(block.default_state(blocks).0);
            let count = if block.variant.is_some() {
                1
            } else {
                usize::from(def.state_count)
            };
            drops
                .get_mut(first..first + count)
                .ok_or_else(|| {
                    ContentError::item(&def.name, "states outside registry")
                })?
                .fill(Some(drop));
        }
        // All rotated furnishings and explicitly placed summer plants collapse to
        // their original species. Snow forms already have their own entry above.
        for index in 1..drops.len() {
            let id = BlockId(index as u16);
            let source = blocks.item_source(id);
            if source != id {
                let original =
                    drops.get(usize::from(source.0)).copied().flatten();
                if let Some(slot) = drops.get_mut(index) {
                    *slot = original;
                }
            }
        }
        self.drops = drops;
        Ok(())
    }

    /// Bakes the species' real faces once for icons, drops and both hands. Ordinary
    /// blocks keep the registry's presentation model, including connected fence rails.
    fn push_block(
        &mut self,
        blocks: &BlockRegistry,
        block: BlockItem,
        name: ResourceLocation,
        display: ItemDisplay,
    ) -> Result<(), ContentError> {
        // Furnace mouths and latches must be visible for both ordinary and decor models.
        let state = blocks.item_model_at(block.default_state(blocks));
        let mut faces = Vec::new();
        state.for_each_face_group(IVec3::ZERO, |group| {
            faces.extend_from_slice(group)
        });
        // Preview a still source at its exposed height. Keep the full top UVs
        // and crop only the dry part of the side walls.
        if let Some(fluid) = state.fluid {
            let height = fluid.height();
            for face in &mut faces {
                for (point, uv) in face.corners.iter_mut().zip(&mut face.uvs) {
                    point.y *= height;
                    if face.normal.y.abs() < 0.5 {
                        uv.y = 1.0 - point.y;
                    }
                }
                face.tile = None;
            }
        }
        let model = ItemModel::builder()
            .faces(faces)
            .layer(state.layer)
            .display(display)
            .build();
        self.push(name, &ItemDataFile::BLOCK, Some(block), None, model)
    }

    /// Appends the next item after checking its name, slot limit and wear limit.
    fn push(
        &mut self,
        name: ResourceLocation,
        data: &ItemDataFile,
        block: Option<BlockItem>,
        tool: Option<Tool>,
        model: ItemModel,
    ) -> Result<(), ContentError> {
        let max_stack_size = data.max_stack_size;
        if self.names.contains_key(&name) {
            return Err(ContentError::item(
                &name,
                "the name is already taken by a block or item",
            ));
        }
        if !(1..=ItemDataFile::FULL_STACK).contains(&max_stack_size) {
            return Err(ContentError::item(
                &name,
                format_args!(
                    "max_stack_size {max_stack_size} is outside 1..={}",
                    ItemDataFile::FULL_STACK
                ),
            ));
        }
        // Like vanilla, an item that wears out holds one per slot.
        if data.max_damage.is_some() && max_stack_size != 1 {
            return Err(ContentError::item(
                &name,
                format_args!(
                    "an item with max_damage cannot stack, but max_stack_size is {max_stack_size}"
                ),
            ));
        }
        let id = u16::try_from(self.defs.len() + 1).map_err(|err| {
            ContentError::item(&name, format_args!("too many items: {err}"))
        })?;
        let item =
            Item::new(id, max_stack_size).with_max_damage(data.max_damage);
        self.names.insert(name.clone(), item);
        self.defs.push(
            ItemDef::builder()
                .name(name)
                .item(item)
                .block(block)
                .model(Arc::new(model))
                .model_id(ItemModelId(id))
                .tool(tool)
                .build(),
        );
        Ok(())
    }

    /// Definition of `item`, or `None` for handles this registry did not issue.
    #[must_use]
    pub fn get(&self, item: Item) -> Option<&ItemDef> {
        let def = self.defs.get(usize::from(item.id()).checked_sub(1)?)?;
        (def.item == item).then_some(def)
    }

    /// Looks up the complete pre-break state so a shared block kind never loses its species.
    #[must_use]
    pub fn block_drop(&self, state: BlockId) -> Option<Item> {
        self.drops.get(usize::from(state.0)).copied().flatten()
    }

    /// The item that places `block`; `None` for air and unknown blocks.
    #[must_use]
    pub fn block_item(&self, block: u16) -> Option<Item> {
        let def = self.defs.get(usize::from(block).checked_sub(1)?)?;
        def.block
            .filter(|placement| placement.kind == block)
            .map(|_| def.item)
    }

    /// Resolves a numeric wire identifier to its registry-owned metadata.
    pub fn by_id(&self, id: u16) -> Option<Item> {
        self.defs
            .get(usize::from(id).checked_sub(1)?)
            .map(|def| def.item)
    }

    /// Item by name.
    #[must_use]
    pub fn by_name(&self, name: &ResourceLocation) -> Option<Item> {
        self.names.get(name).copied()
    }

    /// Every item in number order.
    pub fn iter(&self) -> impl Iterator<Item = &ItemDef> {
        self.defs.iter()
    }
}

/// How each block's item is held and shown.
pub trait BlockItemPoses {
    /// The display poses of block `name`'s item.
    ///
    /// # Errors
    /// [`ContentError::Item`] naming the block when its poses cannot be resolved.
    fn poses(
        &self,
        name: &ResourceLocation,
    ) -> Result<ItemDisplay, ContentError>;
}

impl BlockItemPoses for ItemDisplay {
    /// Every block item posed alike.
    fn poses(&self, _: &ResourceLocation) -> Result<ItemDisplay, ContentError> {
        Ok(*self)
    }
}

/// The pack's block item poses: a block's own `<ns>:item/<block>` model when it has one, as
/// a torch is held by its handle rather than like a cube, otherwise the shared `block/block`
/// pose.
pub(crate) struct BlockPoses<'a> {
    resolver: &'a ModelResolver<'a>,
    shared: ItemDisplay,
}

impl BlockItemPoses for BlockPoses<'_> {
    /// The block's own item model's display, or the shared pose.
    fn poses(
        &self,
        name: &ResourceLocation,
    ) -> Result<ItemDisplay, ContentError> {
        let id = ResourceLocation::new(
            name.namespace(),
            &format!("item/{}", name.path()),
        )
        .map_err(|err| ContentError::item(name, err))?;
        if !self.resolver.models.contains_key(&id) {
            return Ok(self.shared);
        }
        self.resolver
            .display(&id)
            .map_err(|err| ContentError::item(name, err))
    }
}

/// Resolves item models of the pack against its model files and texture array.
#[derive(TypedBuilder)]
pub(crate) struct ItemBaker<'a> {
    resolver: ModelResolver<'a>,
    table: &'a TextureTable,
    #[builder(default)]
    opaque: Option<&'a OpaqueTexels>,
}

impl ItemBaker<'_> {
    /// The poses of the pack's block items.
    ///
    /// # Errors
    /// The model chain errors of the shared `block/block` pose.
    pub(crate) fn block_poses(&self) -> Result<BlockPoses<'_>, ContentError> {
        Ok(BlockPoses {
            resolver: &self.resolver,
            shared: self.block_display()?,
        })
    }

    /// Bakes `<ns>:item/<name>` with its display poses: its elements when its chain defines
    /// any, otherwise its extruded `layer0` sprite.
    ///
    /// # Errors
    /// [`ContentError::Item`] naming the item when its model is missing or invalid, or a
    /// texture it uses is not loaded.
    pub(crate) fn model(
        &self,
        name: &ResourceLocation,
    ) -> Result<ItemModel, ContentError> {
        let id = ResourceLocation::new(
            name.namespace(),
            &format!("item/{}", name.path()),
        )
        .map_err(|err| ContentError::item(name, err))?;
        if !self.resolver.models.contains_key(&id) {
            return Err(ContentError::item(
                name,
                format_args!("missing model `{id}`"),
            ));
        }
        let (shape, display) = self
            .resolver
            .item(&id)
            .map_err(|err| ContentError::item(name, err))?;
        match shape {
            ItemShape::Sprite(layer) => self.extrude(name, &layer, display),
            ItemShape::Elements(resolved) => {
                let model = ItemElementBaker {
                    model: &id,
                    textures: self.table,
                }
                .bake(&resolved, display)
                .map_err(|err| ContentError::item(name, err))?;
                tracing::debug!(
                    "baked element model of item {} into {} faces",
                    name,
                    model.faces.len()
                );
                Ok(model)
            },
        }
    }

    /// Extrudes item `name`'s sprite `layer` into a slab one texel thick.
    ///
    /// # Errors
    /// [`ContentError::Item`] when the sprite is not a loaded texture.
    fn extrude(
        &self,
        name: &ResourceLocation,
        layer: &ResourceLocation,
        display: ItemDisplay,
    ) -> Result<ItemModel, ContentError> {
        let sprite = self.table.get(layer).ok_or_else(|| {
            ContentError::item(
                name,
                format_args!("texture `{layer}` not found"),
            )
        })?;
        let Some(opaque) = self.opaque else {
            // The headless registry retains the pose and sprite ID without extruding pixels.
            return Ok(ItemModel::builder()
                .faces(Vec::new())
                .layer(voxel_block::Layer::Cutout)
                .display(display)
                .sprite(Some(sprite))
                .build());
        };
        Ok(ItemModel::generated(
            sprite,
            opaque.edge(),
            |texel| opaque.texel(sprite.base_layer, texel),
            display,
        ))
    }

    /// Display poses of block items, from the pack's `block/block` model when it exists.
    ///
    /// # Errors
    /// The model chain errors of [`ModelResolver::display`].
    fn block_display(&self) -> Result<ItemDisplay, ContentError> {
        let Some(id) = self.resolver.models.keys().find(|id| {
            id.namespace() == ResourceLocation::DEFAULT_NAMESPACE
                && id.path() == "block/block"
        }) else {
            return Ok(ItemDisplay::default());
        };
        Ok(self.resolver.display(id)?)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::num::NonZeroU16;

    use voxel_block::{
        BlockDataFile, BlockRegistry, BlockStateFile, FromJson, ItemDataFile,
        ItemDisplay, ItemModel, ModelFile, ModelResolver, RegistryBuilder,
        ResourceLocation, TagFile, TextureRef, TextureTable, ToolFile,
    };
    use voxel_inventory::Item;

    use super::*;
    use crate::{ContentError, OpaqueTexels};

    /// Id from `text`.
    fn id(text: &str) -> ResourceLocation {
        text.parse().unwrap()
    }

    /// Two faceless blocks, `dirt` (index 1) and `stone` (index 2), with stone tagged
    /// `mineable/pickaxe` and dropping `stone_drop` if given.
    fn blocks(stone_drop: Option<&str>) -> BlockRegistry {
        let state = r#"{"variants":{"":{"model":"block/empty"}}}"#;
        let states: BTreeMap<_, _> = ["dirt", "stone"]
            .iter()
            .map(|n| (id(n), BlockStateFile::from_json(state).unwrap()))
            .collect();
        let data: BTreeMap<_, _> = ["dirt", "stone"]
            .iter()
            .map(|n| {
                let mut data = BlockDataFile::from_json(
                    r#"{"solid":true,"render_layer":"opaque"}"#,
                )
                .unwrap();
                if *n == "stone" {
                    data.drop = stone_drop.map(id);
                }
                (id(n), data)
            })
            .collect();
        let models = HashMap::from([(
            id("block/empty"),
            ModelFile::from_json(r#"{"elements":[]}"#).unwrap(),
        )]);
        RegistryBuilder::builder()
            .states(&states)
            .data(&data)
            .models(&models)
            .textures(&TextureTable::default())
            .tags(&BTreeMap::from([(
                id("mineable/pickaxe"),
                TagFile::from_json(r#"{"values":["horizon:stone"]}"#).unwrap(),
            )]))
            .build()
            .build()
            .unwrap()
    }

    /// An extruded single-texel item called `name` holding `max` per slot.
    fn extra(
        name: &str,
        max: u8,
    ) -> (ResourceLocation, ItemDataFile, ItemModel) {
        let model = ItemModel::generated(
            TextureRef { base_layer: 0 },
            16,
            |t| t.x == 0 && t.y == 0,
            ItemDisplay::default(),
        );
        (
            id(name),
            ItemDataFile {
                max_stack_size: max,
                tool: None,
                max_damage: None,
            },
            model,
        )
    }

    /// Block items keep their block's number and a full stack.
    #[test]
    fn block_items_share_block_numbers() {
        let blocks = blocks(None);
        let items =
            ItemRegistry::build(&blocks, ItemDisplay::default(), []).unwrap();
        let stone = blocks.block_by_name("stone").unwrap();
        let item = items.block_item(stone).unwrap();
        assert_eq!((item.id(), item.max_stack_size()), (stone, 64));
        // A stable base ID still identifies the same placeable block.
        assert_eq!(items.get(item).unwrap().block.unwrap().kind, stone);
        assert_eq!(items.get(item).unwrap().name, id("stone"));
        assert_eq!(items.block_item(0), None);
    }

    /// Packs without display poses fall back to the identity pose everywhere.
    #[test]
    fn block_only_registry_has_identity_display() {
        let items =
            ItemRegistry::build(&blocks(None), ItemDisplay::default(), [])
                .unwrap();
        assert_eq!(items.iter().count(), 2);
        assert!(
            items
                .iter()
                .all(|d| d.model.display == ItemDisplay::default())
        );
    }

    /// Items without blocks follow every block, ordered by name.
    #[test]
    fn generated_items_follow_blocks_in_name_order() {
        let items = ItemRegistry::build(
            &blocks(None),
            ItemDisplay::default(),
            [extra("zeta", 1), extra("alpha", 16)],
        )
        .unwrap();
        let alpha = items.by_name(&id("alpha")).unwrap();
        let zeta = items.by_name(&id("zeta")).unwrap();
        assert_eq!((alpha.id(), zeta.id()), (3, 4));
        assert_eq!((alpha.max_stack_size(), zeta.max_stack_size()), (16, 1));
        assert_eq!(items.get(zeta).unwrap().block, None);
    }

    /// An item that wears out carries its limit; a limit on a stackable item fails the load,
    /// as the vanilla game forbids damageable stacks.
    #[test]
    fn max_damage_needs_a_single_item_slot() {
        let blocks = blocks(None);
        let wearing = |max: u8| {
            let mut pick = extra("pick", max);
            pick.1.max_damage = NonZeroU16::new(131);
            ItemRegistry::build(&blocks, ItemDisplay::default(), [pick])
        };
        let items = wearing(1).unwrap();
        let pick = items.by_name(&id("pick")).unwrap();
        assert_eq!(pick.max_damage(), Some(131));
        let stone = items.by_name(&id("stone")).unwrap();
        assert_eq!(stone.max_damage(), None);
        let err = wearing(16).unwrap_err();
        assert!(
            matches!(&err, ContentError::Item { item, .. } if item.to_string() == "horizon:pick"),
            "{err}"
        );
    }

    /// A tool resolves its tags; an unknown tag or a speed that is not positive fails the
    /// load.
    #[test]
    fn tools_resolve_their_tag_and_reject_bad_data() {
        let blocks = blocks(None);
        let tool = |mineable: &str, speed: f64, incorrect: Option<&str>| {
            let mut pick = extra("pick", 1);
            pick.1.tool = Some(ToolFile {
                mineable: id(mineable),
                speed,
                incorrect_for_drops: incorrect.map(id),
            });
            ItemRegistry::build(&blocks, ItemDisplay::default(), [pick])
        };
        let items = tool("mineable/pickaxe", 4.0, None).unwrap();
        let pick = items.by_name(&id("pick")).unwrap();
        let def = items.get(pick).unwrap().tool.unwrap();
        assert_eq!(Some(def.blocks), blocks.tag(&id("mineable/pickaxe")));
        assert!((def.speed - 4.0).abs() < f64::EPSILON);
        assert_eq!(def.incorrect, None);
        let stone = blocks.block_by_name("stone").unwrap();
        assert!(blocks.has_tag(blocks.default_state(stone), def.blocks));
        let tiered =
            tool("mineable/pickaxe", 2.0, Some("mineable/pickaxe")).unwrap();
        let pick = tiered.by_name(&id("pick")).unwrap();
        assert_eq!(
            tiered.get(pick).unwrap().tool.unwrap().incorrect,
            blocks.tag(&id("mineable/pickaxe"))
        );
        for (mineable, speed, incorrect, reason) in [
            (
                "mineable/axe",
                4.0,
                None,
                "unknown block tag horizon:mineable/axe",
            ),
            (
                "mineable/pickaxe",
                4.0,
                Some("needs_stone_tool"),
                "unknown block tag horizon:needs_stone_tool",
            ),
            ("mineable/pickaxe", 0.0, None, "tool speed 0"),
            ("mineable/pickaxe", -1.0, None, "tool speed -1"),
        ] {
            let err = tool(mineable, speed, incorrect).unwrap_err();
            assert!(
                matches!(&err, ContentError::Item { item, .. } if item.to_string() == "horizon:pick")
                    && err.to_string().contains(reason),
                "{err}"
            );
        }
        let block = items.block_item(stone).unwrap();
        assert_eq!(items.get(block).unwrap().tool, None);
    }

    /// A block's drop resolves to an item registered after it; other blocks drop their own
    /// item and an unknown drop fails the load.
    #[test]
    fn block_drops_resolve_to_items() {
        let blocks = blocks(Some("pebble"));
        let items = ItemRegistry::build(
            &blocks,
            ItemDisplay::default(),
            [extra("pebble", 64)],
        )
        .unwrap();
        let [dirt, stone] =
            ["dirt", "stone"].map(|name| blocks.block_by_name(name).unwrap());
        // Resolve the actual mined states, including the explicit resource conversion.
        assert_eq!(
            items.block_drop(blocks.default_state(stone)),
            items.by_name(&id("pebble"))
        );
        assert_ne!(
            items.block_drop(blocks.default_state(stone)),
            items.block_item(stone)
        );
        assert_eq!(
            items.block_drop(blocks.default_state(dirt)),
            items.block_item(dirt)
        );
        assert_eq!(items.block_drop(voxel_block::BlockId::AIR), None);
        let err = ItemRegistry::build(&blocks, ItemDisplay::default(), [])
            .unwrap_err();
        assert!(
            matches!(&err, ContentError::Item { item, .. } if item.to_string() == "horizon:stone")
                && err
                    .to_string()
                    .contains("block data drops unknown item horizon:pebble"),
            "{err}"
        );
    }

    /// An item may not shadow the block item of the same name.
    #[test]
    fn item_named_like_a_block_is_an_error() {
        let err = ItemRegistry::build(
            &blocks(None),
            ItemDisplay::default(),
            [extra("stone", 1)],
        )
        .unwrap_err();
        assert!(
            matches!(&err, ContentError::Item { item, .. } if item.to_string() == "horizon:stone"),
            "{err}"
        );
    }

    /// Slots hold between 1 and 64 items.
    #[test]
    fn stack_size_outside_1_to_64_is_an_error() {
        for max in [0, 65] {
            let err = ItemRegistry::build(
                &blocks(None),
                ItemDisplay::default(),
                [extra("pick", max)],
            )
            .unwrap_err();
            assert!(
                matches!(&err, ContentError::Item { item, .. } if item.to_string() == "horizon:pick"),
                "{err}"
            );
        }
    }

    /// Handles from another pack or a corrupted slot do not resolve.
    #[test]
    fn unknown_item_ids_resolve_to_none() {
        let items =
            ItemRegistry::build(&blocks(None), ItemDisplay::default(), [])
                .unwrap();
        assert!(items.get(Item::new(999, 64)).is_none());
        assert!(items.get(Item::new(1, 1)).is_none());
        assert!(items.get(Item::new(0, 64)).is_none());
    }

    /// Model problems name the item whose model failed.
    #[test]
    fn item_model_errors_name_the_item() {
        let models = HashMap::from([(
            id("item/y"),
            ModelFile::from_json(
                r#"{"parent":"builtin/generated","textures":{"layer0":"item/missing"}}"#,
            )
            .unwrap(),
        )]);
        let table = TextureTable::default();
        let opaque = OpaqueTexels::default();
        let baker = ItemBaker::builder()
            .resolver(ModelResolver { models: &models })
            .table(&table)
            .opaque(Some(&opaque))
            .build();
        for (name, needle) in [("x", "horizon:x"), ("y", "horizon:y")] {
            let err = baker.model(&id(name)).unwrap_err().to_string();
            assert!(err.contains(needle), "{err}");
        }
        assert_eq!(baker.block_display().unwrap(), ItemDisplay::default());
    }

    /// A block item with a model `item/<block>` is held in that model's pose; other block
    /// items keep the shared block pose.
    #[test]
    fn block_item_models_override_the_block_pose() {
        let models = HashMap::from([(
            id("item/stone"),
            ModelFile::from_json(
                r#"{"display":{"thirdperson_righthand":{"scale":[0.5,0.5,0.5]}}}"#,
            )
            .unwrap(),
        )]);
        let (table, opaque) =
            (TextureTable::default(), OpaqueTexels::default());
        let baker = ItemBaker::builder()
            .resolver(ModelResolver { models: &models })
            .table(&table)
            .opaque(Some(&opaque))
            .build();
        let blocks = blocks(None);
        let items =
            ItemRegistry::build(&blocks, baker.block_poses().unwrap(), [])
                .unwrap();
        let hand = |name: &str| {
            let item = items.by_name(&id(name)).unwrap();
            items.get(item).unwrap().model.display.third_person.scale
        };
        assert_eq!(hand("stone"), bevy::math::Vec3::splat(0.5));
        assert_eq!(hand("dirt"), bevy::math::Vec3::ONE);
    }
}
