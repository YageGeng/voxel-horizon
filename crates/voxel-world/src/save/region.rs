//! Region files: the saved chunks of an 8×8×8 block of chunk positions in one file, each
//! compressed on its own so that reading one chunk skips the others.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{
    self, BufReader, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write,
};
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use voxel_chunk::ChunkPos;

use super::{ChunkCodec, ReadLe, SaveError};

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
    const SLOTS: u16 = Self::EDGE.pow(3) as u16;
    /// Bytes before the table entries: magic, version and count.
    const HEADER: usize = 8;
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

    /// Discovery and checkpoint linking must agree with the exact path
    /// used by read and write. Never index an alias that restore would miss.
    fn from_entry(entry: &fs::DirEntry) -> Result<Option<Self>, SaveError> {
        let name = entry.file_name();
        if Path::new(&name)
            .extension()
            .is_none_or(|ext| ext != "region")
        {
            return Ok(None);
        }
        let region = name
            .to_str()
            .and_then(Self::parse)
            .filter(|pos| name == pos.file_name().as_str())
            .ok_or_else(|| {
                SaveError::Corrupt(format!("invalid region file name {name:?}"))
            })?;
        // Validate multiplication before expanding a slot from disk.
        if region.0.min_element() < i32::MIN / Self::EDGE
            || region.0.max_element() > i32::MAX / Self::EDGE
        {
            return Err(SaveError::Corrupt(format!(
                "region {name:?} exceeds the chunk coordinate range"
            )));
        }
        Ok(Some(region))
    }

    /// Boundary regions can straddle the world floor. Validate the actual
    /// slot rather than accepting or rejecting the entire vertical stack.
    fn contains(self, slot: u16) -> bool {
        slot < Self::SLOTS && self.chunk(slot).in_world()
    }

    /// Reads the table of a region file: each stored slot with its offset and length.
    fn table(
        self,
        reader: &mut BufReader<File>,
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
        if count > Self::SLOTS {
            return Err(SaveError::Corrupt(format!(
                "invalid region slot count {count}"
            )));
        }
        let size = reader.get_ref().metadata()?.len();
        // Writers pack blobs contiguously in table order. Validate every range
        // before a read, directory scan or checkpoint rewrite can use the table.
        let mut next = (Self::HEADER + usize::from(count) * Self::ENTRY) as u64;
        let mut slots = BTreeMap::new();
        for _ in 0..count {
            let slot = reader.u16_le()?;
            let offset = reader.u32_le()?;
            let len = reader.u32_le()?;
            let end = u64::from(offset) + u64::from(len);
            if !self.contains(slot)
                || u64::from(offset) != next
                || !(1..=ChunkCodec::BLOB_LIMIT).contains(&(len as usize))
                || end > size
                || slots.insert(slot, (offset, len)).is_some()
            {
                return Err(SaveError::Corrupt(format!(
                    "invalid slot {slot} in {}, offset {offset}, length {len}, file size {size}",
                    self.file_name()
                )));
            }
            next = end;
        }
        if next != size {
            return Err(SaveError::Corrupt(
                "unreferenced data at end of region".into(),
            ));
        }
        Ok(slots)
    }

    /// Assign packed output offsets independently of the old file layout.
    fn header(
        self,
        slots: &BTreeMap<u16, (u32, u32)>,
    ) -> Result<Vec<u8>, SaveError> {
        let table = Self::HEADER + slots.len() * Self::ENTRY;
        let mut header = Vec::with_capacity(table);
        header.extend_from_slice(&Self::MAGIC);
        header.extend_from_slice(&Self::VERSION.to_le_bytes());
        header.extend_from_slice(&(slots.len() as u16).to_le_bytes());
        let mut offset = table as u32;
        for (&slot, &(_, len)) in slots {
            header.extend_from_slice(&slot.to_le_bytes());
            header.extend_from_slice(&offset.to_le_bytes());
            header.extend_from_slice(&len.to_le_bytes());
            offset = offset.checked_add(len).ok_or_else(|| {
                SaveError::Corrupt(format!(
                    "region {} exceeds 4 GiB",
                    self.file_name()
                ))
            })?;
        }
        Ok(header)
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
    pub(super) fn snapshot_into(&self, dest: &Path) -> Result<(), SaveError> {
        fs::create_dir_all(dest)?;
        if self.dir.try_exists()? {
            for entry in fs::read_dir(&self.dir)? {
                let entry = entry?;
                if RegionPos::from_entry(&entry)?.is_some() {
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
        let region = RegionPos::from(pos);
        let path = self.dir.join(region.file_name());
        let mut file = match File::open(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(None);
            },
            // Buffered, since the table is read a few bytes at a time.
            file => BufReader::new(file?),
        };
        let Some(&(offset, len)) =
            region.table(&mut file)?.get(&RegionPos::slot(pos))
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
        let mut old = match File::open(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            file => Some(BufReader::new(file?)),
        };
        let mut slots = old
            .as_mut()
            .map(|reader| region.table(reader))
            .transpose()?
            .unwrap_or_default();
        for (&slot, blob) in blobs {
            if !region.contains(slot)
                || !(1..=ChunkCodec::BLOB_LIMIT).contains(&blob.len())
            {
                return Err(SaveError::Corrupt(format!(
                    "invalid region output slot {slot}, length {}",
                    blob.len()
                )));
            }
            // A zero source offset denotes a replacement supplied by this batch.
            slots.insert(slot, (0, blob.len() as u32));
        }
        let header = region.header(&slots)?;
        fs::create_dir_all(&self.dir)?;
        // A large old file must never become a single in-memory allocation.
        super::replace_with(&path, |file| {
            let mut output = BufWriter::new(file);
            output.write_all(&header)?;
            let mut entries = slots.into_iter().peekable();
            while let Some((slot, (start, len))) = entries.next() {
                if let Some(blob) = blobs.get(&slot) {
                    output.write_all(blob)?;
                    continue;
                }
                let input = old.as_mut().ok_or_else(|| {
                    SaveError::Corrupt(format!(
                        "missing source for region slot {slot}"
                    ))
                })?;
                // Adjacent output slots need not be adjacent in the source.
                // Extend only through matching byte offsets. A replacement
                // has offset zero, which can never follow a stored body.
                let start = u64::from(start);
                let mut end = start + u64::from(len);
                while let Some((_, (_, next_len))) = entries
                    .next_if(|(_, (offset, _))| u64::from(*offset) == end)
                {
                    end += u64::from(next_len);
                }
                input.seek(SeekFrom::Start(start))?;
                let size = end - start;
                if io::copy(&mut input.take(size), &mut output)? != size {
                    return Err(SaveError::Corrupt(format!(
                        "truncated region data starting at slot {slot}"
                    )));
                }
            }
            output.flush()?;
            Ok(())
        })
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
            let Some(region) = RegionPos::from_entry(&entry)? else {
                continue;
            };
            let table =
                region.table(&mut BufReader::new(File::open(entry.path())?))?;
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

    /// Reject entries targeting the directory, missing bytes or another slot's data.
    #[test]
    fn invalid_region_addresses_are_rejected_before_loading_chunks() {
        let dir = std::env::temp_dir()
            .join(format!("voxel-region-invalid-{}", std::process::id()));
        let store = RegionStore::new(dir.clone());
        let pos = ChunkPos(IVec3::ZERO);
        let region = RegionPos::from(pos);
        let path = dir.join(region.file_name());
        fs::create_dir_all(&dir).unwrap();
        for (slot, offset, length) in
            [(0u16, 0u32, 2u32), (0, 18, 9), (512, 18, 1)]
        {
            let mut file = b"VHRG\x01\x00\x01\x00".to_vec();
            file.extend(slot.to_le_bytes());
            file.extend(offset.to_le_bytes());
            file.extend(length.to_le_bytes());
            file.push(7);
            fs::write(&path, file).unwrap();
            assert!(matches!(store.read(pos), Err(SaveError::Corrupt(_))));
            assert!(matches!(store.scan(), Err(SaveError::Corrupt(_))));
            assert!(matches!(
                store.write(region, &BTreeMap::new()),
                Err(SaveError::Corrupt(_))
            ));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// Even a well-formed directory cannot address a chunk outside signed coordinates.
    #[test]
    fn region_filenames_cannot_wrap_chunk_coordinates() {
        let dir = std::env::temp_dir()
            .join(format!("voxel-region-coordinate-{}", std::process::id()));
        let store = RegionStore::new(dir.clone());
        let valid = RegionPos(IVec3::ZERO);
        let blobs = BTreeMap::from([(0, vec![1])]);
        for coordinate in [i32::MIN, i32::MAX] {
            store.write(valid, &blobs).unwrap();
            let path = dir.join(format!("{coordinate}.0.0.region"));
            fs::rename(dir.join(valid.file_name()), &path).unwrap();
            assert!(matches!(store.scan(), Err(SaveError::Corrupt(_))));
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// A successful scan must only advertise reachable, canonical records.
    #[test]
    fn scan_rejects_aliases_and_out_of_world_slots() {
        let dir = std::env::temp_dir()
            .join(format!("voxel-region-alias-{}", std::process::id()));
        let store = RegionStore::new(dir.clone());
        let origin = RegionPos(IVec3::ZERO);
        for name in [
            "00.0.0.region",
            "+0.0.0.region",
            "-0.0.0.region",
            "2147483648.0.0.region",
            "0.200.0.region",
            "8388608.0.0.region",
            "0.-1.0.region",
        ] {
            store
                .write(origin, &BTreeMap::from([(0, vec![1])]))
                .unwrap();
            let path = dir.join(name);
            fs::rename(dir.join(origin.file_name()), &path).unwrap();
            assert!(
                matches!(store.scan(), Err(SaveError::Corrupt(_))),
                "{name}"
            );
            if let Some(region) = RegionPos::parse(name)
                && region.file_name() == name
            {
                assert!(matches!(
                    store.read(region.chunk(0)),
                    Err(SaveError::Corrupt(_))
                ));
                assert!(matches!(
                    store.write(region, &BTreeMap::new()),
                    Err(SaveError::Corrupt(_))
                ));
            } else {
                assert!(matches!(
                    store.snapshot_into(&dir.join("snapshot")),
                    Err(SaveError::Corrupt(_))
                ));
            }
            fs::remove_file(path).unwrap();
        }
        // The bottom region is only partially inside the world.
        let bottom = ChunkPos(IVec3::Y * ChunkPos::MIN_Y);
        store
            .write(
                RegionPos::from(bottom),
                &BTreeMap::from([(RegionPos::slot(bottom), vec![7])]),
            )
            .unwrap();
        assert_eq!(store.scan().unwrap(), HashSet::from([bottom]));
        assert_eq!(store.read(bottom).unwrap(), Some(vec![7]));
        assert!(matches!(
            store.write(
                RegionPos::from(bottom),
                &BTreeMap::from([(0, vec![1])])
            ),
            Err(SaveError::Corrupt(_))
        ));
        assert_eq!(store.read(bottom).unwrap(), Some(vec![7]));
        fs::remove_dir_all(dir).unwrap();
    }

    /// Table order describes source bytes. Slot order describes the rewrite.
    #[test]
    fn reordered_slots_keep_their_data_and_truncation_aborts_the_merge() {
        let dir = std::env::temp_dir()
            .join(format!("voxel-region-order-{}", std::process::id()));
        let store = RegionStore::new(dir.clone());
        let region = RegionPos(IVec3::ZERO);
        let path = dir.join(region.file_name());
        fs::create_dir_all(&dir).unwrap();
        let mut bytes = b"VHRG\x01\x00\x03\x00".to_vec();
        for (slot, offset) in [(1u16, 38u32), (2, 39), (0, 40)] {
            bytes.extend(slot.to_le_bytes());
            bytes.extend(offset.to_le_bytes());
            bytes.extend(1u32.to_le_bytes());
        }
        bytes.extend([21, 22, 20]);
        fs::write(&path, &bytes).unwrap();
        let patch = BTreeMap::from([(5, vec![25])]);
        store.write(region, &patch).unwrap();
        for slot in [0, 1, 2, 5] {
            assert_eq!(
                store.read(region.chunk(slot)).unwrap(),
                Some(vec![20 + slot as u8])
            );
        }
        bytes.pop();
        fs::write(&path, &bytes).unwrap();
        assert!(matches!(
            store.write(region, &patch),
            Err(SaveError::Corrupt(_))
        ));
        assert_eq!(fs::read(path).unwrap(), bytes);
        fs::remove_dir_all(dir).unwrap();
    }

    /// A sparse update must produce exactly the same bytes as a fresh write.
    #[test]
    fn merging_contiguous_and_interleaved_slots_preserves_disk_bytes() {
        let dir = std::env::temp_dir()
            .join(format!("voxel-region-runs-{}", std::process::id()));
        let store = RegionStore::new(dir.clone());
        let region = RegionPos(IVec3::ZERO);
        let path = dir.join(region.file_name());
        let mut all: BTreeMap<_, _> = (0..RegionPos::SLOTS)
            .map(|slot| (slot, vec![slot as u8; 128]))
            .collect();
        store.write(region, &all).unwrap();
        for slots in
            [vec![245], vec![0, 1, 2, 511], (1..512).step_by(2).collect()]
        {
            let changes: BTreeMap<_, _> = slots
                .into_iter()
                .map(|slot| (slot, vec![9; usize::from(slot) + 1]))
                .collect();
            store.write(region, &changes).unwrap();
            let merged = fs::read(&path).unwrap();
            fs::remove_file(&path).unwrap();
            all.extend(changes);
            store.write(region, &all).unwrap();
            assert_eq!(fs::read(&path).unwrap(), merged);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// A sparse but in-bounds file must not be a way around the per-chunk budget.
    #[test]
    fn in_bounds_oversized_region_entries_are_rejected() {
        let dir = std::env::temp_dir()
            .join(format!("voxel-region-huge-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let store = RegionStore::new(dir.clone());
        let pos = ChunkPos(IVec3::ZERO);
        let path = dir.join(RegionPos::from(pos).file_name());
        let size = 12 * 1024 * 1024u32;
        let mut header = b"VHRG\x01\x00\x01\x00\x00\x00".to_vec();
        header.extend(18u32.to_le_bytes());
        header.extend(size.to_le_bytes());
        fs::write(&path, header).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(u64::from(size) + 18)
            .unwrap();
        assert!(matches!(store.read(pos), Err(SaveError::Corrupt(_))));
        fs::remove_dir_all(dir).unwrap();
    }
}
