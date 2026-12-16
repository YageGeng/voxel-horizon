//! Bind the project's installed material and sprite states once, outside generation loops.
use super::{groundcover::Groundcover, ruins::Ruins, trees::Species};
use crate::{WorldgenConfig, WorldgenError};
use typed_builder::TypedBuilder;
use voxel_block::{
    BlockId, BlockRegistry, Face, ResourceLocation, SupportType,
};

/// Resolved states for one species. Frost and growth orientation are local states,
/// whereas a different species always has its own block and inventory identity.
#[derive(Clone, Copy)]
pub(super) struct Timber {
    pub log: BlockId,
    pub leaves: BlockId,
    pub frost: BlockId,
}

/// Immutable ore rule with its name-derived sampling channel resolved once.
#[derive(TypedBuilder)]
pub(super) struct Deposit {
    pub state: BlockId,
    pub salt: u64,
    pub heights: std::ops::RangeInclusive<i32>,
    pub chance: f32,
}

#[derive(TypedBuilder)]
pub(super) struct Palette {
    pub rock: BlockId,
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

impl std::ops::Index<Species> for Palette {
    type Output = Timber;

    /// Every variant is generated in lockstep with its bound material slot.
    fn index(&self, species: Species) -> &Self::Output {
        self.trees
            .get(species as usize)
            .expect("bound tree species")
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

    /// Keep placement independent of rule order and the numeric registry ID.
    fn ores(&self) -> Result<Vec<Deposit>, WorldgenError> {
        self.config
            .ores
            .iter()
            .map(|rule| {
                let salt = rule.salt.map_or_else(
                    || {
                        rule.block.path().bytes().fold(0_u64, |h, b| {
                            h.wrapping_mul(31).wrapping_add(u64::from(b))
                        })
                    },
                    u64::from,
                );
                Ok(Deposit::builder()
                    .state(self.role(&rule.block)?)
                    .salt(salt)
                    .heights(rule.min_y..=rule.max_y)
                    .chance(rule.chance)
                    .build())
            })
            .collect()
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
        Ok(Self::builder()
            .rock(bind.role(&roles.stone)?)
            .strata(strata)
            .earth(bind.role(&roles.dirt)?)
            .grass(bind.role(&roles.grass)?)
            .sand(bind.role(&roles.sand)?)
            .snow(bind.role(&roles.snow)?)
            .ice(bind.role(roles.ice.as_ref().unwrap_or(&roles.snow))?)
            .water(water)
            .trees(trees)
            .logs(logs)
            .canopy_holders(canopy_holders)
            .ores(bind.ores()?)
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
        .chain(self.trees.iter().flat_map(|b| [b.log, b.leaves, b.frost]))
        .chain(self.ores.iter().map(|ore| ore.state))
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
