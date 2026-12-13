//! Bind the project's installed material and sprite states once, outside generation loops.
use crate::{WorldgenConfig, WorldgenError};
use typed_builder::TypedBuilder;
use voxel_block::{BlockId, BlockRegistry};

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
    pub wood: BlockId,
    pub leaves: BlockId,
    pub loose: [BlockId; 3],
    pub scree: [BlockId; 2],
    pub ores: Vec<BlockId>,
    pub grasses: [BlockId; 4],
    pub flowers: [BlockId; 5],
    pub shrubs: [BlockId; 3],
    pub aquatic: [BlockId; 4],
    pub cactus: BlockId,
    pub dead_bush: BlockId,
    pub reed: BlockId,
    pub mushroom: BlockId,
    pub jungle: [BlockId; 3],
    pub dry: [BlockId; 3],
    pub boreal: [BlockId; 3],
    pub wet: [BlockId; 3],
    pub beach: [BlockId; 2],
    pub reef: [BlockId; 4],
}

impl TryFrom<(&WorldgenConfig, &BlockRegistry)> for Palette {
    type Error = WorldgenError;
    /// Fail pack loading early if a required block or one of its variants is absent.
    fn try_from(
        (config, blocks): (&WorldgenConfig, &BlockRegistry),
    ) -> Result<Self, Self::Error> {
        let missing = |name: &str| WorldgenError::InvalidSettings {
            details: format!("missing regional terrain material {name}"),
        };

        // Resolve names at load time. The material stored in a column is always a registry ID.
        let role = |name: &voxel_block::ResourceLocation| {
            blocks
                .block_by_id(name)
                .map(|kind| blocks.default_state(kind))
                .ok_or_else(|| missing(&name.to_string()))
        };
        let roles = &config.blocks;
        // A sequence never needs more layers than the entire supported world height.
        let mut strata = Vec::new();
        for band in &roles.strata {
            let count = usize::from(band.thickness.get());
            if strata.len() + count
                > voxel_chunk::SkyScan::LAYERS
                    * voxel_chunk::Chunk::SIZE as usize
            {
                return Err(WorldgenError::InvalidSettings {
                    details: "strata exceed the world height".into(),
                });
            }
            let id = role(&band.block)?;
            if !blocks.state(id).solid {
                return Err(WorldgenError::InvalidSettings {
                    details: format!("stratum {} must be solid", band.block),
                });
            }
            strata.extend(std::iter::repeat_n(id, count));
        }
        let water = match &roles.water {
            Some(name) => role(name)?,
            None if config.sea_level.is_some() => {
                return Err(WorldgenError::MissingWaterBlock);
            },
            None => BlockId::AIR,
        };
        // Packs without ecological decorations do not require any sprite or pickup IDs.
        let flora = roles
            .flora
            .as_ref()
            .map(|name| {
                blocks
                    .block_by_id(name)
                    .map(|id| blocks.block(id))
                    .ok_or_else(|| missing(&name.to_string()))
            })
            .transpose()?;
        // Bind the shared sprite property once. Every named group below resolves through it.
        let sprites = match flora {
            None => None,
            Some(definition) => {
                // Bind the same ordered species that the item registry uses for harvests.
                let variants = definition
                    .sprite_variants()
                    .ok_or_else(|| missing("source_sprite"))?;
                Some((definition.first_state, variants))
            },
        };
        let plant = |name: &str| {
            let Some((base, variants)) = sprites else {
                return Ok(BlockId::AIR);
            };
            let index = variants
                .iter()
                .position(|s| s == name)
                .ok_or_else(|| missing(name))?;
            Ok::<_, WorldgenError>(BlockId(base.0 + index as u16))
        };
        let [rock, flint, branch] = match &roles.pickups {
            Some([rock, flint, branch]) => {
                [role(rock)?, role(flint)?, role(branch)?]
            },
            None => [BlockId::AIR; 3],
        };
        let reed = plant("Reed")?;
        let dead_bush = plant("DeadBush")?;
        Ok(Self::builder()
            .rock(role(&roles.stone)?)
            .strata(strata.into_boxed_slice())
            .earth(role(&roles.dirt)?)
            .grass(role(&roles.grass)?)
            .sand(role(&roles.sand)?)
            .snow(role(&roles.snow)?)
            .ice(role(roles.ice.as_ref().unwrap_or(&roles.snow))?)
            .water(water)
            .wood(role(&roles.log)?)
            .leaves(role(&roles.leaves)?)
            .loose([rock, flint, branch])
            .scree([rock, flint])
            .ores(
                config
                    .ores
                    .iter()
                    .map(|rule| role(&rule.block))
                    .collect::<Result<_, _>>()?,
            )
            .grasses([
                plant("ShortGrass")?,
                plant("MediumGrass")?,
                plant("LongGrass")?,
                plant("TallSavannaGrass")?,
            ])
            .flowers([
                plant("BlueFlower")?,
                plant("PinkFlower")?,
                plant("PurpleFlower")?,
                plant("RedFlower")?,
                plant("WhiteFlower")?,
            ])
            .shrubs([
                plant("Fern")?,
                plant("LeafyPlant")?,
                plant("SavannaBush")?,
            ])
            .aquatic([
                plant("Seagrass")?,
                plant("SeaweedTemperate")?,
                plant("SeaweedTropical")?,
                plant("BullKelp")?,
            ])
            .jungle([
                plant("JungleFern")?,
                plant("JungleLeafyPlant")?,
                plant("Bamboo")?,
            ])
            .dry([plant("SavannaGrass")?, plant("RedSavannaGrass")?, dead_bush])
            .boreal([
                plant("TaigaGrass")?,
                plant("LingonBerry")?,
                plant("Blueberry")?,
            ])
            .wet([reed, plant("SporeReed")?, plant("LushMushroom")?])
            .beach([plant("Seashells")?, plant("Coconut")?])
            .reef([
                plant("StonyCoral")?,
                plant("SoftCoral")?,
                plant("MermaidsFan")?,
                plant("SeaAnemone")?,
            ])
            .cactus(plant("ShortCactus")?)
            .reed(reed)
            .dead_bush(dead_bush)
            .mushroom(plant("GlowMushroom")?)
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
            self.wood,
            self.leaves,
            self.water,
            self.mushroom,
            self.cactus,
        ]
        .into_iter()
        .chain(self.ores.iter().copied())
        .chain(self.strata.iter().copied())
        .chain(self.loose)
        .chain(self.flowers)
        .chain(self.grasses)
        .chain(self.shrubs)
        .chain(self.beach)
        .chain(self.wet)
        .chain(self.boreal)
        .chain(self.dry)
        .chain(self.jungle)
        .filter(|&id| registry.has_connections(id))
        .collect::<Vec<_>>();
        connecting.sort_unstable_by_key(|id| id.0);
        connecting.dedup();
        connecting
    }
}
