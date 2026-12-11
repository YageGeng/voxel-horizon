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

/// Folder and ZIP wearers discover the same custom scripts, isolate malformed handlers and update both views once.
#[test]
fn lifecycle_scripts_in_a_custom_function_directory() {
    use std::sync::Arc;
    use voxel_ysm::EntityState;
    use voxel_ysm::controller::{Animator, FrameInput, HandInput};
    use voxel_ysm::pack::{Manifest, ModelRead};

    let dir = temp("lifecycle");
    let model = dir.join("model");
    let files: &[(&str, &[u8])] = &[
        ("ysm.json", br#"{"spec":2,"files":{"function_path":"custom/scripts/","player":{
            "model":{"main":"geo.json","arm":"geo.json"},"animation":{"fp_arm":"arm.json"}}}}"#),
        ("geo.json", br#"{"format_version":"1.12.0","minecraft:geometry":[{"description":{
            "texture_width":16,"texture_height":16},"bones":[{"name":"RightArm","pivot":[0,0,0]}]}]}"#),
        ("arm.json", br#"{"animations":{"parallel0":{"loop":true,"bones":{"RightArm":{
            "rotation":["v.roaming.n + v.private",0,0]}}}}}"#),
        ("custom/scripts/seed@player_init.molang", b"v.private = 100; r.n = 10;"),
        ("custom/scripts/bad@player_update.molang", b"v.broken = ;"),
        ("custom/scripts/count@player_update.molang", b"r.n = r.n + 1; ysm.play_sound(0,'bell');"),
        ("custom/scripts/nested/x@player_update.molang", b"r.n = 77;"),
        ("functions/ignored@player_update.molang", b"r.n = 99;"),
    ];
    for &(path, bytes) in files {
        let path = model.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let archive = dir.join("model.zip");
    zip(&archive, files);
    for source in [
        Source::Folder(model),
        Source::Zip {
            archive,
            root: String::new(),
        },
    ] {
        let manifest = Manifest::parse(&source.manifest().unwrap()).unwrap();
        let scripts: Vec<_> = manifest
            .files_in(&source)
            .unwrap()
            .into_iter()
            .filter(|path| path.ends_with(".molang"))
            .collect();
        assert_eq!(
            scripts,
            [
                "custom/scripts/bad@player_update.molang",
                "custom/scripts/count@player_update.molang",
                "custom/scripts/seed@player_init.molang"
            ]
        );
        let loaded = manifest.load(&source, ModelRead::Wear, None).unwrap();
        assert_eq!(loaded.diagnostics.controllers.len(), 1);
        assert!(
            loaded.diagnostics.controllers[0]
                .contains("custom/scripts/bad@player_update.molang")
        );
        assert_eq!(loaded.pack.controllers.events.init.len(), 1);
        assert_eq!(loaded.pack.controllers.events.update.len(), 1);
        let bone = loaded
            .pack
            .arm
            .as_ref()
            .unwrap()
            .skeleton
            .find("RightArm")
            .unwrap();
        let mut animator = Animator::new(Arc::new(loaded.pack), 0);
        animator.enable_sounds();
        let hand = HandInput::default();
        for (first_person, expected) in [(true, 11.), (false, 12.), (true, 13.)]
        {
            let state =
                EntityState::builder().first_person(first_person).build();
            let input = FrameInput::builder()
                .state(&state)
                .main_hand(&hand)
                .off_hand(&hand)
                .dt(0.01)
                .build();
            animator.update_player(&input);
            if first_person {
                let pose = animator.arm_pose().unwrap();
                assert!(
                    (-pose.bone(bone).rotation.x.to_degrees() - expected).abs()
                        < 0.001
                );
            }
            assert_eq!(animator.variable("v.roaming.n"), Some(expected));
            assert_eq!(animator.drain_sounds().count(), 1);
        }
    }
}

/// Folders and models inside zip packs resolve the same manifest-local keys, with per-key fallbacks.
#[test]
fn model_languages_in_folders_and_zip_packs() {
    use voxel_ysm::pack::{Manifest, Pack};

    let dir = temp("languages");
    let json = r#"{"spec":2,"metadata":{"name":"Authored","tips":"Original tip",
        "authors":[null,{"name":"Author"}]},"files":{"language_path":"text/locales/",
        "player":{"model":{"main":"geometry.json"},"texture":["skin.png"]}}}"#;
    let geometry = r#"{"format_version":"1.12.0","minecraft:geometry":[{
        "description":{"texture_width":16,"texture_height":16},"bones":[{"name":"Head"}]}]}"#;
    let translations = [
        (
            "en_us",
            r#"{"metadata.name":"English","metadata.authors.1.name":"Credit","files.player.texture.skin":"Skin"}"#,
        ),
        ("zh_cn", r#"{"metadata.name":"中文","metadata.tips":123}"#),
        ("de_de", "{"),
    ];
    let folder = dir.join("a");
    fs::create_dir_all(folder.join("text/locales")).unwrap();
    fs::write(folder.join("ysm.json"), json).unwrap();
    fs::write(folder.join("geometry.json"), geometry).unwrap();
    let mut files = vec![
        ("wrap/ysm-pack.json".to_owned(), "{}"),
        ("wrap/b/ysm.json".to_owned(), json),
        ("wrap/b/geometry.json".to_owned(), geometry),
        (
            "wrap/b/lang/zh_cn.json".to_owned(),
            r#"{"metadata.name":"Wrong folder"}"#,
        ),
        (
            "wrap/text/locales/zh_cn.json".to_owned(),
            r#"{"metadata.name":"Wrong model"}"#,
        ),
    ];
    for (code, contents) in translations {
        let path = format!("text/locales/{code}.json");
        fs::write(folder.join(&path), contents).unwrap();
        files.push((format!("wrap/b/{path}"), contents));
    }
    zip(
        &dir.join("set.zip"),
        &files
            .iter()
            .map(|(name, data)| (name.as_str(), data.as_bytes()))
            .collect::<Vec<_>>(),
    );

    for (code, name) in [
        ("zh_cn", "中文"),
        ("de_de", "English"),
        ("ja_jp", "English"),
    ] {
        let library = Library::scan(&dir, code);
        assert_eq!(ids(&library), ["a", "set.zip/b"]);
        for entry in library.entries {
            let meta = entry.meta.unwrap();
            assert_eq!(meta.metadata.name, name);
            assert_eq!(meta.metadata.authors, ["Credit"]);
            assert_eq!(meta.metadata.tips, "Original tip");
            assert_eq!(meta.textures, ["skin"]);
            let manifest =
                Manifest::parse(&entry.source.manifest().unwrap()).unwrap();
            let files = manifest.read_source(&entry.source, false).unwrap();
            let (pack, _) = Pack::build(manifest, &files, None).unwrap();
            let text = pack.languages.select(code);
            assert_eq!(pack.metadata.localized(text).name, name);
            assert_eq!(text.text("files.player.texture.skin", "skin"), "Skin");
        }
    }
}

/// A missing or unreadable optional dictionary leaves the model wearable.
#[cfg(unix)]
#[test]
fn unreadable_language_falls_back_for_worn_model() {
    use std::os::unix::fs::PermissionsExt as _;
    use voxel_ysm::pack::Manifest;
    let dir = temp("unreadable-language");
    model_folder(&dir.join("m"), "Original");
    let root = dir.join("m");
    fs::create_dir(root.join("lang")).unwrap();
    let file = root.join("lang/en_us.json");
    fs::write(&file, "{}").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    let source = Source::Folder(root);
    let manifest = Manifest::parse(&source.manifest().unwrap()).unwrap();
    let files = manifest.read_source(&source, false);
    fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(files.unwrap().contains_key("models/main.json"));
}

/// Invalid optional directories preserve the manifest and cannot pick up a neighboring model's text.
#[test]
fn invalid_language_paths_keep_authored_names() {
    let dir = temp("language-paths");
    fs::create_dir_all(dir.join("outside")).unwrap();
    fs::write(
        dir.join("outside/en_us.json"),
        r#"{"metadata.name":"Wrong model"}"#,
    )
    .unwrap();
    for (name, path) in [
        ("escape", serde_json::json!("../outside")),
        ("invalid", serde_json::json!(17)),
    ] {
        let folder = dir.join(name);
        model_folder(&folder, name);
        let mut model: serde_json::Value =
            serde_json::from_str(&manifest(name)).unwrap();
        model["files"]["language_path"] = path;
        fs::write(folder.join("ysm.json"), model.to_string()).unwrap();
    }
    let models = Library::scan(&dir, "en_us");
    assert_eq!(ids(&models), ["escape", "invalid"]);
    for entry in models.entries {
        assert_eq!(entry.meta.unwrap().metadata.name, entry.id);
    }
}

/// Strict callers can still read every listed file after an optional dictionary disappears.
#[test]
fn legacy_batch_requires_only_model_assets() {
    use voxel_ysm::pack::Manifest;
    let dir = temp("strict-batch");
    model_folder(&dir, "Authored");
    fs::create_dir(dir.join("textures")).unwrap();
    fs::write(dir.join("textures/skin.png"), b"skin").unwrap();
    fs::create_dir(dir.join("lang")).unwrap();
    let dictionary = dir.join("lang/en_us.json");
    fs::write(&dictionary, "{}").unwrap();
    let source = Source::Folder(dir);
    let manifest = Manifest::parse(&source.manifest().unwrap()).unwrap();
    let required = manifest.files_in(&source).unwrap();
    assert_eq!(required, ["models/main.json", "textures/skin.png"]);
    assert!(
        manifest
            .read_source(&source, true)
            .unwrap()
            .contains_key("lang/en_us.json")
    );
    fs::remove_file(dictionary).unwrap();
    assert_eq!(source.read(&required).unwrap().len(), 2);
    assert_eq!(manifest.read_source(&source, true).unwrap().len(), 2);
}

/// The catalog and the loader both ignore links, special files, and linked language directories.
#[cfg(unix)]
#[test]
fn only_regular_model_dictionaries_are_read() {
    use std::os::unix::{fs::symlink, net::UnixListener};
    use voxel_ysm::pack::Manifest;

    let dir = temp("regular-lang");
    let root = dir.join("model");
    model_folder(&root, "Original");
    let lang = root.join("lang");
    fs::create_dir(&lang).unwrap();
    fs::write(lang.join("shared.txt"), r#"{"metadata.name":"Linked"}"#)
        .unwrap();
    fs::write(lang.join("en_us.json"), r#"{"metadata.name":"English"}"#)
        .unwrap();
    symlink("shared.txt", lang.join("zh_cn.json")).unwrap();
    let _socket = UnixListener::bind(lang.join("de_de.json")).unwrap();
    let linked = dir.join("linked");
    model_folder(&linked, "Authored");
    symlink(&lang, linked.join("lang")).unwrap();

    let library = Library::scan(&dir, "zh_cn");
    assert_eq!(ids(&library), ["linked", "model"]);
    for (entry, expected) in library.entries.iter().zip(["Authored", "English"])
    {
        assert_eq!(entry.meta.as_ref().unwrap().metadata.name, expected);
        let manifest =
            Manifest::parse(&entry.source.manifest().unwrap()).unwrap();
        let files = manifest.read_source(&entry.source, false).unwrap();
        assert!(!files.contains_key("lang/zh_cn.json"));
        assert!(!files.contains_key("lang/de_de.json"));
        assert_eq!(files.contains_key("lang/en_us.json"), entry.id == "model");
    }
}

/// A ZIP symlink's payload is never interpreted as a dictionary, even when it is valid JSON.
#[test]
fn archive_language_links_are_skipped() {
    use voxel_ysm::pack::Manifest;

    let dir = temp("zip-language-link");
    let archive = dir.join("p.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(archive).unwrap());
    let options = SimpleFileOptions::default();
    for (name, data) in [
        ("ysm.json", manifest("Authored")),
        ("models/main.json", "{}".into()),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.add_symlink(
        "lang/zh_cn.json",
        r#"{"metadata.name":"Linked"}"#,
        options,
    )
    .unwrap();
    zip.finish().unwrap();

    let library = Library::scan(&dir, "zh_cn");
    let entry = &library.entries[0];
    assert_eq!(entry.meta.as_ref().unwrap().metadata.name, "Authored");
    let manifest = Manifest::parse(&entry.source.manifest().unwrap()).unwrap();
    assert!(
        !manifest
            .read_source(&entry.source, false)
            .unwrap()
            .contains_key("lang/zh_cn.json")
    );
}

/// Group names and model credits retain per-field fallbacks after the archive is removed.
#[test]
fn catalog_locale_switch_uses_only_scanned_text() {
    let dir = temp("cached-catalog");
    let archive = dir.join("set.zip");
    let model = manifest("Authored");
    zip(&archive, &[
        ("ysm-pack.json", br#"{"description":"Original","lang":{"ZH_CN":{"name":"Group"},"en_us":{"description":"English description"}}}"#),
        ("model/ysm.json", model.as_bytes()),
        ("model/lang/en_us.json", br#"{"metadata.name":"English","metadata.authors.0.name":"Author"}"#),
        ("model/lang/zh_cn.json", br#"{"metadata.name":"Chinese","properties.extra_animation.spin":"Spin"}"#),
    ]);
    let mut catalog = Library::scan(&dir, "en_us");
    fs::remove_file(archive).unwrap();
    for (locale, group, description, name) in [
        ("zh_cn", "Group", "Original", "Chinese"),
        ("fr_fr", "set", "Original", "English"),
        ("en_us", "set", "English description", "English"),
    ] {
        catalog.select_locale(locale);
        assert_eq!(catalog.packs[0].name, group);
        assert_eq!(catalog.packs[0].description, description);
        let metadata = &catalog.entries[0].meta.as_ref().unwrap().metadata;
        assert_eq!(metadata.name, name);
        assert_eq!(metadata.authors, ["Author"]);
        assert_eq!(metadata.tips, "tip");
    }
}

/// Sound folders resolve relative to the model in folders and archives; optional bad entries stay isolated.
#[test]
fn embedded_sounds_use_local_names_and_size_limits() {
    use voxel_ysm::pack::{Manifest, ModelRead, Pack};

    let dir = temp("sounds");
    let json = r#"{"spec":2,"files":{"sound_path":"voice/local/","player":{"model":{"main":"model.json"},"texture":["skin.png"]}}}"#;
    let geometry = br#"{"format_version":"1.12.0","minecraft:geometry":[{"description":{"texture_width":16,"texture_height":16},"bones":[{"name":"Head"}]}]}"#;
    let large = vec![0; (4 << 20) + 1];
    let files: &[(&str, &[u8])] = &[
        ("ysm.json", json.as_bytes()),
        ("model.json", geometry),
        ("skin.png", b"skin"),
        ("voice/local/对话 A.ogg", b"audio"),
        ("voice/local/large.ogg", &large),
        ("voice/local/sub/no.ogg", b"nested"),
        ("sounds/no.ogg", b"default"),
        ("voice/local/no.wav", b"wav"),
    ];
    let folder = dir.join("a");
    for (name, bytes) in files {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let names: Vec<_> = files
        .iter()
        .map(|(name, data)| (format!("wrap/{name}"), *data))
        .collect();
    let archive = dir.join("b.zip");
    zip(
        &archive,
        &names
            .iter()
            .map(|(name, data)| (name.as_str(), *data))
            .collect::<Vec<_>>(),
    );
    for source in [
        Source::Folder(folder),
        Source::Zip {
            archive,
            root: "wrap/".into(),
        },
    ] {
        let manifest = Manifest::parse(&source.manifest().unwrap()).unwrap();
        assert!(
            !manifest
                .read_source(&source, false)
                .unwrap()
                .contains_key("voice/local/对话 A.ogg")
        );
        let inspect = Manifest::parse(&source.manifest().unwrap())
            .unwrap()
            .load(&source, ModelRead::Inspect, None)
            .unwrap();
        assert!(
            !inspect
                .files
                .keys()
                .any(|path| path.ends_with(".ogg") || path.ends_with(".png"))
        );
        assert_eq!(
            inspect.pack.sounds,
            [("对话 A".into(), "voice/local/对话 A.ogg".into())].into()
        );
        let assets = manifest.read_source(&source, true).unwrap();
        let (pack, _) = Pack::build(manifest, &assets, None).unwrap();
        assert_eq!(
            pack.sounds,
            [("对话 A".into(), "voice/local/对话 A.ogg".into())].into()
        );
        assert_eq!(assets[&pack.sounds["对话 A"]], b"audio");
    }
}

/// Inspection can index a ZIP clip even when decompressing its payload would fail its checksum.
#[test]
fn inspecting_a_zip_never_reads_the_sound_payload() {
    use voxel_ysm::pack::{Manifest, ModelRead};
    let dir = temp("sound-index");
    let archive = dir.join("model.zip");
    let index = manifest("Inspection");
    let marker = b"unique-audio-payload";
    let mut writer = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    let stored = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in [
        ("ysm.json", index.as_bytes()),
        ("models/main.json", br#"{"format_version":"1.12.0","minecraft:geometry":[{"description":{"texture_width":16,"texture_height":16},"bones":[{"name":"Head"}]}]}"#.as_slice()),
        ("textures/skin.png", b"skin"),
        ("sounds/cue.ogg", marker.as_slice()),
    ] {
        writer.start_file(name, stored).unwrap();
        writer.write_all(bytes).unwrap();
    }
    drop(writer.finish().unwrap());
    let mut data = fs::read(&archive).unwrap();
    let offset = data
        .windows(marker.len())
        .position(|bytes| bytes == marker)
        .unwrap();
    data[offset] ^= 0xff;
    fs::write(&archive, data).unwrap();
    let source = Source::Zip {
        archive,
        root: String::new(),
    };
    let load = |mode| {
        Manifest::parse(index.as_bytes())
            .unwrap()
            .load(&source, mode, None)
            .unwrap()
    };
    let inspected = load(ModelRead::Inspect);
    assert_eq!(inspected.pack.sounds["cue"], "sounds/cue.ogg");
    assert!(!inspected.files.contains_key("sounds/cue.ogg"));
    let worn = load(ModelRead::Wear);
    assert!(worn.pack.sounds.is_empty());
    assert!(!worn.files.contains_key("sounds/cue.ogg"));
}
