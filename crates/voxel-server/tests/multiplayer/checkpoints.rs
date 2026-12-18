//! File-system failures at the read, writer-lock and publication boundaries.

use super::{authority::RecoveryFolder, fixture_rules};
use bevy::{prelude::*, state::app::StatesPlugin};
use std::{collections::BTreeMap, fs, sync::Arc};
use voxel_assets::Blocks;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_core::PlayerId;
use voxel_world::{
    EditedChunks, Level, SaveError, SaveWorld, VoxelWorldPlugin, WorldSave,
};

const FIRST: &str = "checkpoints/g1/regions/0.0.0.region";
const SECOND: &str = "checkpoints/g1/regions/1.0.0.region";
const WORKING: &str = "checkpoints/working/0.0.0.region";

/// Keep the real pack, loose files and two independently edited regions together.
struct DiskWorld {
    folder: RecoveryFolder,
    blocks: Blocks,
    entities: Vec<u8>,
}

impl DiskWorld {
    /// Flush two real one-slot files without publishing a generation yet.
    fn new(case: &str) -> Self {
        let folder = RecoveryFolder::private(case);
        let blocks = fixture_rules().blocks;
        let level = Level::builder().name("Recovery".into()).seed(5).build();
        let save =
            WorldSave::create(folder.0.clone(), &level, Arc::clone(&blocks.0))
                .expect("create isolated world");
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, VoxelWorldPlugin))
            .insert_resource(save);
        let world = app.world_mut();
        for x in [0, 8] {
            world.resource_mut::<EditedChunks>().0.insert(
                ChunkPos(IVec3::X * x),
                Arc::new(Chunk::Uniform(BlockId::AIR)),
            );
        }
        world.trigger(SaveWorld { wait: true });
        world.flush();
        assert!(world.resource::<EditedChunks>().0.is_empty());
        let entities =
            fs::read(folder.0.join("entities.json")).expect("initial entities");
        Self {
            folder,
            blocks,
            entities,
        }
    }

    /// Open from scratch, including the exact on-disk manifest parser.
    fn open(&self) -> Result<WorldSave, SaveError> {
        WorldSave::open(self.folder.0.clone(), Arc::clone(&self.blocks.0))
    }

    /// Publish an offline player in g1 and leave subsequent generations to inherit it.
    fn first(&self) -> WorldSave {
        let mut save = self.open().expect("initial world");
        let players = BTreeMap::from([(PlayerId::local(), b"1".to_vec())]);
        assert_eq!(
            save.commit_checkpoint(
                &save.level().clone(),
                &self.entities,
                &players
            )
            .expect("publish first generation"),
            1
        );
        save
    }

    /// Attempt an unchanged generation, without recording any new positions.
    fn commit(&self, save: &mut WorldSave) -> Result<u64, SaveError> {
        save.commit_checkpoint(
            &save.level().clone(),
            &self.entities,
            &BTreeMap::new(),
        )
    }

    /// Verify every original byte and link, including private files outside the manifest.
    #[track_caller]
    fn refusal<T>(
        &self,
        attempt: impl FnOnce() -> Result<T, SaveError>,
        words: &[&str],
    ) {
        let before = self.folder.file_tree().expect("snapshot before refusal");
        let result = attempt();
        let after = self.folder.file_tree().expect("snapshot after refusal");
        // Catch new or deleted entries as well as overwritten bytes and redirected links.
        assert_eq!(after, before);
        let error = result
            .err()
            .expect("unsafe operation succeeded")
            .to_string();
        for word in words {
            assert!(error.contains(word), "missing {word} in {error}");
        }
    }
}

/// Moving the inherited player to g2 cannot turn g1 into a second name for the current tree.
#[cfg(unix)]
#[test]
fn inherited_player_alias_cannot_prune_the_current_generation() {
    let fixture = DiskWorld::new("f3-inherited-alias");
    let root = &fixture.folder.0;
    let mut save = fixture.first();
    assert_eq!(fixture.commit(&mut save).unwrap(), 2);
    let old = root.join("checkpoints/g1");
    let current = root.join("checkpoints/g2");
    fs::rename(
        old.join("players/local.json"),
        current.join("players/local.json"),
    )
    .unwrap();
    fs::write(current.join("unrelated"), b"keep me").unwrap();
    fs::remove_dir_all(&old).unwrap();
    std::os::unix::fs::symlink("g2", &old).unwrap();
    fs::create_dir(root.join("checkpoint.json.tmp")).unwrap();
    // Draining this job without a server observer cannot start a second publication.
    fixture.refusal(
        || {
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, StatesPlugin, VoxelWorldPlugin));
            save.queue_checkpoint(fixture.entities.clone(), default())?;
            app.insert_resource(save);
            app.world_mut().trigger(SaveWorld { wait: true });
            app.world_mut().flush();
            assert_eq!(
                app.world().resource::<WorldSave>().checkpoint_generation(),
                Some(2)
            );
            fixture.open()
        },
        &["checkpoint.json", "g2", "g1", "symbolic link"],
    );
}

/// Neither a byte-identical root alias nor a replaced child may survive the lock-time check.
#[cfg(unix)]
#[test]
fn manifest_and_referenced_paths_are_rechecked_before_rebuilding_working() {
    let fixture = DiskWorld::new("f3-locked-paths");
    drop(fixture.first());
    let root = &fixture.folder.0;
    for name in [
        "checkpoint.json",
        FIRST,
        "checkpoints/g1/level.json",
        "checkpoints/g1/entities.json",
        "checkpoints/g1/players/local.json",
        "checkpoints/g1/players",
        "checkpoints/g1/regions",
        "checkpoints/g1",
        "checkpoints/working",
        "checkpoints",
    ] {
        let mut checked = fixture.open().unwrap();
        let path = root.join(name);
        let target = if matches!(name, "checkpoint.json" | FIRST) {
            root.join("checkpoints/working/precious")
        } else {
            root.join("detached")
        };
        fs::rename(&path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        fixture
            .refusal(|| checked.enable_checkpoints(), &[name, "symbolic link"]);
        fixture.refusal(|| fixture.open(), &[name, "symbolic link"]);
        fs::remove_file(path.as_path()).unwrap();
        fs::rename(&target, &path).unwrap();
    }
    // Ordinary hard links must still support publication and a subsequent cold open.
    let mut save = fixture.open().unwrap();
    assert_eq!(fixture.commit(&mut save).unwrap(), 2);
    assert_eq!(fixture.open().unwrap().checkpoint_generation(), Some(2));
}

/// Inserting a link after writer activation must stop staging before it can remove files.
#[cfg(unix)]
#[test]
fn unsafe_staging_and_cleanup_entries_are_never_removed_or_followed() {
    let fixture = DiskWorld::new("f3-staging-links");
    let mut save = fixture.first();
    let root = &fixture.folder.0;
    let target = root.join("outside");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("marker"), b"untouched").unwrap();
    for name in [
        "checkpoints/g2",
        "checkpoints/g8",
        "checkpoints/working/stray",
    ] {
        let path = root.join(name);
        std::os::unix::fs::symlink(&target, &path).unwrap();
        fixture.refusal(|| fixture.commit(&mut save), &[name, "symbolic link"]);
        fs::remove_file(path).unwrap();
    }
    let temporary = root.join("checkpoint.json.tmp");
    std::os::unix::fs::symlink(target.join("marker"), &temporary).unwrap();
    fixture.refusal(|| fixture.commit(&mut save), &["checkpoint.json.tmp"]);
}

/// A regular file cannot stand in for a directory, or a directory for a regular player record.
#[test]
fn wrong_checkpoint_entry_types_fail_before_cleanup() {
    let fixture = DiskWorld::new("f3-wrong-types");
    drop(fixture.first());
    let root = &fixture.folder.0;
    let mut checked = fixture.open().unwrap();
    let name = "checkpoints/g1/players/local.json";
    fs::rename(root.join(name), root.join("original")).unwrap();
    fs::create_dir(root.join(name)).unwrap();
    fixture.refusal(
        || fixture.open(),
        &["checkpoint.json", "g1", name, "regular"],
    );
    fixture.refusal(|| checked.enable_checkpoints(), &[name, "regular"]);
    fs::remove_dir(root.join(name)).unwrap();
    fs::rename(root.join("original"), root.join(name)).unwrap();
    fs::write(root.join("checkpoints/g7"), b"unrelated data").unwrap();
    fixture.refusal(|| checked.enable_checkpoints(), &["g7", "directory"]);
}

/// Replacing a missing region key with a duplicate must never silently shrink the edit index.
#[test]
fn duplicate_region_key_cannot_hide_a_lost_file() {
    let fixture = DiskWorld::new("f3-duplicate");
    drop(fixture.first());
    let root = &fixture.folder.0;
    let path = root.join("checkpoint.json");
    let json = fs::read_to_string(&path).unwrap();
    fs::remove_file(root.join(FIRST)).unwrap();
    fixture.refusal(|| fixture.open(), &[FIRST, "missing"]);
    fs::write(&path, json.replace(FIRST, SECOND)).unwrap();
    fixture.refusal(
        || fixture.open(),
        &["checkpoint.json", "g1", SECOND, "duplicate"],
    );
}

/// A later valid path must not hide a second player's record from the next prune.
#[test]
fn duplicate_player_id_preserves_both_original_files() {
    let fixture = DiskWorld::new("f3-duplicate-player");
    let mut save = fixture.open().unwrap();
    let players = BTreeMap::from([
        (PlayerId::new("actor").unwrap(), b"1".to_vec()),
        (PlayerId::new("observer").unwrap(), b"2".to_vec()),
    ]);
    assert_eq!(
        save.commit_checkpoint(
            &save.level().clone(),
            &fixture.entities,
            &players
        )
        .unwrap(),
        1
    );
    drop(save);
    let root = &fixture.folder.0;
    let manifest = root.join("checkpoint.json");
    let json = fs::read_to_string(&manifest).unwrap();
    // Change only the first key so the last path still matches the duplicated ID.
    fs::write(&manifest, json.replace(r#""actor""#, r#""observer""#)).unwrap();
    fixture.refusal(
        || fixture.open(),
        &["checkpoint.json", "g1", "duplicate", "observer"],
    );
    for (id, bytes) in players {
        let path = format!("checkpoints/g1/players/{}.json", id.as_str());
        assert_eq!(fs::read(root.join(path)).unwrap(), bytes);
    }
}

/// A new player file can invalidate an unchanged manifest between open and writer activation.
#[test]
fn player_records_are_rechecked_at_writer_lock() {
    let fixture = DiskWorld::new("f3-player-lock");
    let mut save = fixture.first();
    assert_eq!(fixture.commit(&mut save).unwrap(), 2);
    drop(save);

    let root = &fixture.folder.0;
    let inherited = "checkpoints/g1/players/local.json";
    // Temporary files and invalid IDs do not shadow an inherited player.
    for name in ["local.json.tmp", "invalid.id.json"] {
        fs::write(root.join("checkpoints/g2/players").join(name), b"0")
            .unwrap();
    }
    let mut checked = fixture.open().unwrap();
    assert_eq!(
        checked
            .read_player_checkpoint::<u8>(&PlayerId::local())
            .unwrap(),
        Some(1)
    );
    // This marker would disappear if the writer rebuilt working/ before checking players.
    fs::write(root.join("checkpoints/working/marker"), b"keep").unwrap();
    for (id, mapped) in [("local", inherited), ("Guest_2-B", "unmapped")] {
        let current = format!("checkpoints/g2/players/{id}.json");
        fs::write(root.join(&current), b"2").unwrap();
        fixture.refusal(
            || checked.enable_checkpoints(),
            &[
                "checkpoint.json",
                "g2",
                &format!("player {id}"),
                &current,
                mapped,
            ],
        );
        fs::remove_file(root.join(current)).unwrap();
    }
    // The same handle can retry after repair and keep the offline record through pruning.
    assert_eq!(fixture.commit(&mut checked).unwrap(), 3);
    assert_eq!(fs::read(root.join(inherited)).unwrap(), b"1");
}

/// Publishing must refuse the same stray working directory that would block a cold open.
#[test]
fn working_subdirectory_blocks_publish_and_cold_open_until_removed() {
    let fixture = DiskWorld::new("f3-working-directory");
    let mut save = fixture.first();
    let extra = fixture.folder.0.join("checkpoints/working/extra");
    fs::create_dir(&extra).unwrap();
    fixture.refusal(
        || fixture.commit(&mut save),
        &["working/extra", "regular file"],
    );
    assert_eq!(save.checkpoint_generation(), Some(1));
    drop(save);
    fixture.refusal(
        || fixture.open(),
        &["checkpoint.json", "g1", "working/extra", "regular file"],
    );
    // Removing just the obstruction must recover g1 and allow a readable g2.
    fs::remove_dir(extra).unwrap();
    let mut save = fixture.open().unwrap();
    assert_eq!(save.checkpoint_generation(), Some(1));
    assert_eq!(fixture.commit(&mut save).unwrap(), 2);
    drop(save);
    assert_eq!(fixture.open().unwrap().checkpoint_generation(), Some(2));
}

/// A valid region outside the saved positions must not become authoritative on restart.
#[test]
fn publish_rejects_an_unregistered_region() {
    let fixture = DiskWorld::new("f3-unregistered-file");
    let mut save = fixture.first();
    let extra = fixture.folder.0.join("checkpoints/working/2.0.0.region");
    fs::copy(fixture.folder.0.join(FIRST), &extra).unwrap();
    fixture.refusal(|| fixture.commit(&mut save), &["unregistered"]);
    // Even a structurally valid empty file is not part of either input set.
    fs::write(&extra, b"VHRG\x01\x00\x00\x00").unwrap();
    fixture.refusal(|| fixture.commit(&mut save), &["unregistered"]);
    fs::remove_file(&extra).unwrap();
    assert_eq!(fixture.commit(&mut save).unwrap(), 2);
}

/// Adding a valid second blob to an indexed region must also fail the reverse coverage check.
#[test]
fn publish_rejects_an_unregistered_slot() {
    let fixture = DiskWorld::new("f3-unregistered-slot");
    let mut save = fixture.first();
    let path = fixture.folder.0.join(WORKING);
    let bytes = fs::read(&path).unwrap();
    let blob = &bytes[18..];
    let mut packed = b"VHRG\x01\x00\x02\x00".to_vec();
    for slot in 0..=1u16 {
        packed.extend(slot.to_le_bytes());
        packed.extend((28 + u32::from(slot) * blob.len() as u32).to_le_bytes());
        packed.extend((blob.len() as u32).to_le_bytes());
    }
    packed.extend(blob);
    packed.extend(blob);
    fs::remove_file(&path).unwrap();
    fs::write(&path, packed).unwrap();
    fixture.refusal(|| fixture.commit(&mut save), &["unregistered"]);
    fs::write(path, bytes).unwrap();
    assert_eq!(fixture.commit(&mut save).unwrap(), 2);
}

/// A denied rename must invalidate both the candidate checksum and its successful decode.
#[cfg(unix)]
#[test]
fn retry_rechecks_a_detached_candidate_with_restored_mtime() {
    let fixture = DiskWorld::new("f3-retry-mtime");
    let mut save = fixture.first();
    let root = &fixture.folder.0;
    let path = root.join(WORKING);
    fs::remove_file(&path).unwrap();
    fs::copy(root.join(FIRST), &path).unwrap();
    let blocked = root.join("checkpoint.json.tmp");
    fs::create_dir(&blocked).unwrap();
    fixture.refusal(|| fixture.commit(&mut save), &[]);
    fs::remove_dir(blocked).unwrap();
    let original = fs::read(&path).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let mut broken = original.clone();
    *broken.last_mut().unwrap() ^= 1;
    fs::write(&path, broken).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    fixture.refusal(|| fixture.commit(&mut save), &["compressed chunk"]);
    assert_eq!(fixture.open().unwrap().checkpoint_generation(), Some(1));
    fs::write(&path, original).unwrap();
    assert_eq!(fixture.commit(&mut save).unwrap(), 2);
    assert_eq!(fixture.open().unwrap().checkpoint_generation(), Some(2));
}

/// The writer must notice an external edit before creating its own ctime-changing link.
#[cfg(unix)]
#[test]
fn successful_cache_cannot_mask_an_in_place_rewrite_with_restored_mtime() {
    let fixture = DiskWorld::new("f3-warm-mtime");
    let mut save = fixture.first();
    let path = fixture.folder.0.join(WORKING);
    let original = fs::read(&path).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let mut broken = original.clone();
    *broken.last_mut().unwrap() ^= 1;
    fs::write(&path, broken).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    fixture.refusal(|| fixture.commit(&mut save), &["compressed chunk"]);
    fs::write(&path, original).unwrap();
    assert_eq!(fixture.commit(&mut save).unwrap(), 2);
    assert_eq!(fixture.open().unwrap().checkpoint_generation(), Some(2));
}

/// Two pre-publication handles must not turn a subsequently missing manifest into an empty world.
#[test]
fn stale_initial_writer_never_overwrites_an_unreferenced_g1() {
    let fixture = DiskWorld::new("f3-stale-handle");
    let mut stale = fixture.open().unwrap();
    drop(fixture.first());
    let root = &fixture.folder.0;
    fs::rename(root.join("checkpoint.json"), root.join("detached")).unwrap();
    fixture.refusal(|| fixture.open(), &["g1", "checkpoint.json"]);
    fixture.refusal(|| fixture.commit(&mut stale), &["g1", "checkpoint.json"]);
    fs::rename(root.join("detached"), root.join("checkpoint.json")).unwrap();
    assert_eq!(
        fixture
            .open()
            .unwrap()
            .read_player_checkpoint::<u8>(&PlayerId::local())
            .unwrap(),
        Some(1)
    );
}

/// A missing directory must name the manifest and generation before the level reader runs.
#[test]
fn missing_generation_diagnostic_identifies_the_publication() {
    let fixture = DiskWorld::new("f3-missing-directory");
    drop(fixture.first());
    let root = &fixture.folder.0;
    fs::rename(root.join("checkpoints/g1"), root.join("detached")).unwrap();
    fixture.refusal(
        || fixture.open(),
        &["checkpoint.json", "g1", "checkpoints/g1"],
    );
}

/// A malformed suffix must not erase an already decoded root generation from the error.
#[test]
fn damaged_manifest_reports_the_generation_read_before_the_error() {
    let fixture = DiskWorld::new("f3-damaged-manifest");
    drop(fixture.first());
    let path = fixture.folder.0.join("checkpoint.json");
    for (json, generation) in [
        (r#"{"generation":17,"level":"#, "g17"),
        (r#"{"level":"world","generation":42,"entities":!}"#, "g42"),
        // A nested field is never evidence of the manifest's generation.
        (
            r#"{"players":{"generation":17},"level":"#,
            "generation unknown",
        ),
    ] {
        fs::write(&path, json).unwrap();
        fixture.refusal(|| fixture.open(), &["checkpoint.json", generation]);
    }
}

/// Both syntax and schema errors must point to the affected entry, regardless of key order.
#[test]
fn invalid_manifest_fields_identify_the_region_and_generation() {
    let fixture = DiskWorld::new("f3-missing-fields");
    drop(fixture.first());
    let path = fixture.folder.0.join("checkpoint.json");
    let mut json: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let generation =
        json.as_object_mut().unwrap().remove("generation").unwrap();
    json["generation"] = generation;
    for field in ["blake3", "length"] {
        let mut bad = json.clone();
        bad["regions"][FIRST].as_object_mut().unwrap().remove(field);
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        fixture.refusal(
            || fixture.open(),
            &["checkpoint.json", "g1", FIRST, field],
        );
        bad["regions"][FIRST][field] = serde_json::json!(false);
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        fixture.refusal(
            || fixture.open(),
            &["checkpoint.json", "g1", FIRST, field],
        );
    }
    for field in ["level", "entities", "players", "regions"] {
        let mut bad = json.clone();
        bad.as_object_mut().unwrap().remove(field);
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        fixture.refusal(|| fixture.open(), &["checkpoint.json", "g1", field]);
    }
}

/// A post-lock swap must not redirect a chunk flush into the published region directory.
#[cfg(unix)]
#[test]
fn working_alias_after_lock_cannot_rewrite_a_published_region() {
    let fixture = DiskWorld::new("f3-working-swap");
    let save = fixture.first();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, VoxelWorldPlugin))
        .insert_resource(save);
    let world = app.world_mut();
    let pos = ChunkPos(IVec3::X);
    world
        .resource_mut::<EditedChunks>()
        .0
        .insert(pos, Arc::new(Chunk::Uniform(BlockId::AIR)));
    let root = &fixture.folder.0;
    let working = root.join("checkpoints/working");
    fs::rename(&working, root.join("detached")).unwrap();
    std::os::unix::fs::symlink("g1/regions", &working).unwrap();
    let before = fixture.folder.file_tree().unwrap();
    world.trigger(SaveWorld { wait: true });
    world.flush();
    assert_eq!(fixture.folder.file_tree().unwrap(), before);
    assert!(world.resource::<EditedChunks>().0.contains_key(&pos));
    fixture.refusal(|| fixture.open(), &["working", "symbolic link"]);
    fs::remove_file(&working).unwrap();
    fs::rename(root.join("detached"), &working).unwrap();
    assert_eq!(fixture.open().unwrap().checkpoint_generation(), Some(1));
}

/// Opening malformed world and entity files must put their full authoritative paths in the error.
#[test]
fn cold_open_errors_name_the_authoritative_file() {
    let fixture = DiskWorld::new("f3-authoritative-file");
    drop(fixture.first());
    for name in ["checkpoints/g1/level.json", "checkpoints/g1/entities.json"] {
        let path = fixture.folder.0.join(name);
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, b"{}").unwrap();
        fixture.refusal(|| fixture.open(), &["checkpoint.json", "g1", name]);
        fs::write(&path, bytes).unwrap();
    }
    let path = fixture.folder.0.join("checkpoint.json");
    let json = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        json.replace("checkpoints/g1/level.json", "checkpoints/g2/level.json"),
    )
    .unwrap();
    fixture.refusal(
        || fixture.open(),
        &["checkpoint.json", "g1", "checkpoints/g2/level.json"],
    );
}

/// Dangling symlinks are entries, even when a target-following existence check says otherwise.
#[cfg(unix)]
#[test]
fn dangling_root_and_lock_links_are_not_missing_files() {
    let fixture = DiskWorld::new("f3-dangling-links");
    let root = &fixture.folder.0;
    let mut checked = fixture.open().unwrap();
    let manifest = root.join("checkpoint.json");
    std::os::unix::fs::symlink("nonexistent", &manifest).unwrap();
    fixture.refusal(|| fixture.open(), &["checkpoint.json", "symbolic link"]);
    fixture.refusal(
        || checked.enable_checkpoints(),
        &["checkpoint.json", "symbolic link"],
    );
    fs::remove_file(&manifest).unwrap();
    let lock = root.join("checkpoints/writer.lock");
    fs::create_dir_all(root.join("checkpoints")).unwrap();
    if lock.try_exists().unwrap() {
        fs::remove_file(&lock).unwrap();
    }
    std::os::unix::fs::symlink(root.join("uncreated"), &lock).unwrap();
    fixture.refusal(
        || checked.enable_checkpoints(),
        &["writer.lock", "symbolic link"],
    );
    assert!(!root.join("uncreated").exists());
}

/// The dedicated server's open-or-create probe must not resolve even a looping manifest.
#[cfg(unix)]
#[test]
fn dedicated_open_never_resolves_a_manifest_link() {
    let folder = RecoveryFolder::private("f3-cli-manifest-loop");
    std::os::unix::fs::symlink(
        "checkpoint.json",
        folder.0.join("checkpoint.json"),
    )
    .unwrap();
    let before = folder.file_tree().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_voxel-server"))
        .args(["--bind", "127.0.0.1:0", "--world"])
        .arg(&folder.0)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(folder.file_tree().unwrap(), before);
    let reason = String::from_utf8_lossy(&output.stderr);
    assert!(
        reason.contains("checkpoint.json") && reason.contains("symbolic link"),
        "{reason}"
    );
}

/// A failed directory open must preserve the child name as well as the known generation.
#[cfg(unix)]
#[test]
fn unreadable_player_directory_is_identified_without_deleting_any_record() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = DiskWorld::new("f3-player-permission");
    drop(fixture.first());
    let path = fixture.folder.0.join("checkpoints/g1/players");
    let before = fixture.folder.file_tree().unwrap();
    let mode = fs::metadata(&path).unwrap().permissions();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o100)).unwrap();
    let privileged = fs::File::open(&path).is_ok();
    let result = fixture.open();
    fs::set_permissions(&path, mode).unwrap();
    assert_eq!(fixture.folder.file_tree().unwrap(), before);
    if !privileged {
        let error = result.err().expect("inaccessible directory").to_string();
        assert!(
            error.contains("checkpoint.json")
                && error.contains("checkpoints/g1/players"),
            "{error}"
        );
    }
}

/// Positional JSON must not disguise a digest record that is missing both field names.
#[test]
fn a_digest_record_requires_named_fields() {
    let fixture = DiskWorld::new("f3-digest-shape");
    drop(fixture.first());
    let path = fixture.folder.0.join("checkpoint.json");
    let mut json: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let record = &json["regions"][FIRST];
    json["regions"][FIRST] =
        serde_json::json!([record["length"], record["blake3"]]);
    fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
    fixture.refusal(|| fixture.open(), &["checkpoint.json", "g1", FIRST]);
}

/// A positional root must not satisfy the manifest's named-field contract.
#[test]
fn a_checkpoint_requires_a_named_object() {
    let fixture = DiskWorld::new("f3-root-shape");
    drop(fixture.first());
    let path = fixture.folder.0.join("checkpoint.json");
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let positional = serde_json::json!([
        json["generation"],
        json["level"],
        json["entities"],
        json["players"],
        json["regions"]
    ]);
    fs::write(&path, serde_json::to_vec(&positional).unwrap()).unwrap();
    fixture.refusal(|| fixture.open(), &["checkpoint.json", "object"]);
}

/// A rejected retry cannot reclaim a successor left on disk by a previous process.
#[test]
fn failed_publish_preserves_preexisting_staging_files() {
    let fixture = DiskWorld::new("f3-orphan-preservation");
    let mut save = fixture.first();
    let root = &fixture.folder.0;
    let orphan = root.join("checkpoints/g2/players");
    fs::create_dir_all(&orphan).unwrap();
    fs::write(orphan.join("local.json"), b"57").unwrap();
    let obstruction = root.join("checkpoint.json.tmp");
    fs::create_dir(&obstruction).unwrap();
    fixture.refusal(|| fixture.commit(&mut save), &["checkpoint.json.tmp"]);
    fs::remove_dir(obstruction).unwrap();
    let generation = fixture.commit(&mut save).unwrap();
    assert!(generation > 1);
    let reopened = fixture.open().unwrap();
    assert_eq!(reopened.checkpoint_generation(), Some(generation));
    assert_eq!(
        reopened
            .read_player_checkpoint::<u8>(&PlayerId::local())
            .unwrap(),
        Some(1)
    );
    assert!(!orphan.join("local.json").exists());
}

/// Creation must reject an unsafe working tree before writing the initial listing or entities.
#[cfg(unix)]
#[test]
fn unsafe_initial_working_tree_blocks_creation_without_new_files() {
    let folder = RecoveryFolder::private("f3-create-working");
    fs::create_dir_all(folder.0.join("checkpoints/working")).unwrap();
    fs::write(folder.0.join("original"), b"untouched").unwrap();
    std::os::unix::fs::symlink(
        "../../original",
        folder.0.join("checkpoints/working/stale"),
    )
    .unwrap();
    let before = folder.file_tree().unwrap();
    let level = Level::builder().name("Initial".into()).seed(42).build();
    let error =
        WorldSave::create(folder.0.clone(), &level, fixture_rules().blocks.0)
            .err()
            .expect("unsafe creation succeeded")
            .to_string();
    assert!(
        error.contains("working/stale") && error.contains("symbolic link"),
        "{error}"
    );
    assert_eq!(folder.file_tree().unwrap(), before);
}
