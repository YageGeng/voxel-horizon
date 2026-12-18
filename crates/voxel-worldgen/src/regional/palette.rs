//! Bind the project's installed material and sprite states once, outside generation loops.
use super::{groundcover::Groundcover, ruins::Ruins, trees::Species};
use crate::{OreConfig, Rock, WorldgenConfig, WorldgenError};
use typed_builder::TypedBuilder;
use voxel_block::{
    Aabb, BlockId, BlockRegistry, Face, Hardness, Layer, ResourceLocation,
    SupportType,
};

/// All naturally placed variants of one rock, in the pack's namespace.
#[derive(Clone, Copy, Default)]
pub(super) struct RockIds {
    pub raw: BlockId,
    pub gravel: BlockId,
    pub loose: BlockId,
}

/// Resolved states for one species. Frost and growth orientation are local states,
/// whereas a different species always has its own block and inventory identity.
#[derive(Clone, Copy)]
pub(super) struct Timber {
    pub log: BlockId,
    pub leaves: BlockId,
    pub frost: BlockId,
}

/// Indexed like Rock::ALL. A draw must still respect its own window's hosts.
#[derive(Clone, Copy)]
pub(super) struct Deposit {
    pub states: [Option<BlockId>; 9],
    pub nugget: Option<BlockId>,
}

/// Clue eligibility follows the actual top state, even when a pack omits a cover layer.
#[derive(Clone, Copy)]
pub(super) enum IndicatorSupport {
    Blocked,
    LooseOnly,
    Both,
}

#[derive(TypedBuilder)]
pub(super) struct Palette {
    pub rock: BlockId,
    /// Only single-stone packs omit the indexed regional materials.
    #[builder(default)]
    pub rocks: Option<[RockIds; 9]>,
    /// Expanded once per pack for constant-time lookup at any signed world height.
    pub strata: Box<[BlockId]>,
    pub earth: BlockId,
    pub grass: BlockId,
    pub sand: BlockId,
    pub snow: BlockId,
    pub ice: BlockId,
    pub water: BlockId,
    trees: [Timber; Species::ALL.len()],
    pub(super) logs: [BlockId; Species::ALL.len()],
    /// Custom woodland models may lack a sturdy underside even on a natural log.
    pub canopy_holders: Box<[BlockId]>,
    pub ores: Vec<Deposit>,
    /// Wildlife uses the installed state, independently of which clues can land on it.
    pub(super) natural_ground: Box<[bool]>,
    /// Resolve material eligibility and sturdy faces once, outside the landing loop.
    pub(super) indicator_support: Box<[IndicatorSupport]>,
    pub plants: Groundcover,
    /// Keep optional palettes free of building-material dependencies.
    #[builder(default)]
    pub ruins: Option<Ruins>,
    /// Canopy decorations retain their individual support rules and item identities.
    pub liana: BlockId,
    pub ensnaring_vines: BlockId,
    pub jungle_leaves: BlockId,
    pub beehive: BlockId,
    pub cactus: BlockId,
    pub dead_bush: BlockId,
    pub mushroom: BlockId,
    pub wet: [BlockId; 2],
    pub beach: [BlockId; 2],
    pub reef: [BlockId; 4],
}

impl std::ops::Index<Rock> for Palette {
    type Output = RockIds;

    /// A sampled rock always refers to a complete, prevalidated regional palette.
    fn index(&self, rock: Rock) -> &Self::Output {
        self.rocks
            .as_ref()
            .and_then(|rocks| rocks.get(rock as usize))
            .expect("bound regional rock")
    }
}

impl std::ops::Index<Species> for Palette {
    type Output = Timber;

    /// Every variant is generated in lockstep with its bound material slot.
    fn index(&self, species: Species) -> &Self::Output {
        self.trees
            .get(species as usize)
            .expect("bound tree species")
    }
}

impl OreConfig {
    /// Name every affected host and window when the fault belongs to a shared block role.
    fn host_context(&self) -> String {
        self.windows
            .iter()
            .enumerate()
            .map(|(i, window)| {
                let hosts = window
                    .hosts
                    .iter()
                    .map(|rock| format!("host={}", rock.key()))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("windows[{i}].hosts ({}): {hosts}", window.key)
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Borrow the pack and registry only while resolving the terrain palette.
struct Materials<'a> {
    config: &'a WorldgenConfig,
    blocks: &'a BlockRegistry,
    sprites: Option<(BlockId, &'a [String])>,
}

impl<'a> Materials<'a> {
    /// Locate the shared sprite property once for all decoration groups.
    fn new(
        config: &'a WorldgenConfig,
        blocks: &'a BlockRegistry,
    ) -> Result<Self, WorldgenError> {
        // Packs without ecological decorations do not require any sprite IDs.
        let flora = config
            .blocks
            .flora
            .as_ref()
            .map(|name| {
                blocks
                    .block_by_id(name)
                    .map(|id| blocks.block(id))
                    .ok_or_else(|| Self::missing(&name.to_string()))
            })
            .transpose()?;
        // Bind the shared sprite property once. Every named group below resolves through it.
        let sprites = match flora {
            None => None,
            Some(definition) => {
                // Bind the same ordered species that the item registry uses for harvests.
                let variants = definition
                    .sprite_variants()
                    .ok_or_else(|| Self::missing("source_sprite"))?;
                Some((definition.first_state, variants))
            },
        };
        Ok(Self {
            config,
            blocks,
            sprites,
        })
    }

    /// Include the pack role or registry name in every missing-material error.
    fn missing(name: &str) -> WorldgenError {
        WorldgenError::InvalidSettings {
            details: format!("missing regional terrain material {name}"),
        }
    }

    /// Resolve an installed block to its default state.
    fn role(&self, name: &ResourceLocation) -> Result<BlockId, WorldgenError> {
        self.blocks
            .block_by_id(name)
            .map(|kind| self.blocks.default_state(kind))
            .ok_or_else(|| Self::missing(&name.to_string()))
    }

    /// Check baked state geometry separately from block-wide mining properties. The
    /// default host's collision says nothing about another host's model or pick boxes.
    fn geological_state(
        &self,
        id: BlockId,
        loose: bool,
    ) -> Result<BlockId, &'static str> {
        let state = self.blocks.state(id);
        if state.fluid.is_some() {
            return Err("fluid must be absent");
        }
        if loose {
            let block = self.blocks.block_of(id);
            if state.solid || !state.collision.is_empty() {
                return Err("solid must be false with empty collision");
            }
            if state.selection.is_empty() {
                return Err("selectable must provide a nonempty selection");
            }
            if state.layer != Layer::Cutout {
                return Err("render_layer must be cutout");
            }
            // These are the same runtime queries used by support loss and placement.
            if self.blocks.support(id) != Some((Face::Down, SupportType::Full))
            {
                return Err(
                    "behaviors.needs_support must require a full face below",
                );
            }
            if self.blocks.waterloggable(id) {
                return Err("behaviors.waterloggable must be false");
            }
            if block.hardness != Hardness::ZERO {
                return Err("hardness must be zero for instant harvesting");
            }
            if block.requires_tool {
                return Err("requires_tool must be false for hand harvesting");
            }
        } else {
            if !state.solid || state.collision != [Aabb::FULL] {
                return Err("solid must be true with full cube collision");
            }
            if state.selection != [Aabb::FULL] {
                return Err("selectable must provide a full cube selection");
            }
            if state.layer != Layer::Opaque {
                return Err("render_layer must be opaque");
            }
        }
        Ok(id)
    }

    /// Bind natural states and validate every installed variant in their rock family.
    fn rocks(&self) -> Result<Option<[RockIds; 9]>, WorldgenError> {
        let Some(geology) = &self.config.geology else {
            return Ok(None);
        };
        let material = |path: String| {
            // Construct the two parts separately so a colon cannot change the namespace.
            ResourceLocation::new(&geology.namespace, &path).map_err(|err| {
                WorldgenError::InvalidSettings {
                    details: format!("geology.namespace: {err}"),
                }
            })
        };
        let bind = |name: ResourceLocation, loose: bool| {
            let base = self.role(&name)?;
            let block = self.blocks.block_of(base);
            for offset in 0..block.state_count {
                let id = BlockId(block.first_state.0 + offset);
                self.geological_state(id, loose).map_err(|reason| {
                    WorldgenError::InvalidSettings {
                        details: format!(
                            "geology material {}: {reason}",
                            self.blocks.state_name(id)
                        ),
                    }
                })?;
            }
            Ok::<_, WorldgenError>(base)
        };
        let mut rocks = [RockIds::default(); 9];
        for (rock, slot) in Rock::ALL.into_iter().zip(&mut rocks) {
            let key = rock.key();
            *slot = RockIds {
                raw: bind(material(format!("{key}_raw"))?, false)?,
                gravel: bind(material(format!("{key}_gravel"))?, false)?,
                loose: bind(material(format!("loose_{key}"))?, true)?,
            };
            // Crafted variants are not terrain inputs. Check them when installed
            // without requiring a custom terrain-only pack to supply building blocks.
            for suffix in ["cobble", "bricks"] {
                let name = material(format!("{key}_{suffix}"))?;
                if self.blocks.block_by_id(&name).is_some() {
                    bind(name, false)?;
                }
            }
        }
        Ok(Some(rocks))
    }

    /// Resolve the same sprite offset used by the harvesting rules.
    fn plant(&self, name: &str) -> Result<BlockId, WorldgenError> {
        let Some((base, variants)) = self.sprites else {
            return Ok(BlockId::AIR);
        };
        let index = variants
            .iter()
            .position(|s| s == name)
            .ok_or_else(|| Self::missing(name))?;
        Ok(BlockId(base.0 + index as u16))
    }

    /// Older packs may omit a hanging model or still place its hive on the floor.
    /// Skip that decoration unless its registry rules can sustain the generated run.
    fn hanging(&self, name: &str, chain: bool) -> BlockId {
        if let Ok(id) = self.plant(name)
            && self.blocks.support(id) == Some((Face::Up, SupportType::Full))
            && (!chain || self.blocks.is_supported(id, |_| Some(id)))
        {
            return id;
        }
        BlockId::AIR
    }

    /// Preserve pack order for fixed groups outside the habitat trials.
    fn plants<const N: usize>(
        &self,
        names: [&str; N],
    ) -> Result<[BlockId; N], WorldgenError> {
        let mut states = [BlockId::AIR; N];
        for (name, state) in names.into_iter().zip(&mut states) {
            *state = self.plant(name)?;
        }
        Ok(states)
    }

    /// Expand the validated canyon sequence into one state per vertical layer.
    fn strata(&self) -> Result<Box<[BlockId]>, WorldgenError> {
        // A sequence never needs more layers than the entire supported world height.
        let mut strata = Vec::new();
        for band in &self.config.blocks.strata {
            let count = usize::from(band.thickness.get());
            if strata.len() + count
                > voxel_chunk::SkyScan::LAYERS
                    * voxel_chunk::Chunk::SIZE as usize
            {
                return Err(WorldgenError::InvalidSettings {
                    details: "strata exceed the world height".into(),
                });
            }
            let id = self.role(&band.block)?;
            if !self.blocks.state(id).solid {
                return Err(WorldgenError::InvalidSettings {
                    details: format!("stratum {} must be solid", band.block),
                });
            }
            strata.extend(std::iter::repeat_n(id, count));
        }
        Ok(strata.into_boxed_slice())
    }

    /// Require a distinct log and leaves for every enabled species.
    fn woodland(&self) -> Result<[Timber; Species::ALL.len()], WorldgenError> {
        let roles = &self.config.blocks;
        // Treeless packs need no wood at all. Never silently use a default
        // species when a tree-bearing pack omits or aliases one of its roles.
        let mut trees = [Timber {
            log: BlockId::AIR,
            leaves: BlockId::AIR,
            frost: BlockId::AIR,
        }; Species::ALL.len()];
        if self.config.tree_chance > 0. || !roles.woodland.is_empty() {
            if let Some(extra) = roles.woodland.keys().find(|key| {
                !Species::ALL.iter().any(|s| s.name() == key.as_str())
            }) {
                return Err(WorldgenError::InvalidSettings {
                    details: format!("unknown tree species {extra}"),
                });
            }
            let mut assigned = std::collections::BTreeSet::new();
            for (&species, timber) in Species::ALL.iter().zip(&mut trees) {
                let name = species.name();
                let pair = roles.woodland.get(name).ok_or_else(|| {
                    Self::missing(&format!("blocks.woodland.{name}"))
                })?;
                for material in [&pair.log, &pair.leaves] {
                    if !assigned.insert(material) {
                        return Err(WorldgenError::InvalidSettings {
                            details: format!(
                                "tree species {name} reuses material {material}"
                            ),
                        });
                    }
                }
                let log = self.role(&pair.log)?;
                let leaves = self.role(&pair.leaves)?;
                if log == BlockId::AIR || leaves == BlockId::AIR {
                    return Err(WorldgenError::InvalidSettings {
                        details: format!(
                            "tree species {name} requires a trunk and leaves"
                        ),
                    });
                }
                *timber = Timber {
                    log: self
                        .blocks
                        .with_property(log, "axis", "natural")
                        .unwrap_or(log),
                    leaves,
                    frost: self
                        .blocks
                        .with_property(leaves, "frosted", "true")
                        .unwrap_or(leaves),
                };
            }
        }
        Ok(trees)
    }

    /// Resolve every distinct host once and reject any states outside the requested union.
    fn ore_states(
        &self,
        ore: &OreConfig,
    ) -> Result<[Option<BlockId>; 9], String> {
        let Ok(base) = self.role(&ore.block) else {
            return Err(format!(
                "block is not registered ({})",
                ore.host_context()
            ));
        };
        let block = self.blocks.block_of(base);
        let values = match block.properties.as_slice() {
            [(key, values)] if key == "host" => values,
            _ => {
                return Err(format!(
                    "block must have only the host property ({})",
                    ore.host_context()
                ));
            },
        };
        let mut states = [None; 9];
        for (i, window) in ore.windows.iter().enumerate() {
            for &rock in &window.hosts {
                let slot =
                    states.get_mut(rock as usize).expect("valid rock index");
                if slot.is_some() {
                    continue;
                }
                let bad_host = |reason: &str| {
                    format!(
                        "windows[{i}].hosts ({}): host={} {reason}",
                        window.key,
                        rock.key()
                    )
                };
                let id = self
                    .blocks
                    .with_property(base, "host", rock.key())
                    .ok_or_else(|| bad_host("is not a registered state"))?;
                *slot =
                    Some(self.geological_state(id, false).map_err(bad_host)?);
            }
        }
        // Every requested host exists. Equal cardinality also rules out
        // extra values, duplicate values and sparse placement forms.
        let bound = states.iter().flatten().count();
        if values.len() != bound || usize::from(block.state_count) != bound {
            return Err(format!(
                "{} must cover exactly the host states {values:?}",
                ore.host_context()
            ));
        }
        Ok(states)
    }

    /// Keep each deposit and its optional clue paired with the corresponding pack record.
    fn ores(&self) -> Result<Vec<Deposit>, WorldgenError> {
        let mut deposits = Vec::with_capacity(self.config.ores.len());
        for (index, ore) in self.config.ores.iter().enumerate() {
            let invalid = |reason: &str| WorldgenError::InvalidSettings {
                details: format!("ores[{index}].{reason} ({})", ore.block),
            };
            let states =
                self.ore_states(ore).map_err(|reason| invalid(&reason))?;
            let nugget = if let Some(name) = &ore.nugget {
                // A shared clue affects every host in every window, including non-default hosts.
                let bad_clue = |reason: &str| {
                    invalid(&format!(
                        "nugget {name}: {reason} ({})",
                        ore.host_context()
                    ))
                };
                let Ok(id) = self.role(name) else {
                    return Err(bad_clue("block is not registered"));
                };
                let clue = self.blocks.block_of(id);
                if !clue.properties.is_empty() || clue.state_count != 1 {
                    return Err(bad_clue("must have one unqualified state"));
                }
                Some(self.geological_state(id, true).map_err(bad_clue)?)
            } else {
                None
            };
            deposits.push(Deposit { states, nugget });
        }
        Ok(deposits)
    }

    /// Expand the original block roles and the world's bound geological states for wildlife.
    fn natural_ground(
        &self,
        roles: [BlockId; 4],
        rocks: Option<&[RockIds; 9]>,
        ores: &[Deposit],
    ) -> Box<[bool]> {
        // The old name check admitted every variant of each role. Keep that behavior
        // without treating other registered rocks or disabled ores as native terrain.
        let variants = roles.into_iter().flat_map(|id| {
            let block = self.blocks.block_of(id);
            (0..block.state_count)
                .map(move |i| BlockId(block.first_state.0 + i))
        });
        let stone = rocks.into_iter().flatten().flat_map(|r| [r.raw, r.gravel]);
        let hosts = ores
            .iter()
            .flat_map(|ore| ore.states.iter().flatten().copied());
        let mut ground = vec![false; self.blocks.state_count()];
        for id in variants.chain(stone).chain(hosts) {
            // A custom role must not let a non-colliding clue become a floor.
            *ground
                .get_mut(usize::from(id.0))
                .expect("bound ground state") =
                !self.blocks.state(id).collision.is_empty();
        }
        ground.into_boxed_slice()
    }
}

impl TryFrom<(&WorldgenConfig, &BlockRegistry)> for Palette {
    type Error = WorldgenError;

    /// Fail pack loading before workers can observe incomplete material bindings.
    fn try_from(
        (config, blocks): (&WorldgenConfig, &BlockRegistry),
    ) -> Result<Self, Self::Error> {
        let bind = Materials::new(config, blocks)?;
        let roles = &config.blocks;
        let strata = bind.strata()?;
        let water = match &roles.water {
            Some(name) => bind.role(name)?,
            None if config.sea_level.is_some() => {
                return Err(WorldgenError::MissingWaterBlock);
            },
            None => BlockId::AIR,
        };
        let trees = bind.woodland()?;
        // Only unfrosted sites can carry the ceiling sprites below.
        let canopy_holders = trees
            .iter()
            .flat_map(|tree| [tree.log, tree.leaves])
            .filter(|&id| {
                blocks
                    .state(id)
                    .is_face_sturdy(Face::Down, SupportType::Full)
            })
            .collect();
        let mut logs = trees.map(|tree| tree.log);
        logs.sort_unstable();
        let plants = Groundcover::bind(config.seed, |name| bind.plant(name))?;
        let [dead_bush, cactus, mushroom] =
            bind.plants(["DeadBush", "ShortCactus", "GlowMushroom"])?;
        // A canyon without strata exposes raw rock. Classify the bound state
        // instead of assuming that every column in a landform has the same cover.
        let rocks = bind.rocks()?;
        let earth = bind.role(&roles.dirt)?;
        let grass = bind.role(&roles.grass)?;
        let sand = bind.role(&roles.sand)?;
        let indicator_support = if let Some(rocks) = &rocks {
            // Resolve natural soils by identity. A cover role can point at
            // other materials without granting them nugget support everywhere.
            let soils = [
                "horizon:veloren_grass",
                "horizon:veloren_earth",
                "horizon:veloren_sand",
            ]
            .map(|name| blocks.state_by_name(name));
            // Cover roles can bind ore directly, including minerals absent from
            // this pack's vein list. Only the two legacy ores lack a host property.
            let legacy_ores = ["horizon:coal_ore", "horizon:iron_ore"]
                .map(|name| blocks.block_by_name(name));
            (0..blocks.state_count())
                .map(|i| {
                    let id = BlockId(i as u16);
                    let state = blocks.state(id);
                    if state.fluid.is_some()
                        || !state.is_face_sturdy(Face::Up, SupportType::Full)
                        || blocks.property(id, "host").is_some()
                        || legacy_ores.contains(&Some(state.block))
                    {
                        IndicatorSupport::Blocked
                    } else if soils.contains(&Some(id))
                        || rocks.iter().any(|rock| rock.raw == id)
                    {
                        IndicatorSupport::Both
                    } else {
                        IndicatorSupport::LooseOnly
                    }
                })
                .collect()
        } else {
            Box::default()
        };
        // Reuse the same ore bindings for habitat lookups and for vein generation.
        let rock = bind.role(&roles.stone)?;
        let ores = bind.ores()?;
        let natural_ground = bind.natural_ground(
            [grass, earth, sand, rock],
            rocks.as_ref(),
            &ores,
        );
        Ok(Self::builder()
            .rock(rock)
            // Reuse the exact states that determined clue eligibility above.
            .rocks(rocks)
            .strata(strata)
            .earth(earth)
            .grass(grass)
            .sand(sand)
            .snow(bind.role(&roles.snow)?)
            .ice(bind.role(roles.ice.as_ref().unwrap_or(&roles.snow))?)
            .water(water)
            .trees(trees)
            .logs(logs)
            .canopy_holders(canopy_holders)
            .ores(ores)
            .natural_ground(natural_ground)
            .indicator_support(indicator_support)
            .plants(plants)
            // Compile both orientations and all support rules before workers start.
            .ruins(
                config.ruins.as_ref().map(|plans| Ruins::try_from((plans, blocks))).transpose()?,
            )
            .liana(bind.hanging("Liana", true))
            .ensnaring_vines(bind.hanging("EnsnaringVines", false))
            .jungle_leaves(bind.hanging("CeilingJungleLeafyPlant", false))
            .beehive(bind.hanging("Beehive", false))
            .wet(bind.plants(["SporeReed", "LushMushroom"])?)
            .beach(bind.plants(["Seashells", "Coconut"])?)
            .reef(bind.plants([
                "StonyCoral",
                "SoftCoral",
                "MermaidsFan",
                "SeaAnemone",
            ])?)
            .cactus(cactus)
            .dead_bush(dead_bush)
            .mushroom(mushroom)
            .build())
    }
}

impl Palette {
    /// Only native dry plant rolls may yield to a nugget. Shells, coconuts,
    /// fungi and aquatic sprites share the flora block but are not land plants.
    pub(super) fn dry_plant(&self, state: BlockId) -> bool {
        let [spore_reed, _] = self.wet;
        state != BlockId::AIR
            && (self.plants.land_states().any(|id| id == state)
                || [self.dead_bush, self.cactus, spore_reed].contains(&state))
    }

    /// Only actual voxel states need connection scans. Submerged plants are overlays on water.
    pub(super) fn connecting(&self, registry: &BlockRegistry) -> Vec<BlockId> {
        let mut connecting = [
            self.grass,
            self.sand,
            self.rock,
            self.snow,
            self.ice,
            self.earth,
            self.water,
            self.mushroom,
            self.cactus,
        ]
        .into_iter()
        // Custom rock families can opt into connection rules just like ordinary soil.
        .chain(self.rocks.iter().flatten().flat_map(|r| [r.raw, r.gravel, r.loose]))
        .chain(self.trees.iter().flat_map(|b| [b.log, b.leaves, b.frost]))
        // Any bound host variant or clue can carry a custom pack's connection rules.
        .chain(self.ores.iter().flat_map(|ore| {
            ore.states.into_iter().flatten().chain(ore.nugget)
        }))
        .chain(self.strata.iter().copied())
        .chain(self.plants.land_states())
        .chain([
            self.liana,
            self.ensnaring_vines,
            self.jungle_leaves,
            self.beehive,
        ])
        .chain(self.beach)
        .chain(self.wet)
        .chain([self.dead_bush])
        .filter(|&id| registry.has_connections(id))
        .collect::<Vec<_>>();
        connecting.sort_unstable_by_key(|id| id.0);
        connecting.dedup();
        connecting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, HashMap};
    use std::path::Path;
    use voxel_assets::ContentRules;
    use voxel_block::{
        BlockDataFile, BlockStateFile, FromJson, ModelFile, RegistryBuilder,
    };

    /// Each deposit follows its mineral through reordering and leaves every unrelated host empty.
    #[test]
    fn ore_config_binds_all_states_by_name() {
        let pack = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let mut config: WorldgenConfig =
            serde_json::from_str(&pack.worldgen.0).unwrap();
        config.ores.reverse();
        let blocks = pack.blocks.0.as_ref();
        let palette = Palette::try_from((&config, blocks)).unwrap();
        assert_eq!(palette.ores.len(), config.ores.len());
        for (ore, deposit) in config.ores.iter().zip(&palette.ores) {
            for (rock, state) in Rock::ALL.into_iter().zip(deposit.states) {
                let expected =
                    ore.windows.iter().any(|w| w.hosts.contains(&rock));
                assert_eq!(state.is_some(), expected, "{} {rock:?}", ore.block);
                if let Some(id) = state {
                    assert_eq!(blocks.block_of(id).name, ore.block);
                    assert_eq!(blocks.property(id, "host"), Some(rock.key()));
                }
            }
            assert_eq!(
                deposit.nugget.map(|id| &blocks.block_of(id).name),
                ore.nugget.as_ref()
            );
        }
    }

    /// Bake faults in the non-default host and the loose model to exercise the actual binder.
    #[test]
    fn ore_config_rejects_unusable_states() {
        let mut config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        config
            .ores
            .retain(|ore| ore.block.path() == "ore_malachite");
        config.blocks.flora = None;
        let ore = &config.ores[0];
        let nugget = ore.nugget.as_ref().unwrap();
        let models: HashMap<_, ModelFile> = [("cube", 16), ("slab", 8)]
            .into_iter()
            .map(|(key, height)| {
                let model = serde_json::json!({
                    "elements": [{
                        "from": [0, 0, 0], "to": [16, height, 16], "faces": {}
                    }]
                });
                let id = format!("block/{key}").parse().unwrap();
                (id, serde_json::from_value(model).unwrap())
            })
            .collect();
        let cube = BlockStateFile::from_json(
            r#"{"variants":{"":{"model":"block/cube"}}}"#,
        )
        .unwrap();
        // Only the second host has a bad collision box.
        let slab = BlockStateFile::from_json(
            r#"{"variants":{
                "host=limestone":{"model":"block/cube"},
                "host=marble":{"model":"block/slab"}
            }}"#,
        )
        .unwrap();
        for fault in [
            "extra property",
            "extra host",
            "duplicate host",
            "missing host",
            "non-solid",
            "slab",
            "solid nugget",
            "unselectable nugget",
            "extra nugget state",
            "missing nugget",
        ] {
            let mut mineral = serde_json::json!({
                "solid": true, "render_layer":"opaque",
                "properties":{"host":["limestone","marble"]}
            });
            let mut clue = serde_json::json!({
                // Keep the base clue valid so every negative case exercises its own field.
                "solid": false, "selectable": true, "render_layer":"cutout",
                "hardness": 0, "behaviors": {"needs_support": true}
            });
            match fault {
                "extra property" => {
                    mineral["properties"]["axis"] = serde_json::json!(["y"])
                },
                "extra host" => {
                    mineral["properties"]["host"] =
                        serde_json::json!(["limestone", "marble", "granite"])
                },
                "duplicate host" => {
                    mineral["properties"]["host"] =
                        serde_json::json!(["limestone", "marble", "marble"])
                },
                "missing host" => {
                    mineral["properties"]["host"] =
                        serde_json::json!(["limestone"])
                },
                "non-solid" => mineral["solid"] = false.into(),
                "solid nugget" => clue["solid"] = true.into(),
                "unselectable nugget" => clue["selectable"] = false.into(),
                "extra nugget state" => {
                    clue["properties"] = serde_json::json!({"axis":["x","y"]})
                },
                _ => {},
            }
            let mut states = BTreeMap::from([
                (
                    ore.block.clone(),
                    if fault == "slab" {
                        slab.clone()
                    } else {
                        cube.clone()
                    },
                ),
                (nugget.clone(), cube.clone()),
            ]);
            let mut data = BTreeMap::from([
                (
                    ore.block.clone(),
                    serde_json::from_value::<BlockDataFile>(mineral).unwrap(),
                ),
                (
                    nugget.clone(),
                    serde_json::from_value::<BlockDataFile>(clue).unwrap(),
                ),
            ]);
            if fault == "missing nugget" {
                states.remove(nugget);
                data.remove(nugget);
            }
            let blocks = RegistryBuilder::builder()
                .states(&states)
                .data(&data)
                .models(&models)
                .textures(&Default::default())
                .tags(&Default::default())
                .build()
                .build()
                .expect(fault);
            let err = Materials::new(&config, &blocks)
                .unwrap()
                .ores()
                .err()
                .expect(fault)
                .to_string();
            if fault == "slab" {
                // The default host is a good full cube. Only the second model is a slab.
                for label in
                    ["windows[0]", "normal", "host=marble", "collision"]
                {
                    assert!(err.contains(label), "{fault}: {err}");
                }
            }
            let expected = if fault.contains("nugget") {
                "nugget"
            } else {
                "host"
            };
            assert!(
                err.contains(expected)
                    && err.contains("ore_malachite")
                    && err.contains("ores[0]"),
                "{fault}: {err}"
            );
        }
    }

    /// Mutate one field of the shipped rock and limonite data before baking actual states.
    #[test]
    fn geology_rejects_unusable_rock_and_limonite_roles() {
        let mut config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        config.ores.retain(|ore| ore.block.path() == "ore_limonite");
        config.blocks.flora = None;
        let models = HashMap::from([(
            "block/cube".parse().unwrap(),
            ModelFile::from_json(
                r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{}}]}"#,
            )
            .unwrap(),
        )]);
        let cube = BlockStateFile::from_json(
            r#"{"variants":{"":{"model":"block/cube"}}}"#,
        )
        .unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/content/data/horizon/block");
        let mut data = BTreeMap::new();
        let mut states = BTreeMap::new();
        for name in Rock::ALL
            .into_iter()
            .flat_map(|rock| {
                let key = rock.key();
                [
                    format!("{key}_raw"),
                    format!("{key}_cobble"),
                    format!("{key}_bricks"),
                    format!("{key}_gravel"),
                    format!("loose_{key}"),
                ]
            })
            .chain(["ore_limonite".into(), "ground_limonite_nugget".into()])
        {
            let id: ResourceLocation = name.parse().unwrap();
            let bytes =
                std::fs::read(root.join(format!("{name}.json"))).unwrap();
            data.insert(
                id.clone(),
                serde_json::from_slice::<BlockDataFile>(&bytes).unwrap(),
            );
            states.insert(id, cube.clone());
        }
        let check = |data: &BTreeMap<ResourceLocation, BlockDataFile>| {
            // Waterlogging is only legal for a supported plant volume. Supply one
            // real atlas row so this negative case reaches the geological binder.
            let mut states = states.clone();
            for (id, data) in data {
                if data.behaviors.as_ref().is_some_and(|b| b.waterloggable) {
                    states.get_mut(id).unwrap().plants.insert(
                        String::new(),
                        serde_json::from_str(
                            r#"{"normal":{"first":0,"count":1,"wind":0}}"#,
                        )
                        .unwrap(),
                    );
                }
            }
            let blocks = RegistryBuilder::builder()
                .plant_shapes(&[[1, 0, 1, 10, 8, 10]])
                .data(data)
                .states(&states)
                .models(&models)
                .textures(&Default::default())
                .tags(&Default::default())
                .build()
                .build()
                .unwrap();
            let bind = Materials::new(&config, &blocks)?;
            bind.rocks()?;
            bind.ores()
        };
        check(&data).expect("unmodified geological roles");
        let mut accepted = Vec::new();
        for (name, field) in [
            ("ore_limonite", "selectable"),
            ("ore_limonite", "render_layer"),
            ("limestone_raw", "selectable"),
            ("granite_cobble", "selectable"),
            ("basalt_bricks", "render_layer"),
            ("shale_gravel", "selectable"),
            ("loose_shale", "selectable"),
            ("loose_shale", "hardness"),
            ("loose_shale", "needs_support"),
            ("loose_shale", "requires_tool"),
            ("loose_shale", "waterloggable"),
            ("ground_limonite_nugget", "needs_support"),
            ("ground_limonite_nugget", "hardness"),
            ("ground_limonite_nugget", "requires_tool"),
            ("ground_limonite_nugget", "waterloggable"),
            ("ground_limonite_nugget", "render_layer"),
        ] {
            let mut variant = data.clone();
            let block = variant
                .get_mut(&name.parse::<ResourceLocation>().unwrap())
                .unwrap();
            match field {
                "selectable" => block.selectable = false,
                "needs_support" => block.behaviors = None,
                "waterloggable" => {
                    block.behaviors.as_mut().unwrap().waterloggable = true
                },
                "requires_tool" => block.requires_tool = true,
                "render_layer" if block.solid => {
                    block.render_layer = Layer::Cutout
                },
                "render_layer" => block.render_layer = Layer::Opaque,
                _ => block.hardness = Hardness::try_from(4.).unwrap(),
            }
            let Err(error) = check(&variant) else {
                accepted.push((name, field));
                continue;
            };
            let error = error.to_string();
            assert!(
                error.contains(name) && error.contains(field),
                "{name} {field}: {error}"
            );
            if name.contains("limonite") {
                for label in [
                    "ore_limonite",
                    "ores[0]",
                    "windows[0]",
                    "normal",
                    "host=limestone",
                ] {
                    assert!(error.contains(label), "{name} {field}: {error}");
                }
            }
        }
        assert!(accepted.is_empty(), "accepted invalid roles: {accepted:?}");
    }
}
