//! Region files: the saved chunks of an 8×8×8 block of chunk positions in one file, each
//! compressed on its own so that reading one chunk skips the others.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::PathBuf;

use bevy::prelude::*;
use voxel_chunk::ChunkPos;

use super::{ReadLe, SaveError};

/// Position of a region in units of [`RegionPos::EDGE`] chunks.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct RegionPos(IVec3);

impl From<ChunkPos> for RegionPos {
    /// The region holding chunk `pos`.
    fn from(pos: ChunkPos) -> Self {
        Self(pos.0.div_euclid(IVec3::splat(Self::EDGE)))
    }
}

impl RegionPos {
    /// Edge length of a region in chunks.
    const EDGE: i32 = 8;
    /// First bytes of every region file.
    const MAGIC: [u8; 4] = *b"VHRG";
    /// Format version written to new files.
    const VERSION: u16 = 1;
    /// Bytes of one table entry: slot, offset and length.
    const ENTRY: usize = 10;

    /// Index of chunk `pos` within its region.
    pub(crate) fn slot(pos: ChunkPos) -> u16 {
        let local = pos.0.rem_euclid(IVec3::splat(Self::EDGE)).as_uvec3();
        let edge = Self::EDGE.unsigned_abs();
        // Each coordinate is below EDGE, so the index is below EDGE³.
        (local.x + edge * (local.z + edge * local.y)) as u16
    }

    /// The chunk at `slot` of this region.
    fn chunk(self, slot: u16) -> ChunkPos {
        let slot = i32::from(slot);
        let local = IVec3::new(
            slot % Self::EDGE,
            slot / (Self::EDGE * Self::EDGE),
            slot / Self::EDGE % Self::EDGE,
        );
        ChunkPos(self.0 * Self::EDGE + local)
    }

    /// File name of the region, its coordinates and the `region` extension.
    fn file_name(self) -> String {
        format!("{}.{}.{}.region", self.0.x, self.0.y, self.0.z)
    }

    /// The region a file is named after, `None` for other files.
    fn parse(name: &str) -> Option<Self> {
        let mut parts = name.strip_suffix(".region")?.split('.');
        let mut next = || parts.next()?.parse().ok();
        let pos = IVec3::new(next()?, next()?, next()?);
        parts.next().is_none().then_some(Self(pos))
    }

    /// Reads the table of a region file: each stored slot with its offset and length.
    fn table(
        reader: &mut impl Read,
    ) -> Result<BTreeMap<u16, (u32, u32)>, SaveError> {
        let mut magic = [0; 4];
        reader.read_exact(&mut magic)?;
        let version = reader.u16_le()?;
        if magic != Self::MAGIC || version != Self::VERSION {
            return Err(SaveError::Corrupt(format!(
                "not a version {} region file",
                Self::VERSION
            )));
        }
        let count = reader.u16_le()?;
        (0..count)
            .map(|_| {
                Ok((reader.u16_le()?, (reader.u32_le()?, reader.u32_le()?)))
            })
            .collect()
    }
}

/// The region files of one world.
pub(crate) struct RegionStore {
    dir: PathBuf,
    // Background writers must hold the same lock even if the ECS world is dropped.
    pub(super) writer: Option<File>,
}

impl RegionStore {
    /// Region files in `dir`, which need not exist yet.
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir, writer: None }
    }

    /// Links immutable region files into a snapshot; writes always replace whole files.
    pub(super) fn snapshot_into(
        &self,
        dest: &std::path::Path,
    ) -> Result<(), SaveError> {
        fs::create_dir_all(dest)?;
        if self.dir.try_exists()? {
            for entry in fs::read_dir(&self.dir)? {
                let entry = entry?;
                if entry
                    .file_name()
                    .to_str()
                    .and_then(RegionPos::parse)
                    .is_some()
                {
                    fs::hard_link(entry.path(), dest.join(entry.file_name()))?;
                }
            }
        }
        File::open(dest)?.sync_all()?;
        Ok(())
    }

    /// Compressed bytes of chunk `pos`, or `None` when it was never saved.
    pub(crate) fn read(
        &self,
        pos: ChunkPos,
    ) -> Result<Option<Vec<u8>>, SaveError> {
        let path = self.dir.join(RegionPos::from(pos).file_name());
        let mut file = match File::open(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(None);
            },
            // Buffered, since the table is read a few bytes at a time.
            file => BufReader::new(file?),
        };
        let Some(&(offset, len)) =
            RegionPos::table(&mut file)?.get(&RegionPos::slot(pos))
        else {
            return Ok(None);
        };
        file.seek(SeekFrom::Start(u64::from(offset)))?;
        let mut blob = vec![0; len as usize];
        file.read_exact(&mut blob)?;
        Ok(Some(blob))
    }

    /// Replaces or adds the chunks in `blobs`, keyed by slot, and keeps the rest of the
    /// region. The new file replaces the old one only once completely written.
    pub(crate) fn write(
        &self,
        region: RegionPos,
        blobs: &BTreeMap<u16, Vec<u8>>,
    ) -> Result<(), SaveError> {
        let path = self.dir.join(region.file_name());
        let old = match fs::read(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            old => old?,
        };
        let mut chunks: BTreeMap<u16, &[u8]> = BTreeMap::new();
        if !old.is_empty() {
            for (slot, (offset, len)) in RegionPos::table(&mut old.as_slice())?
            {
                let start = offset as usize;
                let blob =
                    old.get(start..start + len as usize).ok_or_else(|| {
                        SaveError::Corrupt(format!(
                            "region {} entry {} lies past the end",
                            region.file_name(),
                            slot
                        ))
                    })?;
                chunks.insert(slot, blob);
            }
        }
        for (slot, blob) in blobs {
            chunks.insert(*slot, blob);
        }
        let table = 8 + chunks.len() * RegionPos::ENTRY;
        let mut out = Vec::with_capacity(
            table + chunks.values().map(|blob| blob.len()).sum::<usize>(),
        );
        out.extend_from_slice(&RegionPos::MAGIC);
        out.extend_from_slice(&RegionPos::VERSION.to_le_bytes());
        // A region has EDGE³ = 512 slots.
        out.extend_from_slice(&(chunks.len() as u16).to_le_bytes());
        let mut offset = table;
        for (slot, blob) in &chunks {
            let (start, len) =
                (u32::try_from(offset), u32::try_from(blob.len()));
            let (Ok(start), Ok(len)) = (start, len) else {
                return Err(SaveError::Corrupt(format!(
                    "region {} exceeds 4 GiB",
                    region.file_name()
                )));
            };
            out.extend_from_slice(&slot.to_le_bytes());
            out.extend_from_slice(&start.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            offset += blob.len();
        }
        for blob in chunks.values() {
            out.extend_from_slice(blob);
        }
        fs::create_dir_all(&self.dir)?;
        super::replace_file(&path, &out)
    }

    /// Every chunk stored in the region files.
    pub(crate) fn scan(&self) -> Result<HashSet<ChunkPos>, SaveError> {
        let entries = match fs::read_dir(&self.dir) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(HashSet::new());
            },
            entries => entries?,
        };
        let mut saved = HashSet::new();
        for entry in entries {
            let entry = entry?;
            let Some(region) =
                entry.file_name().to_str().and_then(RegionPos::parse)
            else {
                continue;
            };
            let table = RegionPos::table(&mut BufReader::new(File::open(
                entry.path(),
            )?))?;
            saved.extend(table.keys().map(|&slot| region.chunk(slot)));
        }
        Ok(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Slots map back to their chunks, including negative regions.
    #[test]
    fn slots_round_trip() {
        for pos in [IVec3::ZERO, IVec3::new(-1, -4, 9), IVec3::new(17, 7, -33)]
        {
            let pos = ChunkPos(pos);
            assert_eq!(RegionPos::from(pos).chunk(RegionPos::slot(pos)), pos);
        }
        let region = RegionPos(IVec3::new(-2, 0, 3));
        assert_eq!(RegionPos::parse(&region.file_name()), Some(region));
        assert_eq!(RegionPos::parse("1.2.region.tmp"), None);
    }

    /// Writing some chunks keeps the others; a damaged table is an error, not a panic.
    #[test]
    fn writes_merge_into_the_region() {
        let dir = std::env::temp_dir()
            .join(format!("voxel-region-test-{}", std::process::id()));
        let store = RegionStore::new(dir.clone());
        let (a, b) =
            (ChunkPos(IVec3::new(1, 2, 3)), ChunkPos(IVec3::new(0, 0, 7)));
        let region = RegionPos::from(a);
        let blobs = |entries: &[(ChunkPos, &[u8])]| {
            entries
                .iter()
                .map(|(pos, blob)| (RegionPos::slot(*pos), blob.to_vec()))
                .collect()
        };
        store
            .write(region, &blobs(&[(a, b"first"), (b, b"second")]))
            .unwrap();
        store.write(region, &blobs(&[(a, b"again")])).unwrap();
        assert_eq!(store.read(a).unwrap().as_deref(), Some(&b"again"[..]));
        assert_eq!(store.read(b).unwrap().as_deref(), Some(&b"second"[..]));
        assert_eq!(store.read(ChunkPos(IVec3::ONE)).unwrap(), None);
        assert_eq!(store.scan().unwrap(), HashSet::from([a, b]));
        fs::write(dir.join(region.file_name()), b"VHRG\x01\x00\x05").unwrap();
        assert!(matches!(store.read(a), Err(SaveError::Io(_))));
        fs::remove_dir_all(dir).unwrap();
    }
}
