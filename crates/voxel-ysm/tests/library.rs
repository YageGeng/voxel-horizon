//! The model folder: which folders and zips are models or packs, and reading their files.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use voxel_ysm::library::{Library, LibraryError, Source};
use zip::write::SimpleFileOptions;

/// A fresh, empty temporary folder for test `name`.
fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("ysm-lib-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// A minimal `ysm.json` for a model called `name`.
fn manifest(name: &str) -> String {
    format!(
        r#"{{"spec":2,"metadata":{{"name":"{name}","tips":"tip",
            "authors":[{{"name":"me"}}],"license":{{"type":"CC 0"}}}},
            "files":{{"player":{{"model":{{"main":"models/main.json"}},
            "texture":["textures/skin.png"]}}}}}}"#
    )
}

/// Writes a model folder at `dir`.
fn model_folder(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join("models")).expect("model dir");
    fs::write(dir.join("ysm.json"), manifest(name)).expect("manifest");
    fs::write(dir.join("models/main.json"), "{}").expect("model");
}

/// Writes a zip at `path` holding `files` (name → contents).
fn zip(path: &Path, files: &[(&str, &[u8])]) {
    let mut writer = zip::ZipWriter::new(fs::File::create(path).expect("zip"));
    for (name, bytes) in files {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(bytes).expect("write");
    }
    writer.finish().expect("finish");
}

/// The ids the scan found.
fn ids(library: &Library) -> Vec<&str> {
    library
        .entries
        .iter()
        .map(|entry| entry.id.as_str())
        .collect()
}

/// A folder with `ysm.json`, a zip with it at the root and a zip with it under one top-level
/// folder are all models.
#[test]
fn folders_and_zips_are_models() {
    let dir = temp("kinds");
    model_folder(&dir.join("a"), "A");
    let json = manifest("B");
    zip(&dir.join("b.zip"), &[("ysm.json", json.as_bytes())]);
    let json = manifest("C");
    zip(&dir.join("c.zip"), &[("c/ysm.json", json.as_bytes())]);
    let library = Library::scan(&dir, "en_us");
    assert_eq!(ids(&library), ["a", "b.zip", "c.zip"]);
    let Source::Zip { root, .. } = &library.entries[2].source else {
        unreachable!("c.zip is a zip");
    };
    assert_eq!(root, "c/");
    let meta = library.entries[0].meta.as_ref().expect("readable");
    assert_eq!(meta.metadata.name, "A");
    assert_eq!(meta.metadata.tips, "tip");
    assert_eq!(meta.metadata.authors, ["me"]);
    assert_eq!(meta.metadata.license, "CC 0");
    assert_eq!(meta.textures, ["skin"]);
    assert_eq!(library.entries[2].meta.as_ref().unwrap().metadata.name, "C");
}

/// Models are found sixteen folders deep, not seventeen.
#[test]
fn nested_folders_up_to_sixteen() {
    let dir = temp("deep");
    let path = |depth: usize, tag: &str| {
        (1..=depth).fold(dir.join(tag), |path, i| path.join(i.to_string()))
    };
    // `tag` itself is one level, so these models sit 16 and 17 levels deep.
    model_folder(&path(15, "x"), "X");
    model_folder(&path(16, "y"), "Y");
    let library = Library::scan(&dir, "en_us");
    assert_eq!(library.entries.len(), 1, "{:?}", ids(&library));
    assert!(library.entries[0].id.starts_with("x/"));
}

/// A model folder's own subfolders are not searched.
#[test]
fn model_folder_is_not_descended() {
    let dir = temp("inner");
    model_folder(&dir.join("m"), "M");
    model_folder(&dir.join("m/inner"), "Inner");
    assert_eq!(ids(&Library::scan(&dir, "en_us")), ["m"]);
}

/// Pack folders group their models and are named by their description in the asked
/// language, else by the folder.
#[test]
fn packs_group_their_models() {
    let dir = temp("packs");
    fs::create_dir_all(dir.join("p")).unwrap();
    fs::write(
        dir.join("p/ysm-pack.json"),
        r#"{"name":"P","description":"d","lang":{"zh_cn":{"name":"包"}}}"#,
    )
    .unwrap();
    model_folder(&dir.join("p/x"), "X");
    fs::create_dir_all(dir.join("q")).unwrap();
    fs::write(dir.join("q/ysm-pack.png"), b"png").unwrap();
    model_folder(&dir.join("q/y"), "Y");
    model_folder(&dir.join("z"), "Z");

    let library = Library::scan(&dir, "zh_cn");
    assert_eq!(ids(&library), ["p/x", "q/y", "z"]);
    assert_eq!(library.packs[0].name, "包");
    assert_eq!(library.packs[0].description, "d");
    assert_eq!(library.packs[1].name, "q");
    let packs: Vec<_> =
        library.entries.iter().map(|entry| entry.pack).collect();
    assert_eq!(packs, [Some(0), Some(1), None]);
    assert_eq!(Library::scan(&dir, "en_us").packs[0].name, "P");
}

/// A zip pack lists the models in its folders, and its name defaults to the file's stem.
#[test]
fn zip_packs_list_their_models() {
    let dir = temp("zip-pack");
    let (x, y) = (manifest("X"), manifest("Y"));
    zip(
        &dir.join("set.zip"),
        &[
            ("ysm-pack.png", b"png"),
            ("x/ysm.json", x.as_bytes()),
            ("y/ysm.json", y.as_bytes()),
            ("y/inner/ysm.json", y.as_bytes()),
        ],
    );
    let library = Library::scan(&dir, "en_us");
    assert_eq!(ids(&library), ["set.zip/x", "set.zip/y"]);
    assert_eq!(library.packs[0].name, "set");
    let Source::Zip { root, .. } = &library.entries[1].source else {
        unreachable!("inside a zip");
    };
    assert_eq!(root, "y/");
}

/// A model whose index does not parse is still listed, with the reason.
#[test]
fn broken_manifest_is_listed_with_error() {
    let dir = temp("broken");
    fs::create_dir_all(dir.join("bad")).unwrap();
    fs::write(dir.join("bad/ysm.json"), "{").unwrap();
    let library = Library::scan(&dir, "en_us");
    let error = library.entries[0].meta.as_ref().expect_err("broken");
    assert!(!error.is_empty());
}

/// Folders and zips read the files they are asked for, keyed relative to the model root.
#[test]
fn reading_returns_named_files() {
    let dir = temp("read");
    model_folder(&dir.join("f"), "F");
    let json = manifest("F");
    zip(
        &dir.join("z.zip"),
        &[
            ("z/ysm.json", json.as_bytes()),
            ("z/models/main.json", b"{}"),
        ],
    );
    let names = ["ysm.json".to_owned(), "models/main.json".to_owned()];
    let sources = [
        Source::Folder(dir.join("f")),
        Source::Zip {
            archive: dir.join("z.zip"),
            root: "z/".to_owned(),
        },
    ];
    for source in &sources {
        let files = source.read(&names).expect("reads");
        assert_eq!(files["ysm.json"], json.as_bytes());
        assert_eq!(files["models/main.json"], b"{}");
        assert_eq!(source.manifest().expect("manifest"), json.as_bytes());
        let missing = source.read(&["gone.json".to_owned()]);
        assert!(
            matches!(
                missing,
                Err(LibraryError::Io { .. } | LibraryError::Zip { .. })
            ),
            "{missing:?}"
        );
    }
    let escape = sources[0].read(&["../z.zip".to_owned()]);
    assert!(matches!(escape, Err(LibraryError::Io { .. })), "{escape:?}");
}

/// A zip that unpacks to more than the limit is refused before it is unpacked.
#[test]
fn zip_bomb_is_refused() {
    let dir = temp("bomb");
    let path = dir.join("bomb.zip");
    let mut writer = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    writer
        .start_file("big.json", SimpleFileOptions::default())
        .unwrap();
    let block = vec![0; 1 << 20];
    for _ in 0..300 {
        writer.write_all(&block).unwrap();
    }
    writer.finish().unwrap();
    let source = Source::Zip {
        archive: path,
        root: String::new(),
    };
    let read = source.read(&["big.json".to_owned()]);
    assert!(matches!(read, Err(LibraryError::TooLarge)), "{read:?}");
}

/// A folder that cannot be read is skipped and the rest are still found.
#[cfg(unix)]
#[test]
fn unreadable_entries_are_skipped() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = temp("unreadable");
    model_folder(&dir.join("ok"), "Ok");
    let locked = dir.join("locked");
    model_folder(&locked.join("hidden"), "Hidden");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let library = Library::scan(&dir, "en_us");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(ids(&library), ["ok"]);
}

/// A link back up the tree is not followed, so it neither repeats models nor runs away.
#[cfg(unix)]
#[test]
fn symlinked_folders_are_not_followed() {
    let dir = temp("links");
    model_folder(&dir.join("m"), "M");
    std::os::unix::fs::symlink(&dir, dir.join("self")).unwrap();
    std::os::unix::fs::symlink(&dir, dir.join("again")).unwrap();
    assert_eq!(ids(&Library::scan(&dir, "en_us")), ["m"]);
}

/// Folders and zips list a model folder's files, sorted; a missing folder lists nothing.
#[test]
fn listing_reads_folders_and_zips() {
    let dir = temp("list");
    model_folder(&dir.join("f"), "F");
    fs::create_dir_all(dir.join("f/functions")).unwrap();
    fs::write(dir.join("f/functions/b.molang"), "1").unwrap();
    fs::write(dir.join("f/functions/a@player_ctrl_main.molang"), "1").unwrap();
    let json = manifest("Z");
    zip(
        &dir.join("z.zip"),
        &[
            ("z/ysm.json", json.as_bytes()),
            ("z/functions/b.molang", b"1"),
            ("z/functions/a@player_ctrl_main.molang", b"1"),
            ("z/functions/deep/c.molang", b"1"),
        ],
    );
    let want = ["functions/a@player_ctrl_main.molang", "functions/b.molang"];
    for source in [
        Source::Folder(dir.join("f")),
        Source::Zip {
            archive: dir.join("z.zip"),
            root: "z/".to_owned(),
        },
    ] {
        assert_eq!(source.list("functions").expect("lists"), want);
        assert!(source.list("nothing").expect("lists").is_empty());
    }
}
