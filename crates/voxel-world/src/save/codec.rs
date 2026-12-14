//! Chunk blocks as saved on disk: a palette of state names, then one palette index per
//! cell, zlib-compressed like the chunks of the vanilla region files.

use std::collections::HashMap;
use std::io::Write;

use flate2::write::ZlibEncoder;
use flate2::{Compression, Decompress, FlushDecompress, Status};
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{Chunk, PaletteSnapshot, VisualStorage};

use super::{ReadLe, SaveError};

/// Converts chunks to and from saved bytes against one content pack's state names.
pub(crate) struct ChunkCodec<'a> {
    pub(crate) registry: &'a BlockRegistry,
}

impl ChunkCodec<'_> {
    // Unlike the wire format, both palettes contain variable-length state names.
    // Budget 256 bytes per cell in aggregate, leaving space for dense decorations.
    const RAW_LIMIT: usize = 256 * Chunk::VOLUME;
    // Even incompressible input needs a small allowance for zlib blocks and framing.
    pub(super) const BLOB_LIMIT: usize = Self::RAW_LIMIT + Self::RAW_LIMIT / 16;

    /// Check each name before growing the encoder's scratch allocation.
    fn write_state(
        &self,
        raw: &mut Vec<u8>,
        id: BlockId,
    ) -> Result<(), SaveError> {
        let name = self.registry.state_name(id);
        let len = u16::try_from(name.len()).map_err(|error| {
            SaveError::Corrupt(format!(
                "state {} has an oversized name ({} bytes): {error}",
                id.0,
                name.len()
            ))
        })?;
        if raw.len() + 2 + name.len() > Self::RAW_LIMIT {
            return Err(SaveError::Corrupt(
                "saved palette exceeds byte limit".into(),
            ));
        }
        raw.extend_from_slice(&len.to_le_bytes());
        raw.extend_from_slice(name.as_bytes());
        Ok(())
    }

    /// Save canonical state names with the same cell indices used by replication.
    pub(crate) fn encode(&self, chunk: &Chunk) -> Result<Vec<u8>, SaveError> {
        let snapshot = PaletteSnapshot::from(chunk);
        let palette = snapshot.states();
        let overlays = chunk.visuals().map_or(0, |v| 4 + 4 * v.entries().len());
        let mut raw = Vec::with_capacity(snapshot.cell_bytes() + overlays + 64);
        // Store overlay state names alongside the numeric plane so registry
        // reordering cannot silently change the species after a restart.
        if let Some(visuals) = chunk.visuals() {
            // A chunk has at most 32768 states, so this marker cannot be a palette count.
            raw.extend_from_slice(&u16::MAX.to_le_bytes());
            let species: std::collections::BTreeSet<_> =
                visuals.entries().map(|(_, id)| id.0).collect();
            raw.extend_from_slice(&(species.len() as u16).to_le_bytes());
            for id in species {
                raw.extend_from_slice(&id.to_le_bytes());
                self.write_state(&mut raw, BlockId(id))?;
            }
            visuals.encode(&mut raw);
        }
        // Every palette entry belongs to at least one of the 32³ cells.
        raw.extend_from_slice(&(palette.len() as u16).to_le_bytes());
        for id in palette {
            self.write_state(&mut raw, *id)?;
        }
        if raw.len() + snapshot.cell_bytes() > Self::RAW_LIMIT {
            return Err(SaveError::Corrupt(
                "saved chunk exceeds byte limit".into(),
            ));
        }
        snapshot.write_cells(&mut raw);
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&raw)?;
        Ok(encoder.finish()?)
    }

    /// Require a complete member, including its checksum, with no trailing bytes.
    /// A fixed scratch window bounds output before untrusted counts are examined.
    fn inflate(bytes: &[u8]) -> Result<Vec<u8>, SaveError> {
        if bytes.len() > Self::BLOB_LIMIT {
            return Err(SaveError::Corrupt(
                "compressed chunk exceeds byte limit".into(),
            ));
        }
        let mut inflater = Decompress::new(true);
        let mut raw = Vec::new();
        let mut buffer = [0; 16 * 1024];
        loop {
            let start = inflater.total_in() as usize;
            let status = inflater
                .decompress(
                    bytes.split_at(start).1,
                    &mut buffer,
                    FlushDecompress::None,
                )
                .map_err(|e| {
                    SaveError::Corrupt(format!("invalid compressed chunk: {e}"))
                })?;
            let end = inflater.total_out() as usize;
            if end > Self::RAW_LIMIT {
                return Err(SaveError::Corrupt(
                    "inflated chunk exceeds byte limit".into(),
                ));
            }
            let used = end - raw.len();
            raw.extend_from_slice(buffer.split_at(used).0);
            let consumed = inflater.total_in() as usize;
            if status == Status::StreamEnd {
                if consumed != bytes.len() {
                    return Err(SaveError::Corrupt(
                        "trailing compressed chunk data".into(),
                    ));
                }
                return Ok(raw);
            }
            if used == 0 && consumed == start {
                return Err(SaveError::Corrupt(
                    "truncated compressed chunk".into(),
                ));
            }
        }
    }

    /// Decode only the current palette and optional sparse aquatic attachments.
    pub(crate) fn decode(&self, bytes: &[u8]) -> Result<Chunk, SaveError> {
        let raw = Self::inflate(bytes)?;
        let mut reader = raw.as_slice();
        let mut count = reader.u16_le()?;
        let overlays = if count == u16::MAX {
            let size = usize::from(reader.u16_le()?);
            if !(1..=Chunk::VOLUME).contains(&size) || reader.len() < size * 4 {
                return Err(SaveError::Corrupt(format!(
                    "invalid saved species count {size}"
                )));
            }
            let mut species = HashMap::with_capacity(size);
            for _ in 0..size {
                let id = reader.u16_le()?;
                let state = self.read_state(&mut reader)?;
                if species.insert(id, state).is_some() {
                    return Err(SaveError::Corrupt(
                        "duplicate overlay state".into(),
                    ));
                }
            }
            let values = VisualStorage::decode(&mut reader, |id| {
                species.get(&id).copied()
            })
            .map_err(|msg| SaveError::Corrupt(msg.into()))?;
            count = reader.u16_le()?;
            Some(values)
        } else {
            None
        };
        if !(1..=Chunk::VOLUME).contains(&usize::from(count)) {
            return Err(SaveError::Corrupt(format!(
                "invalid palette count {count}"
            )));
        }
        let mut palette = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            palette.push(self.read_state(&mut reader)?);
        }
        let chunk = Chunk::decode_palette(&palette, reader)
            .map_err(|msg| SaveError::Corrupt(msg.into()))?;
        Ok(match overlays {
            Some(values) => chunk.with_overlays(values),
            None => chunk,
        })
    }

    /// Read one length-prefixed name. Saves must spell out every property exactly.
    fn read_state(&self, reader: &mut &[u8]) -> Result<BlockId, SaveError> {
        let len = usize::from(reader.u16_le()?);
        let (bytes, rest) = reader.split_at_checked(len).ok_or_else(|| {
            SaveError::Corrupt("truncated block state".into())
        })?;
        *reader = rest;
        let name = std::str::from_utf8(bytes).map_err(|error| {
            SaveError::Corrupt(format!("invalid block state name: {error}"))
        })?;
        self.registry
            .state_by_name(name)
            .filter(|&id| self.registry.state_name(id) == name)
            .ok_or_else(|| {
                SaveError::Corrupt(format!("unknown block state {name}"))
            })
    }
}

#[cfg(test)]
mod tests {
    use flate2::read::ZlibDecoder;
    use std::{collections::BTreeMap, io::Read};

    use serde_json::json;
    use voxel_block::{
        BlockDataFile, BlockStateFile, FromJson, RegistryBuilder,
        ResourceLocation,
    };
    use voxel_chunk::LocalPos;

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

    /// Resolve a submerged sprite by name after a registry reorder.
    #[test]
    fn appearances_survive_uniform_saves_and_registry_changes() {
        let full = registry(true);
        let reduced = registry(false);
        let stone = full.default_state(full.block_by_name("stone").unwrap());
        let plants = [(LocalPos::from_index(1).unwrap(), stone)]
            .into_iter()
            .collect();
        let chunk = Chunk::Uniform(stone).with_overlays(plants);
        let encoded = ChunkCodec { registry: &full }
            .encode(&chunk)
            .expect("encode");
        let loaded = ChunkCodec { registry: &reduced }
            .decode(&encoded)
            .expect("decode");
        let visuals = loaded.visuals().expect("overlays");
        assert_eq!(visuals.at(LocalPos::from_index(0).unwrap()), None);
        let old = reduced.block_by_name("stone").unwrap();
        assert_eq!(
            visuals.at(LocalPos::from_index(1).unwrap()),
            Some(reduced.default_state(old))
        );
    }

    /// A retired dense color plane is not a valid palette.
    #[test]
    fn dense_rgb_chunks_are_rejected() {
        let registry = registry(false);
        let codec = ChunkCodec {
            registry: &registry,
        };
        let stone =
            registry.default_state(registry.block_by_name("stone").unwrap());
        let original = Chunk::Uniform(stone);
        let encoded = codec.encode(&original).unwrap();
        let mut raw = vec![0; 4 + Chunk::VOLUME * 4];
        // A revision-two chunk used tag one for a three-channel color.
        raw[4..8].copy_from_slice(&[45, 182, 37, 1]);
        ZlibDecoder::new(encoded.as_slice())
            .read_to_end(&mut raw)
            .unwrap();
        let mut legacy = ZlibEncoder::new(Vec::new(), Compression::fast());
        legacy.write_all(&raw).unwrap();
        assert!(matches!(
            codec.decode(&legacy.finish().unwrap()),
            Err(SaveError::Corrupt(_))
        ));
    }

    /// Missing block states and truncated data must not materialize a different chunk.
    #[test]
    fn unknown_and_truncated_states_are_rejected() {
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
        assert!(matches!(codec.decode(&bytes), Err(SaveError::Corrupt(_))));
        let half = bytes.get(..bytes.len() / 2).expect("half");
        codec.decode(half).expect_err("truncated chunk");
    }

    /// One slot holds exactly one complete zlib stream, including its checksum.
    #[test]
    fn a_saved_chunk_rejects_data_after_or_missing_from_the_zlib_stream() {
        let registry = registry(false);
        let codec = ChunkCodec {
            registry: &registry,
        };
        let bytes = codec.encode(&Chunk::Uniform(BlockId::AIR)).unwrap();
        let mut extra = bytes.clone();
        extra.extend_from_slice(&bytes);
        codec.decode(&extra).expect_err("trailing stream");
        codec
            .decode(&bytes[..bytes.len() - 1])
            .expect_err("truncated checksum");
    }

    /// A corrupt payload should exhaust the byte budget before the palette parser.
    #[test]
    fn compressed_padding_cannot_escape_the_save_limit() {
        let registry = registry(false);
        let codec = ChunkCodec {
            registry: &registry,
        };
        let mut stream = ZlibEncoder::new(Vec::new(), Compression::fast());
        for _ in 0..512 {
            stream.write_all(&[0; Chunk::VOLUME]).unwrap();
        }
        let bytes = stream.finish().unwrap();
        let error = codec.decode(&bytes).expect_err("oversized chunk");
        assert!(
            matches!(error, SaveError::Corrupt(reason) if reason.contains("limit"))
        );
    }
}
