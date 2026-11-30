use glam::IVec3;
use std::collections::HashSet;
use voxel_block::{BlockId, FromJson};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_worldgen::{TerrainGenerator, WorldgenConfig};

use super::common::{CONFIG, registry};

/// A connecting surface contributes only its actual positions, even when other
/// non-uniform chunks were generated with the very same palette.
#[test]
fn connection_candidates_follow_the_finished_chunk() {
    let registry = registry();
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.blocks.snow = "fence".parse().unwrap();
    config.snow_line = i32::MIN;
    config.detail_frequency = 0.;
    config.height_spline = vec![[-1., 42.], [1., 42.]];
    // Both soil and rock reach the lower chunk, independent of ore placement.
    config.dirt_depth = 16;
    config.cave_min_depth = 64;
    config.ores.clear();

    let fence =
        registry.default_state(registry.block_by_name("fence").unwrap());
    let generator = TerrainGenerator::new(config, &registry).unwrap();
    let surface = ChunkPos(IVec3::Y);
    let (chunk, candidates) = generator.generate_with_connections(surface);
    let expected: HashSet<_> = (0..32)
        .flat_map(|x| (0..32).map(move |z| IVec3::new(x, 10, z)))
        .collect();
    assert_eq!(candidates.len(), expected.len());
    assert_eq!(
        candidates
            .iter()
            .map(|p| p.as_ivec3())
            .collect::<HashSet<_>>(),
        expected
    );
    assert!(candidates.iter().all(|local| chunk.get(*local) == fence));
    let (underground, empty) =
        generator.generate_with_connections(ChunkPos(IVec3::ZERO));
    assert!(
        underground.uniform().is_none(),
        "ordinary soil and rock occupy the lower chunk"
    );
    assert!(empty.is_empty());
}

/// A uniform connecting layer enumerates the entire chunk even when configured
/// connecting block IDs are resolved in the reverse of registry order.
#[test]
fn uniform_connecting_rock_yields_every_cell() {
    let registry = registry();
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.blocks.grass = "rail".parse().unwrap();
    config.blocks.dirt = "fence".parse().unwrap();
    config.blocks.stone = "rail".parse().unwrap();
    config.detail_frequency = 0.;
    config.height_spline = vec![[-1., 42.], [1., 42.]];
    config.cave_min_depth = 64;
    config.ores.clear();

    let rail = registry.default_state(registry.block_by_name("rail").unwrap());
    let generator = TerrainGenerator::new(config, &registry).unwrap();
    let (rock, cells) =
        generator.generate_with_connections(ChunkPos(IVec3::ZERO));
    assert_eq!(rock.uniform(), Some(rail));
    assert_eq!(cells.len(), Chunk::VOLUME);
    assert_eq!(
        cells.into_iter().collect::<HashSet<_>>().len(),
        Chunk::VOLUME
    );

    let (sky, cells) =
        generator.generate_with_connections(ChunkPos(IVec3::Y * 7));
    assert_eq!(sky.uniform(), Some(BlockId::AIR));
    assert!(cells.is_empty());
}
