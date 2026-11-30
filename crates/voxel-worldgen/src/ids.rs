//! Worldgen block ids resolved to state ids.

use typed_builder::TypedBuilder;
use voxel_block::{BlockId, BlockRegistry, ResourceLocation};

use crate::{OreConfig, WorldgenBlocks};

/// A worldgen block name that is not in the registry.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WorldgenError {
    /// `field` names a block that does not exist.
    #[error("worldgen field `{field}`: unknown block `{name}`")]
    UnknownBlock {
        /// Config field, e.g. `sand` or `ores[1]`.
        field: String,
        /// Unknown block id.
        name: ResourceLocation,
    },
}

/// Default states of every block the generator places.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub struct WorldgenIds {
    pub(crate) grass: BlockId,
    pub(crate) snowy_grass: BlockId,
    pub(crate) dirt: BlockId,
    pub(crate) stone: BlockId,
    pub(crate) sand: BlockId,
    pub(crate) snow: BlockId,
    pub(crate) log: BlockId,
    pub(crate) leaves: BlockId,
    /// Ore state with its placement rule.
    pub(crate) ores: Vec<(BlockId, OreConfig)>,
    /// Terrain states whose initial connections depend on their neighbors.
    #[builder(default)]
    pub(crate) connecting: Vec<BlockId>,
}

impl WorldgenIds {
    /// Resolves every configured block name.
    ///
    /// # Errors
    /// [`WorldgenError::UnknownBlock`] for the first unknown name.
    pub fn resolve(
        blocks: &WorldgenBlocks,
        ores: &[OreConfig],
        registry: &BlockRegistry,
    ) -> Result<Self, WorldgenError> {
        let mut connecting = Vec::new();
        let mut lookup = |field: &str, name: &ResourceLocation| {
            let id = registry
                .block_by_id(name)
                .map(|b| registry.default_state(b))
                .ok_or_else(|| WorldgenError::UnknownBlock {
                    field: field.to_owned(),
                    name: name.clone(),
                })?;
            if registry.has_connections(id) {
                connecting.push(id);
            }
            Ok(id)
        };
        let ores = ores
            .iter()
            .enumerate()
            .map(|(i, ore)| {
                Ok((lookup(&format!("ores[{i}]"), &ore.block)?, ore.clone()))
            })
            .collect::<Result<Vec<_>, WorldgenError>>()?;
        Ok(Self::builder()
            .grass(lookup("grass", &blocks.grass)?)
            .snowy_grass(lookup("snowy_grass", &blocks.snowy_grass)?)
            .dirt(lookup("dirt", &blocks.dirt)?)
            .stone(lookup("stone", &blocks.stone)?)
            .sand(lookup("sand", &blocks.sand)?)
            .snow(lookup("snow", &blocks.snow)?)
            .log(lookup("log", &blocks.log)?)
            .leaves(lookup("leaves", &blocks.leaves)?)
            .ores(ores)
            .connecting(connecting)
            .build())
    }
}
