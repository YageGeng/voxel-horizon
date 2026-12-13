//! A bounded lossless tile, transmitted once per stack on the terrain worker path.
use crate::ProtocolError;
use flate2::{Compression, bufread::ZlibDecoder, write::ZlibEncoder};
use std::io::{Read, Write};
use voxel_chunk::{Biome, BiomeTile};

/// One lossless grid of biome identifiers, independent of rendering and texture packs.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PackedBiomes(Vec<u8>);

impl PackedBiomes {
    const BYTES: usize = BiomeTile::CELLS;

    /// Bound compressed input independently of the larger voxel payload.
    pub(crate) fn encoded_size(&self) -> Result<usize, ProtocolError> {
        if self.0.is_empty() || self.0.len() > Self::BYTES + 64 {
            return Err(ProtocolError::InvalidChunk("invalid biome tile size"));
        }
        Ok(self.0.len())
    }

    /// Inflate at most one complete tile and reject invalid enum codes before installation.
    pub fn decode(&self) -> Result<BiomeTile, ProtocolError> {
        self.encoded_size()?;
        let mut inflater = ZlibDecoder::new(self.0.as_slice());
        let mut raw = Vec::with_capacity(Self::BYTES + 1);
        inflater
            .by_ref()
            .take(Self::BYTES as u64 + 1)
            .read_to_end(&mut raw)?;
        if raw.len() != Self::BYTES || !inflater.into_inner().is_empty() {
            return Err(ProtocolError::InvalidChunk(
                "invalid biome tile length",
            ));
        }
        let mut cells = [Biome::Plains; BiomeTile::CELLS];
        for (cell, id) in cells.iter_mut().zip(raw) {
            *cell = Biome::try_from(id).map_err(ProtocolError::InvalidChunk)?;
        }
        Ok(BiomeTile { cells })
    }
}

impl TryFrom<&BiomeTile> for PackedBiomes {
    type Error = ProtocolError;
    /// Compress on the same worker as the terrain. Shared-memory peers skip the codec entirely.
    fn try_from(tile: &BiomeTile) -> Result<Self, Self::Error> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&tile.cells.map(|b| b as u8))?;
        Ok(Self(encoder.finish()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Reject an invalid class and both truncated and oversized decoded grids.
    #[test]
    fn malformed_grids_do_not_reach_the_mirror() {
        for (n, value) in [
            (BiomeTile::CELLS, 255),
            (BiomeTile::CELLS - 1, 0),
            (PackedBiomes::BYTES + 1, 0),
        ] {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(&vec![value; n]).unwrap();
            PackedBiomes(encoder.finish().unwrap())
                .decode()
                .expect_err("invalid grid");
        }
    }
}
