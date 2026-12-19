//! Region files: the saved chunks of an 8×8×8 block of chunk positions in one file, each
//! compressed on its own so that reading one chunk skips the others.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{
    self, BufReader, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write,
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;
use voxel_chunk::{Chunk, ChunkPos};

use super::{ChunkCodec, Directory, Kind, ReadLe, SaveError};

/// Exact on-disk bytes of each canonical, world-relative path in one generation.
pub(super) type RegionInventory = BTreeMap<String, RegionDigest>;

/// Each saved slot maps to its packed byte offset and compressed length.
type SlotTable = BTreeMap<u16, (u32, u32)>;

/// Include the packed table in the digest so an intact blob cannot change slots.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RegionDigest {
    length: u64,
    blake3: String,
}

impl From<blake3::Hasher> for RegionDigest {
    /// Bind the length to the same stream that supplied the checksum.
    fn from(hash: blake3::Hasher) -> Self {
        Self {
            length: hash.count(),
            blake3: hash.finalize().to_hex().to_string(),
        }
    }
}

impl RegionDigest {
    /// Hash an already buffered prefix and the remaining compressed bytes in one pass.
    fn read(file: &mut impl Read, prefix: &[u8]) -> Result<Self, SaveError> {
        let mut hash = blake3::Hasher::new();
        hash.update(prefix).update_reader(file)?;
        Ok(hash.into())
    }

    /// Validate the length, digest and slot table through one handle before indexing the file.
    fn verify(
        &self,
        entry: &fs::DirEntry,
        region: RegionPos,
    ) -> Result<SlotTable, SaveError> {
        if !entry.file_type()?.is_file() {
            return Err(SaveError::Corrupt(
                "expected a regular region file".into(),
            ));
        }
        let mut file = super::open_regular(&entry.path())?;
        let version = FileVersion::read(&file)?;
        let length = match version {
            Some(version) => version.length,
            None => file.metadata()?.len(),
        };
        if length != self.length {
            return Err(SaveError::Corrupt(format!(
                "region length {length}, expected {} bytes",
                self.length
            )));
        }
        // Retain at most 5,128 bytes, so the index uses exactly the table we hashed.
        // Reading it again after verification would leave a second chance for a change.
        let mut buffer = [0; RegionPos::MAX_TABLE];
        let (prefix, _) = buffer
            .split_at_mut(length.min(RegionPos::MAX_TABLE as u64) as usize);
        file.read_exact(prefix)?;
        if Self::read(&mut file, prefix)? != *self {
            return Err(SaveError::Corrupt("BLAKE3 checksum mismatch".into()));
        }
        let slots = region.parse_table(&mut &*prefix, length)?;
        // A cold checksum alone cannot prove registry compatibility for a later publish.
        if FileVersion::read(&file)? != version {
            return Err(SaveError::Corrupt(
                "region changed during verification".into(),
            ));
        }
        Ok(slots)
    }
}

/// Hash the exact sequential bytes being decoded, including the original table order.
struct RegionReader<'a> {
    file: &'a mut File,
    hash: blake3::Hasher,
}

impl Read for RegionReader<'_> {
    /// Feed only bytes actually returned by the underlying file, before buffering.
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read(bytes)?;
        self.hash.update(bytes.split_at(read).0);
        Ok(read)
    }
}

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
    /// The full index prefix has a fixed bound regardless of payload size.
    const MAX_TABLE: usize = Self::HEADER + Self::SLOTS as usize * Self::ENTRY;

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
    fn from_name(name: &std::ffi::OsStr) -> Result<Option<Self>, SaveError> {
        if Path::new(name)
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
    ) -> Result<SlotTable, SaveError> {
        // Random-access restore and merge can read just the live file's table.
        let size = reader.get_ref().metadata()?.len();
        self.parse_table(reader, size)
    }

    /// Apply identical range checks to a live reader or a verified checkpoint prefix.
    fn parse_table(
        self,
        reader: &mut impl Read,
        size: u64,
    ) -> Result<SlotTable, SaveError> {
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

    /// Hash and decode an untrusted file once, in physical order even for reordered tables.
    fn decode_and_digest(
        self,
        file: &mut File,
        codec: &ChunkCodec<'_>,
        blob: &mut Vec<u8>,
    ) -> Result<(SlotTable, RegionDigest), SaveError> {
        let length = file.metadata()?.len();
        let mut input = BufReader::new(RegionReader {
            file,
            hash: blake3::Hasher::new(),
        });
        let slots = self.parse_table(&mut input, length)?;
        // parse_table guarantees contiguous offsets, but the BTreeMap is keyed by slot.
        let mut physical: Vec<_> = slots.iter().collect();
        physical.sort_unstable_by_key(|(_, (offset, _))| *offset);
        for (&slot, &(_, len)) in physical {
            blob.resize(len as usize, 0);
            input.read_exact(blob)?;
            codec.decode(blob).map_err(|error| {
                SaveError::Corrupt(format!(
                    "cannot publish saved edit {:?}: {error}",
                    self.chunk(slot).0
                ))
            })?;
        }
        let digest = RegionDigest::from(input.into_inner().hash);
        if digest.length != length {
            return Err(SaveError::Corrupt(format!(
                "region {} changed during verification",
                self.file_name()
            )));
        }
        Ok((slots, digest))
    }

    /// Assign packed output offsets independently of the old file layout.
    fn header(self, slots: &SlotTable) -> Result<Vec<u8>, SaveError> {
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

/// A restored mtime cannot hide a rewrite from a pre-link ctime check.
#[derive(Clone, Copy, Eq, PartialEq, TypedBuilder)]
struct FileVersion {
    identity: (u64, u64),
    modified: (i64, i64),
    changed: (i64, i64),
    length: u64,
    links: u64,
}

impl FileVersion {
    /// Use the opened handle so renamed files cannot transfer trust to different bytes.
    fn read(file: &File) -> io::Result<Option<Self>> {
        Ok(Self::sample(&file.metadata()?))
    }

    /// Use the same version for pre-link checks, decoding and the final path lookup.
    #[cfg(unix)]
    fn sample(meta: &fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        Some(
            Self::builder()
                .identity((meta.dev(), meta.ino()))
                .modified((meta.mtime(), meta.mtime_nsec()))
                .changed((meta.ctime(), meta.ctime_nsec()))
                .length(meta.len())
                .links(meta.nlink())
                .build(),
        )
    }

    /// Platforms without stable identity always use the sequential decode and digest pass.
    #[cfg(not(unix))]
    fn sample(_meta: &fs::Metadata) -> Option<Self> {
        None
    }

    /// Advance a proof only across our own observed link-count change on the same inode.
    fn relink(
        &mut self,
        before: Option<Self>,
        after: Option<Self>,
        delta: i64,
    ) -> bool {
        let Some(after) = after else { return false };
        if before != Some(*self)
            || self.identity != after.identity
            || self.modified != after.modified
            || self.length != after.length
            || self.links.checked_add_signed(delta) != Some(after.links)
            // Coarse timestamps cannot distinguish two changes in the same tick.
            || self.changed >= after.changed || after.changed.1 == 0
        {
            return false;
        }
        *self = after;
        true
    }
}

/// A reusable digest always certifies a complete decode with this writer's registry.
type VerifiedFiles = HashMap<RegionPos, (FileVersion, RegionDigest)>;

/// Only the owner of the current candidate holds the proofs that can validate it.
#[derive(Default)]
struct Verification {
    initial: Option<std::thread::JoinHandle<VerifiedFiles>>,
    files: VerifiedFiles,
}

/// The region files of one world.
pub(crate) struct RegionStore {
    dir: PathBuf,
    // Background writers must hold the same lock even if the ECS world is dropped.
    pub(super) writer: Option<super::checkpoint::CheckpointWriter>,
    verification: Mutex<Verification>,
}

impl RegionStore {
    /// Region files in `dir`, which need not exist yet.
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            writer: None,
            verification: Mutex::default(),
        }
    }

    /// Verify every published file against the manifest before trusting any edit index.
    pub(super) fn open_published(
        &mut self,
        generation: u64,
        inventory: &RegionInventory,
    ) -> Result<HashSet<ChunkPos>, SaveError> {
        let prefix = format!("checkpoints/g{generation}/regions");
        let mut pending: BTreeMap<_, _> = inventory.iter().collect();
        let mut saved = HashSet::new();
        let entries = fs::read_dir(&self.dir).map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                SaveError::Corrupt(format!("missing directory {prefix}"))
            } else {
                SaveError::Corrupt(format!("cannot open {prefix}: {error}"))
            }
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                SaveError::Corrupt(format!("cannot read {prefix}: {error}"))
            })?;
            // Derive paths only from canonical directory entries. Never follow a
            // manifest path into working/, another generation or outside the save.
            let Some(region) = RegionPos::from_name(&entry.file_name())
                .map_err(|error| {
                    SaveError::Corrupt(format!("{prefix}: {error}"))
                })?
            else {
                continue;
            };
            let path = format!("{prefix}/{}", region.file_name());
            let expected = pending.remove(&path).ok_or_else(|| {
                SaveError::Corrupt(format!("unlisted region {path}"))
            })?;
            let slots = expected.verify(&entry, region).map_err(|error| {
                // Keep the filename visible without duplicating the corruption prefix.
                let reason = match error {
                    SaveError::Corrupt(reason) => reason,
                    error => error.to_string(),
                };
                SaveError::Corrupt(format!("{path}: {reason}"))
            })?;
            saved.extend(slots.into_keys().map(|slot| region.chunk(slot)));
        }
        if let Some((path, _)) = pending.first_key_value() {
            return Err(SaveError::Corrupt(format!(
                "checkpoint g{generation} is missing region {path}"
            )));
        }
        Ok(saved)
    }

    /// Warm the cache on the immutable source while the server begins streaming working files.
    #[cfg(unix)]
    pub(super) fn verify_in_background(
        &mut self,
        source: std::sync::Arc<Self>,
        registry: std::sync::Arc<voxel_block::BlockRegistry>,
    ) -> io::Result<()> {
        // An opened manifest has passed its checksum, but only a full registry decode
        // can establish reusable trust for the working files.
        let checks = self
            .verification
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Direct WorldSave callers need not have initialized a Bevy pool. A dedicated
        // worker also cannot deadlock behind a publisher on a single-threaded I/O pool.
        let task = std::thread::Builder::new()
            .name("region-verification".into())
            .spawn(move || {
                let mut files = HashMap::new();
                let codec = ChunkCodec { registry: &registry };
                if let Err(error) = source.scan_checked(Some((&mut files, codec)), |_, _| {}) {
                    // A repair may already be available. Only reuse successful checks.
                    tracing::warn!(
                        "could not finish verifying inherited regions in {}: {}",
                        source.dir.display(),
                        error
                    );
                }
                files
            })?;
        checks.initial = Some(task);
        Ok(())
    }

    /// Check the exact staged links and build the manifest from those same handles.
    pub(super) fn verify_candidate(
        &self,
        codec: ChunkCodec<'_>,
        generation: u64,
    ) -> Result<(HashSet<ChunkPos>, RegionInventory), SaveError> {
        let mut checks = self
            .verification
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut inventory = RegionInventory::new();
        let staged = self.scan_checked(
            Some((&mut checks.files, codec)),
            |region, digest| {
                inventory.insert(
                    format!(
                        "checkpoints/g{generation}/regions/{}",
                        region.file_name()
                    ),
                    digest,
                );
            },
        )?;
        Ok((staged, inventory))
    }

    /// Recheck names and versions after staging metadata, without a second payload pass.
    pub(super) fn confirm_candidate(
        &self,
        generation: u64,
        inventory: &RegionInventory,
    ) -> Result<(), SaveError> {
        let checks = self
            .verification
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut count = 0;
        for name in self.directory()?.names()? {
            let Some(region) = RegionPos::from_name(&name)? else {
                continue;
            };
            let path = format!(
                "checkpoints/g{generation}/regions/{}",
                region.file_name()
            );
            let digest = inventory.get(&path).ok_or_else(|| {
                SaveError::Corrupt(format!("unregistered region {path}"))
            })?;
            let metadata = Kind::File.require(&self.dir.join(name))?;
            let verified =
                checks.files.get(&region).map(|(version, _)| *version);
            if metadata.len() != digest.length
                || FileVersion::sample(&metadata) != verified
            {
                return Err(SaveError::Corrupt(format!(
                    "region {path} changed after staging"
                )));
            }
            count += 1;
        }
        if count != inventory.len() {
            return Err(SaveError::Corrupt(format!(
                "checkpoint g{generation} lost a staged region"
            )));
        }
        Ok(())
    }

    /// Move the proofs into the candidate before linking. Any failed publish drops them.
    pub(super) fn snapshot_into(
        &self,
        dest: &Directory,
    ) -> Result<Self, SaveError> {
        let mut checks = std::mem::take(
            &mut *self
                .verification
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        // Joining first prevents our own hard links racing the initial ctime checks.
        if let Some(task) = checks.initial.take() {
            checks.files = task.join().map_err(|_panic| {
                io::Error::other("region verification worker panicked")
            })?;
        }
        let mut snapshot = Self::new(dest.path.clone());
        let verified = snapshot
            .verification
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if Kind::Directory.present(&self.dir)? {
            let source = self.directory()?;
            for name in source.names()? {
                let Some(region) = RegionPos::from_name(&name)? else {
                    // Cold open requires a flat working directory. Reject stray directories
                    // and links before publishing a generation that could not be reopened.
                    Kind::File.require(&source.path.join(name))?;
                    continue;
                };
                if let Some((mut version, digest)) =
                    checks.files.remove(&region)
                {
                    // Sample the old ctime before linkat overwrites it. Recheck through
                    // the same handle and compare with the actual staged handle at scan.
                    let file = source.file(&name)?;
                    let before = FileVersion::read(&file)?;
                    source.link(&name, dest)?;
                    if version.relink(before, FileVersion::read(&file)?, 1) {
                        verified.files.insert(region, (version, digest));
                    }
                } else {
                    source.link(&name, dest)?;
                }
            }
        }
        dest.sync()?;
        Ok(snapshot)
    }

    /// Only a successful manifest and directory sync may return candidate proofs to the writer.
    pub(super) fn accept(&self, candidate: Self) {
        *self
            .verification
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = candidate
            .verification
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }

    /// Rebase a verified link only if pruning actually unlinked that exact inode.
    pub(super) fn unlink(
        &self,
        parent: &Directory,
        name: &std::ffi::OsStr,
    ) -> Result<(), SaveError> {
        let Some(region) = name.to_str().and_then(RegionPos::parse) else {
            return parent.remove(name, Kind::File);
        };
        let mut checks = self
            .verification
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some((version, _)) = checks.files.get_mut(&region) else {
            return parent.remove(name, Kind::File);
        };
        let file = parent.file(name)?;
        let before = FileVersion::read(&file)?;
        parent.remove(name, Kind::File)?;
        // A superseded copy-on-write file has no effect on the current inode's ctime.
        if before == Some(*version)
            && !version.relink(before, FileVersion::read(&file)?, -1)
        {
            checks.files.remove(&region);
        }
        Ok(())
    }

    /// Recheck both managed ancestors before reading or replacing a live working file.
    fn directory(&self) -> Result<Directory, SaveError> {
        if self.writer.is_some() {
            let parent = self.dir.parent().ok_or_else(|| {
                io::Error::other("missing checkpoints directory")
            })?;
            return Directory::open(parent)?.child("working".as_ref());
        }
        Directory::open(&self.dir)
    }

    /// Compressed bytes of chunk `pos`, or `None` when it was never saved.
    pub(crate) fn read(
        &self,
        pos: ChunkPos,
    ) -> Result<Option<Vec<u8>>, SaveError> {
        let region = RegionPos::from(pos);
        let path = self.dir.join(region.file_name());
        if !Kind::File.present(&path)? {
            return Ok(None);
        }
        // Keep the checked directory pinned while resolving the region name.
        let mut file = BufReader::new(
            self.directory()?.file(region.file_name().as_ref())?,
        );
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

    /// Read back a known edit with the same presence and codec checks for streaming and publication.
    pub(super) fn read_edit(
        &self,
        pos: ChunkPos,
        codec: &ChunkCodec<'_>,
    ) -> Result<Chunk, SaveError> {
        // An indexed slot cannot fall back to natural terrain if its file or entry disappears.
        let blob = self.read(pos)?.ok_or_else(|| {
            SaveError::Corrupt("indexed edit is missing from its region".into())
        })?;
        codec.decode(&blob)
    }

    /// Replaces or adds the chunks in `blobs`, keyed by slot, and keeps the rest of the
    /// region. The new file replaces the old one only once completely written.
    pub(crate) fn write(
        &self,
        region: RegionPos,
        blobs: &BTreeMap<u16, Vec<u8>>,
    ) -> Result<(), SaveError> {
        // Only an uncoordinated first write may create the loose region folder.
        if self.writer.is_none() {
            fs::create_dir_all(&self.dir)?;
        }
        let directory = self.directory()?;
        let name = region.file_name();
        let mut old = if Kind::File.present(&directory.path.join(&name))? {
            Some(BufReader::new(directory.file(name.as_ref())?))
        } else {
            None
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
        // The staged decoder now hashes the actual candidate stream; a temporary
        // file's pre-rename ctime cannot safely certify the installed replacement.
        directory.replace_with(name.as_ref(), |file| {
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
        // Before the first checkpoint, standalone worlds have only loose region tables.
        self.scan_checked(None, |_, _| {})
    }

    /// Index each table once, checking staged payloads before replacing a good checkpoint.
    fn scan_checked(
        &self,
        mut checkpoint: Option<(&mut VerifiedFiles, ChunkCodec<'_>)>,
        mut record: impl FnMut(RegionPos, RegionDigest),
    ) -> Result<HashSet<ChunkPos>, SaveError> {
        let entries = match fs::read_dir(&self.dir) {
            // Only a new world may have no region directory. A staged one must exist.
            Err(error)
                if checkpoint.is_none()
                    && error.kind() == ErrorKind::NotFound =>
            {
                return Ok(HashSet::new());
            },
            entries => entries?,
        };
        let mut saved = HashSet::new();
        let mut blob = Vec::new();
        for entry in entries {
            let entry = entry?;
            let Some(region) = RegionPos::from_name(&entry.file_name())? else {
                continue;
            };
            // Even loose regions may later become the source of a hard-linked snapshot.
            Kind::File.require(&entry.path())?;
            let mut file = super::open_regular(&entry.path())?;
            let slots = if let Some((files, codec)) = &mut checkpoint {
                let version = FileVersion::read(&file)?;
                let cached = files
                    .get(&region)
                    .filter(|(known, _)| Some(*known) == version);
                let (slots, digest) = if let Some((_, digest)) = cached {
                    let length = file.metadata()?.len();
                    (
                        region.parse_table(
                            &mut BufReader::new(&mut file),
                            length,
                        )?,
                        digest.clone(),
                    )
                } else {
                    region.decode_and_digest(&mut file, codec, &mut blob)?
                };
                if slots.is_empty() {
                    return Err(SaveError::Corrupt(format!(
                        "unregistered empty region {}",
                        entry.path().display()
                    )));
                }
                if let Some(version) = version {
                    if FileVersion::read(&file)? != Some(version) {
                        return Err(SaveError::Corrupt(format!(
                            "region {} changed during verification",
                            region.file_name()
                        )));
                    }
                    files.insert(region, (version, digest.clone()));
                }
                record(region, digest);
                slots
            } else {
                region.table(&mut BufReader::new(file))?
            };
            saved.extend(slots.into_keys().map(|slot| region.chunk(slot)));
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
                    store.snapshot_into(&Directory::open(&dir).unwrap()),
                    Err(SaveError::Corrupt(_))
                ));
            }
            fs::remove_file(path).unwrap();
        }
        // The lowest and highest world layers are writable, but the layers just
        // outside them are refused whether or not they share an edge region.
        let bottom = ChunkPos(IVec3::Y * ChunkPos::MIN_Y);
        let top = ChunkPos(IVec3::Y * (ChunkPos::MAX_Y - 1));
        for edge in [bottom, top] {
            store
                .write(
                    RegionPos::from(edge),
                    &BTreeMap::from([(RegionPos::slot(edge), vec![7])]),
                )
                .unwrap();
        }
        assert_eq!(store.scan().unwrap(), HashSet::from([bottom, top]));
        for (edge, outside) in [(bottom, -IVec3::Y), (top, IVec3::Y)] {
            let outside = ChunkPos(edge.0 + outside);
            assert!(!outside.in_world());
            assert!(matches!(
                store.write(
                    RegionPos::from(outside),
                    &BTreeMap::from([(RegionPos::slot(outside), vec![1])])
                ),
                Err(SaveError::Corrupt(_))
            ));
            assert_eq!(store.read(edge).unwrap(), Some(vec![7]));
        }
        // A rejected write must not leave a region file for scan to find.
        assert_eq!(store.scan().unwrap(), HashSet::from([bottom, top]));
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
