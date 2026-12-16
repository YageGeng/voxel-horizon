//! Immutable startup snapshot of the operator's model archives.

use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{self, Read},
    path::Path,
    sync::Arc,
};

use bevy::prelude::*;
use voxel_net::{NetError, NetServer};
use voxel_protocol::*;
use voxel_ysm::{
    library::Library,
    pack::{Manifest, ModelRead},
};

use crate::{metrics::ServerIo, sessions::ServerSessions};

#[derive(Resource, Default)]
pub(crate) struct YsmCatalogStore {
    entries: Vec<YsmPackEntry>,
    archives: HashMap<PackHash, Arc<[u8]>>,
    builtin_textures: Vec<String>,
}

impl YsmCatalogStore {
    /// Maximum number of public configuration overrides per appearance.
    const MAX_CONFIG_ENTRIES: usize = 64;
    /// Maximum UTF-8 byte length of a public configuration key.
    const MAX_CONFIG_KEY_BYTES: usize = 128;

    /// Snapshots regular zip files in deterministic order before accepting connections.
    pub(crate) fn scan(dir: Option<&Path>) -> io::Result<Self> {
        let mut store = Self {
            builtin_textures: Manifest::parse(include_bytes!(
                "../../../assets/ysm/default/ysm.json"
            ))
            .map_err(io::Error::other)?
            .texture_names(),
            ..Self::default()
        };
        if let Some(dir) = dir {
            let mut files =
                fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
            files.sort_by_key(fs::DirEntry::file_name);
            for file in files {
                let path = file.path();
                if file.file_type()?.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                    && let Err(error) = store.insert(&path)
                {
                    tracing::warn!(
                        "skipping YSM archive {}: {}",
                        path.display(),
                        error
                    );
                }
            }
        }
        Ok(store)
    }

    /// Indexes complete wearable models and ensures the final announcement fits a control frame.
    fn insert(
        &mut self,
        path: &Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let file = fs::File::open(path)?;
        if file.metadata()?.len() > MAX_YSM_PACK_BYTES as u64 {
            return Err("oversized archive".into());
        }
        let mut bytes = Vec::new();
        file.take(MAX_YSM_PACK_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_YSM_PACK_BYTES {
            return Err("oversized archive".into());
        }
        let hash = PackHash(*blake3::hash(&bytes).as_bytes());
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid model filename")?;
        let mut entries = self.entries.clone();
        for entry in Library::archive(path, filename, "en_us").entries {
            let meta = entry.meta?;
            let source = entry.source;
            // Read referenced files as well as metadata so broken archives stay out of the catalog.
            Manifest::parse(&source.manifest()?)?.load(
                &source,
                ModelRead::Wear,
                None,
            )?;
            if meta.textures.is_empty() {
                return Err("model has no textures".into());
            }
            entries.push(
                YsmPackEntry::builder()
                    .model_id(entry.id)
                    .textures(meta.textures)
                    .byte_len(bytes.len() as u32)
                    .pack_hash(hash)
                    .build(),
            );
        }
        if entries.len() == self.entries.len() {
            return Err("archive has no models".into());
        }
        encode_frame(&ControlS2C::YsmCatalog {
            packs: entries.clone(),
        })?;
        self.entries = entries;
        self.archives.entry(hash).or_insert_with(|| bytes.into());
        Ok(())
    }

    /// Advertises only the immutable byte snapshots available for download.
    pub(crate) fn announcement(&self) -> ControlS2C {
        ControlS2C::YsmCatalog {
            packs: self.entries.clone(),
        }
    }

    /// Checks the public settings before broadcasting or restoring them.
    pub(crate) fn allows(&self, appearance: &PlayerAppearanceWire) -> bool {
        let textures = if appearance.model == "default" {
            &self.builtin_textures
        } else if let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.model_id == appearance.model)
        {
            &entry.textures
        } else {
            return false;
        };
        (appearance.texture.is_empty() || textures.contains(&appearance.texture))
            && appearance.config_values.len() <= Self::MAX_CONFIG_ENTRIES
            && appearance.config_values.iter().all(|(key, value)| {
                !key.is_empty() && key.len() <= Self::MAX_CONFIG_KEY_BYTES
                    && !matches!(value, ConfigValueWire::Float(v) if !v.is_finite())
            })
    }

    /// Limits outstanding requests to one cursor per advertised archive and connection.
    pub(crate) fn request(
        &self,
        queue: &mut VecDeque<(PackHash, usize)>,
        hash: PackHash,
    ) {
        if self.archives.contains_key(&hash)
            && !queue.iter().any(|(pending, _)| *pending == hash)
        {
            queue.push_back((hash, 0));
        }
    }

    /// Gives terrain first access to the stream queue and advances at most one slice per peer.
    pub(crate) fn distribute(
        catalog: Res<'_, Self>,
        mut sessions: ResMut<'_, ServerSessions>,
        // Archive slices compete for the same measured bulk queue as terrain.
        mut transport: ServerIo<'_>,
    ) {
        for (&conn, peer) in &mut sessions.peers {
            let Some(session) = &mut peer.session else {
                continue;
            };
            let Some((hash, offset)) = session.transfers.front_mut() else {
                continue;
            };
            let Some(bytes) = catalog.archives.get(hash) else {
                continue;
            };
            let end = (*offset + MAX_YSM_CHUNK_BYTES).min(bytes.len());
            let Some(slice) = bytes.get(*offset..end) else {
                continue;
            };
            let message = StreamS2C::YsmPackChunk {
                pack_hash: *hash,
                offset: *offset as u32,
                total_len: bytes.len() as u32,
                data: slice.to_vec(),
            };
            match transport.send_stream_ref(conn, &message) {
                Ok(()) if end < bytes.len() => *offset = end,
                Ok(()) => {
                    session.transfers.pop_front();
                },
                Err(NetError::Full | NetError::Disconnected) => {},
                Err(error) => {
                    tracing::warn!(
                        "cannot distribute YSM archive on connection {}: {}",
                        conn.0,
                        error
                    );
                    transport.disconnect(conn, "model transfer failed".into());
                },
            }
        }
    }
}
