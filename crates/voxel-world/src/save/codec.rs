//! Chunk blocks as saved on disk: a palette of state names, then one palette index per
//! cell, zlib-compressed like the chunks of the vanilla region files.

use std::collections::HashMap;
use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{CellVisual, Chunk, LocalPos};

use super::{ReadLe, SaveError};

/// Converts chunks to and from saved bytes against one content pack's state names.
pub(crate) struct ChunkCodec<'a> {
    pub(crate) registry: &'a BlockRegistry,
}

impl ChunkCodec<'_> {
    /// Most palette entries whose indices fit one byte per cell.
    const NARROW: usize = 256;

    /// The palette, then each cell's index in storage order, one byte each while the
    /// palette fits [`Self::NARROW`] and two otherwise; a uniform chunk is its palette alone.
    pub(crate) fn encode(&self, chunk: &Chunk) -> Result<Vec<u8>, SaveError> {
        let mut palette = Vec::new();
        let mut cells = Vec::new();
        if let Some(id) = chunk.uniform() {
            palette.push(id);
        } else {
            let mut slots = HashMap::new();
            // Terrain runs along rows, so most cells repeat the previous state.
            let mut last: Option<(BlockId, u16)> = None;
            cells.reserve(Chunk::VOLUME);
            for pos in (0..Chunk::VOLUME).filter_map(LocalPos::from_index) {
                let id = chunk.get(pos);
                let slot = match last {
                    Some((previous, slot)) if previous == id => slot,
                    _ => *slots.entry(id).or_insert_with(|| {
                        palette.push(id);
                        // A chunk holds at most VOLUME states, which fit u16.
                        u16::try_from(palette.len() - 1).unwrap_or(u16::MAX)
                    }),
                };
                last = Some((id, slot));
                cells.push(slot);
            }
        }
        let mut raw = Vec::with_capacity(Chunk::VOLUME + 64);
        let count = u16::try_from(palette.len()).map_err(|_e| {
            SaveError::Corrupt(format!("{} states in one chunk", palette.len()))
        })?;
        // Store overlay state names alongside the numeric plane so registry
        // reordering cannot silently change the species after a restart.
        if let Some(visuals) = chunk.visuals() {
            raw.extend_from_slice(&0u16.to_le_bytes());
            let species: std::collections::BTreeSet<_> = visuals
                .iter()
                .filter_map(|v| match v {
                    CellVisual::Submerged(id) => Some(id.0),
                    _ => None,
                })
                .collect();
            raw.extend_from_slice(&(species.len() as u16).to_le_bytes());
            for id in species {
                let name = self.registry.state_name(BlockId(id));
                let len = u16::try_from(name.len()).map_err(|_err| {
                    SaveError::Corrupt("overlay name is too long".into())
                })?;
                raw.extend_from_slice(&id.to_le_bytes());
                raw.extend_from_slice(&len.to_le_bytes());
                raw.extend_from_slice(name.as_bytes());
            }
            raw.extend(
                visuals.iter().flat_map(|&v| u32::from(v).to_le_bytes()),
            );
        }
        raw.extend_from_slice(&count.to_le_bytes());
        for id in &palette {
            let name = self.registry.state_name(*id);
            let len = u16::try_from(name.len()).map_err(|_e| {
                SaveError::Corrupt(format!("state name {name} is too long"))
            })?;
            raw.extend_from_slice(&len.to_le_bytes());
            raw.extend_from_slice(name.as_bytes());
        }
        // A uniform material can have different RGB values in every cell.
        if palette.len() == 1 {
            cells.clear();
        }
        if palette.len() <= Self::NARROW {
            // Slots below NARROW fit a byte.
            raw.extend(cells.iter().map(|&slot| slot as u8));
        } else {
            raw.extend(cells.iter().flat_map(|slot| slot.to_le_bytes()));
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&raw)?;
        Ok(encoder.finish()?)
    }

    /// Reads [`Self::encode`]'s bytes. Unknown blocks become air and unknown properties keep
    /// their default, each with a warning, so a changed content pack still opens the world.
    pub(crate) fn decode(&self, bytes: &[u8]) -> Result<Chunk, SaveError> {
        let mut raw = Vec::new();
        ZlibDecoder::new(bytes).read_to_end(&mut raw)?;
        let mut reader = raw.as_slice();
        // Ordinary chunks still start directly with a nonempty block palette.
        let mut count = usize::from(reader.u16_le()?);
        let mut visuals = None;
        if count == 0 {
            let mut species = HashMap::new();
            for _ in 0..reader.u16_le()? {
                let id = reader.u16_le()?;
                let mut name = vec![0; usize::from(reader.u16_le()?)];
                reader.read_exact(&mut name)?;
                let name = std::str::from_utf8(&name).map_err(|_err| {
                    SaveError::Corrupt("invalid overlay name".into())
                })?;
                species.insert(id, self.resolve(name));
            }
            let mut plane = Box::new([CellVisual::Plain; Chunk::VOLUME]);
            for visual in plane.iter_mut() {
                let mut bytes = [0; 4];
                reader.read_exact(&mut bytes)?;
                *visual = match CellVisual::try_from(u32::from_le_bytes(bytes))
                    .map_err(|msg| SaveError::Corrupt(msg.into()))?
                {
                    CellVisual::Submerged(id) => match species.get(&id.0) {
                        Some(&BlockId::AIR) => CellVisual::Plain,
                        Some(&id) => CellVisual::Submerged(id),
                        None => {
                            return Err(SaveError::Corrupt(
                                "missing overlay state".into(),
                            ));
                        },
                    },
                    other => other,
                };
            }
            count = usize::from(reader.u16_le()?);
            visuals = Some(plane);
        }
        let mut palette = Vec::with_capacity(count);
        for _ in 0..count {
            let mut name = vec![0; usize::from(reader.u16_le()?)];
            reader.read_exact(&mut name)?;
            let name = String::from_utf8(name).map_err(|_e| {
                SaveError::Corrupt("state name is not UTF-8".to_owned())
            })?;
            palette.push(self.resolve(&name));
        }
        let cells: Vec<u16> = if count > Self::NARROW {
            let (pairs, _) = reader.as_chunks::<2>();
            pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect()
        } else {
            reader.iter().map(|&slot| u16::from(slot)).collect()
        };
        let chunk = match palette.as_slice() {
            [] => Err(SaveError::Corrupt("empty chunk palette".to_owned())),
            [id] if cells.is_empty() => Ok(Chunk::Uniform(*id)),
            _ if cells.len() != Chunk::VOLUME
                || cells.iter().any(|&slot| usize::from(slot) >= count) =>
            {
                Err(SaveError::Corrupt(format!(
                    "{} cells for a palette of {}",
                    cells.len(),
                    count
                )))
            },
            _ => Ok(Chunk::from_fn(|pos| {
                cells
                    .get(pos.index())
                    .and_then(|&slot| palette.get(usize::from(slot)))
                    .copied()
                    .unwrap_or(BlockId::AIR)
            })),
        }?;
        Ok(match visuals {
            Some(values) => chunk.with_visuals(values),
            None => chunk,
        })
    }

    /// The current pack's state for a saved name.
    fn resolve(&self, name: &str) -> BlockId {
        let Some(id) = self.registry.state_by_name(name) else {
            tracing::warn!(
                "saved chunk names unknown block state {}, reading it as air",
                name
            );
            return BlockId::AIR;
        };
        let current = self.registry.state_name(id);
        if current != name {
            tracing::warn!(
                "saved block state {} reads as {} in this content pack",
                name,
                current
            );
        }
        id
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;
    use voxel_block::{
        BlockDataFile, BlockStateFile, FromJson, RegistryBuilder,
        ResourceLocation,
    };

    use super::*;

    /// A registry of stone plus, when `dial` is set, a block with 512 states.
    fn registry(dial: bool) -> BlockRegistry {
        let mut data = BTreeMap::new();
        let mut states = BTreeMap::new();
        let mut add = |name: &str, properties| {
            let id: ResourceLocation = name.parse().expect("block id");
            let file: BlockDataFile = serde_json::from_value(json!({
                "solid": true,
                "render_layer": "opaque",
                "properties": properties,
            }))
            .expect("block data");
            data.insert(id.clone(), file);
            states.insert(
                id,
                BlockStateFile::from_json(r#"{"multipart":[]}"#)
                    .expect("blockstate"),
            );
        };
        add("stone", json!({}));
        if dial {
            let bits: serde_json::Map<_, _> = (0..9)
                .map(|bit| (format!("b{bit}"), json!(["false", "true"])))
                .collect();
            add("dial", serde_json::Value::Object(bits));
        }
        RegistryBuilder::builder()
            .data(&data)
            .states(&states)
            .tags(&BTreeMap::new())
            .models(&Default::default())
            .textures(&Default::default())
            .build()
            .build()
            .expect("registry")
    }

    /// Uniform, paletted and wide chunks decode to the same cells.
    #[test]
    fn chunks_round_trip() {
        let registry = registry(true);
        let codec = ChunkCodec {
            registry: &registry,
        };
        let stone = registry
            .default_state(registry.block_by_name("stone").expect("stone"));
        let dial = registry
            .default_state(registry.block_by_name("dial").expect("dial"));
        let few = Chunk::from_fn(|pos| {
            if pos.as_ivec3().y < 7 {
                stone
            } else {
                BlockId::AIR
            }
        });
        // 300 distinct states need two bytes per cell.
        let wide =
            Chunk::from_fn(|pos| BlockId(dial.0 + (pos.index() % 300) as u16));
        for chunk in [Chunk::Uniform(stone), few, wide] {
            let bytes = codec.encode(&chunk).expect("encode");
            assert_eq!(codec.decode(&bytes).expect("decode"), chunk);
        }
    }

    /// Persist raw pigments and resolve a submerged sprite by name after a registry reorder.
    #[test]
    fn appearances_survive_uniform_saves_and_registry_changes() {
        let full = registry(true);
        let reduced = registry(false);
        let stone = full.default_state(full.block_by_name("stone").unwrap());
        let mut plane = Box::new([CellVisual::Plain; Chunk::VOLUME]);
        plane[0] = CellVisual::Pigment([8, 71, 121]);
        plane[1] = CellVisual::Submerged(stone);
        let chunk = Chunk::Uniform(stone).with_visuals(plane);
        let encoded = ChunkCodec { registry: &full }
            .encode(&chunk)
            .expect("encode");
        let loaded = ChunkCodec { registry: &reduced }
            .decode(&encoded)
            .expect("decode");
        let visuals = loaded.visuals().expect("overlays");
        assert_eq!(visuals[0], CellVisual::Pigment([8, 71, 121]));
        let old = reduced.block_by_name("stone").unwrap();
        assert_eq!(
            visuals[1],
            CellVisual::Submerged(reduced.default_state(old))
        );
    }

    /// A block missing from the current pack reads as air; truncated data is an error.
    #[test]
    fn unknown_blocks_read_as_air() {
        let full = registry(true);
        let dial =
            full.default_state(full.block_by_name("dial").expect("dial"));
        let bytes = ChunkCodec { registry: &full }
            .encode(&Chunk::from_fn(|pos| {
                if pos.index() == 0 { dial } else { BlockId::AIR }
            }))
            .expect("encode");
        let plain = registry(false);
        let codec = ChunkCodec { registry: &plain };
        assert_eq!(
            codec.decode(&bytes).expect("decode"),
            Chunk::Uniform(BlockId::AIR)
        );
        let half = bytes.get(..bytes.len() / 2).expect("half");
        assert!(matches!(codec.decode(half), Err(SaveError::Io(_))));
    }
}
