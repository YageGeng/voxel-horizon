//! Worldgen block ids resolved to state ids.

use typed_builder::TypedBuilder;
use voxel_block::{
    BlockId, BlockRegistry, Face, ResourceLocation, SupportType,
};
use voxel_chunk::ChunkPos;

use crate::generator::Sea;
use crate::ores::OreRule;
use crate::{
    HabitatBlocks, LooseBlocks, MeadowBlocks, TreeBlocks, WorldgenConfig,
    WorldgenError,
};

/// Default states of every block the generator places.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub(crate) struct WorldgenIds {
    pub(crate) grass: BlockId,
    pub(crate) snowy_grass: BlockId,
    pub(crate) dirt: BlockId,
    pub(crate) stone: BlockId,
    pub(crate) sand: BlockId,
    pub(crate) snow: BlockId,
    /// The pack's default tree, shaped like vanilla oak.
    pub(crate) oak: TreeBlocks<BlockId>,
    /// Birches mixed into forests, when the pack names them.
    #[builder(default)]
    pub(crate) birch: Option<TreeBlocks<BlockId>>,
    #[builder(default)]
    pub(crate) habitats: Option<HabitatBlocks<BlockId>>,
    /// Loose stones scattered over dry ground.
    #[builder(default)]
    pub(crate) loose: Option<LooseBlocks<BlockId>>,
    /// Surface roles with a full upper face that can support loose ground objects.
    pub(crate) ground_supports: Vec<BlockId>,
    /// Inclusive upper water level paired with the registered state.
    #[builder(default)]
    pub(crate) sea: Option<Sea>,
    /// Resolved ore rules in placement priority order.
    pub(crate) ores: Vec<OreRule>,
    /// Terrain states whose initial connections depend on their neighbors.
    #[builder(default)]
    pub(crate) connecting: Vec<BlockId>,
}

impl WorldgenIds {
    /// Resolves each active terrain role and collects all connecting block states.
    ///
    /// # Errors
    /// Returns [`WorldgenError`] for an unknown block or missing water mapping.
    pub(crate) fn resolve(
        config: &WorldgenConfig,
        registry: &BlockRegistry,
    ) -> Result<Self, WorldgenError> {
        let mut connecting = Vec::new();
        let lookup = |field: &str, name: &ResourceLocation| {
            registry
                .block_by_id(name)
                .map(|b| registry.default_state(b))
                .ok_or_else(|| {
                    let error = WorldgenError::UnknownBlock {
                        field: field.to_owned(),
                        name: name.clone(),
                    };
                    tracing::error!("{}", error);
                    error
                })
        };
        let mut placed = |id| {
            if registry.has_connections(id) {
                connecting.push(id);
            }
            id
        };
        let mut ores = Vec::new();
        for (index, ore) in config.ores.iter().enumerate() {
            // Even disabled rules must report a misspelled block at load time.
            let id = lookup(&format!("ores[{index}]"), &ore.block)?;
            if ore.can_generate() {
                ores.push(OreRule::from((ore, placed(id))));
            }
        }
        let mut terrain = |field: &str, name: &ResourceLocation| {
            lookup(field, name).map(&mut placed)
        };

        let blocks = &config.blocks;
        // Disabled seas never require water content.
        let sea = if let Some(level) = config.sea_level {
            let name = blocks.water.as_ref().ok_or_else(|| {
                tracing::error!("{}", WorldgenError::MissingWaterBlock);
                WorldgenError::MissingWaterBlock
            })?;
            let water = terrain("blocks.water", name)?;
            let gravel = blocks
                .gravel
                .as_ref()
                .map(|name| terrain("blocks.gravel", name))
                .transpose()?;
            Some(Sea {
                // The session can fill only the representable vertical world.
                level: level
                    .min(ChunkPos::MAX_Y * voxel_chunk::Chunk::SIZE - 1),
                water,
                gravel,
            })
        } else {
            None
        };
        let mut habitats = config
            .habitats
            .as_ref()
            .map(|names| -> Result<_, WorldgenError> {
                Ok(HabitatBlocks::builder()
                    .short_grass(terrain(
                        "habitats.short_grass",
                        &names.short_grass,
                    )?)
                    .tall_grass(terrain(
                        "habitats.tall_grass",
                        &names.tall_grass,
                    )?)
                    .flower(terrain("habitats.flower", &names.flower)?)
                    .seed_grass(terrain(
                        "habitats.seed_grass",
                        &names.seed_grass,
                    )?)
                    .fern(terrain("habitats.fern", &names.fern)?)
                    .fallen_branch(
                        names
                            .fallen_branch
                            .as_ref()
                            .map(|name| terrain("habitats.fallen_branch", name))
                            .transpose()?,
                    )
                    .reed(terrain("habitats.reed", &names.reed)?)
                    .meadow(
                        names
                            .meadow
                            .as_ref()
                            .map(|flora| -> Result<_, WorldgenError> {
                                Ok(MeadowBlocks {
                                    clover: terrain(
                                        "habitats.meadow.clover",
                                        &flora.clover,
                                    )?,
                                    yarrow: terrain(
                                        "habitats.meadow.yarrow",
                                        &flora.yarrow,
                                    )?,
                                    tussock: terrain(
                                        "habitats.meadow.tussock",
                                        &flora.tussock,
                                    )?,
                                })
                            })
                            .transpose()?,
                    )
                    .build())
            })
            .transpose()?;
        let loose = config
            .loose
            .as_ref()
            .map(|names| -> Result<_, WorldgenError> {
                for (field, chance) in [
                    ("loose.rock_chance", names.rock_chance),
                    ("loose.flint_chance", names.flint_chance),
                ] {
                    if !(0.0..=1.0).contains(&chance) {
                        return Err(WorldgenError::InvalidChance {
                            field,
                            details: chance.to_string(),
                        });
                    }
                }
                Ok(LooseBlocks::builder()
                    .rock(terrain("loose.rock", &names.rock)?)
                    .flint(terrain("loose.flint", &names.flint)?)
                    .rock_chance(names.rock_chance)
                    .flint_chance(names.flint_chance)
                    .build())
            })
            .transpose()?;
        let birch = blocks
            .birch
            .as_ref()
            .map(|names| -> Result<_, WorldgenError> {
                Ok(TreeBlocks {
                    log: terrain("blocks.birch.log", &names.log)?,
                    leaves: terrain("blocks.birch.leaves", &names.leaves)?,
                })
            })
            .transpose()?;
        let grass = terrain("grass", &blocks.grass)?;
        let snowy_grass = terrain("snowy_grass", &blocks.snowy_grass)?;
        let sand = terrain("sand", &blocks.sand)?;
        let snow = terrain("snow", &blocks.snow)?;
        let ground_supports: Vec<_> = [grass, snowy_grass, sand, snow]
            .into_iter()
            .filter(|id| {
                registry
                    .state(*id)
                    .is_face_sturdy(Face::Up, SupportType::Full)
            })
            .collect();
        // Fallen branches lie only on grass, so a pack whose grass cannot carry them gets none.
        if !ground_supports.contains(&grass)
            && let Some(habitats) = &mut habitats
        {
            habitats.fallen_branch = None;
        }
        let roles = Self::builder()
            .habitats(habitats)
            .loose(loose)
            .ground_supports(ground_supports)
            .birch(birch)
            .grass(grass)
            .snowy_grass(snowy_grass)
            .dirt(terrain("dirt", &blocks.dirt)?)
            .stone(terrain("stone", &blocks.stone)?)
            .sand(sand)
            .snow(snow)
            .oak(TreeBlocks {
                log: terrain("log", &blocks.log)?,
                leaves: terrain("leaves", &blocks.leaves)?,
            })
            .sea(sea)
            .ores(ores);
        // Aliased terrain roles share one entry in the searchable connection palette.
        connecting.sort_unstable();
        connecting.dedup();
        Ok(roles.connecting(connecting).build())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_block::{
        BlockDataFile, BlockStateFile, FromJson, ModelFile, RegistryBuilder,
        TagFile,
    };

    /// A disabled fence ore must not enable per-voxel hashing or a connection scan.
    #[test]
    fn disabled_rules_do_not_enter_runtime_tables() {
        // Air covers all ordinary roles so the fence can enter the palette only through the ore.
        let fence: ResourceLocation = "fence".parse().unwrap();
        let data = [(
            fence.clone(),
            BlockDataFile::from_json(include_str!(
                "../../../assets/content/data/horizon/block/fence.json"
            ))
            .unwrap(),
        )]
        .into();
        let states = [(
            fence.clone(),
            BlockStateFile::from_json(r#"{"variants":{"":{"model":"empty"}}}"#)
                .unwrap(),
        )]
        .into();
        let models = [(
            "empty".parse().unwrap(),
            ModelFile::from_json(r#"{"elements":[]}"#).unwrap(),
        )]
        .into();
        let tags = [(
            "fence_connectable".parse().unwrap(),
            TagFile::from_json(r#"{"values":["fence"]}"#).unwrap(),
        )]
        .into();
        let registry = RegistryBuilder::builder()
            .states(&states)
            .data(&data)
            .models(&models)
            .textures(&Default::default())
            .tags(&tags)
            .build()
            .build()
            .unwrap();
        let mut settings: serde_json::Value =
            serde_json::from_str(include_str!(
                "../../../assets/content/data/horizon/worldgen/settings.json"
            ))
            .unwrap();
        let blocks = settings["blocks"].as_object_mut().unwrap();
        // Birches are optional; leaving them out keeps every remaining role a plain name.
        blocks.remove("birch");
        for name in blocks.values_mut() {
            *name = "air".into();
        }
        let mut config: WorldgenConfig =
            serde_json::from_value(settings).unwrap();
        config.habitats = None;
        config.loose = None;
        config.ores.truncate(1);
        let ore = config.ores.first_mut().unwrap();
        ore.block = fence;
        for (chance, min_y, max_y) in [
            (0.0, -128, 255),
            (0.25, 1, 0),
            (0.25, i32::MIN, -129),
            (0.25, 256, i32::MAX),
        ] {
            let ore = &mut config.ores[0];
            (ore.chance, ore.min_y, ore.max_y) = (chance, min_y, max_y);
            let disabled = WorldgenIds::resolve(&config, &registry).unwrap();
            assert!(disabled.ores.is_empty(), "{chance} in {min_y}..={max_y}");
            assert!(disabled.connecting.is_empty());
        }
        config.ores[0].min_y = 255;
        let enabled = WorldgenIds::resolve(&config, &registry).unwrap();
        assert_eq!(enabled.ores.len(), 1);
        assert_eq!(
            enabled.connecting,
            [
                registry
                    .default_state(registry.block_by_name("fence").unwrap())
            ]
        );
    }
}
