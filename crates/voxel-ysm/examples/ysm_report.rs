//! Loads every model in a model folder as the game would, filling missing animations from
//! the built-in model, and prints what each load reports, for checking community packs
//! against this runtime.
//!
//! `cargo run -p voxel-ysm --example ysm_report -- <model-folder> [locale]`

use std::path::{Path, PathBuf};

use voxel_ysm::library::{Entry, Library};
use voxel_ysm::pack::{Fallback, Manifest, ModelRead, PackError};

/// The built-in model, whose animations complete the others'.
const BUILTIN: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/ysm/default");

/// Builds the model `entry` names, as the game does.
fn build(entry: &Entry, fallback: &Fallback) -> Result<String, PackError> {
    let manifest = Manifest::parse(&entry.source.manifest()?)?;
    let model =
        manifest.load(&entry.source, ModelRead::Inspect, Some(fallback))?;
    let (pack, diagnostics) = (model.pack, model.diagnostics);
    let animations = pack.animations.names().count();
    let bones = pack.main.skeleton.bones.len();
    let mut report = format!(
        "ok: {bones} bones, {animations} animations, {} sounds",
        pack.sounds.len()
    );
    let slots: Vec<String> = pack
        .controllers
        .slots
        .iter()
        .map(|slot| {
            let by = match (&slot.bedrock, &slot.coded) {
                (Some(_), Some(_)) => "bedrock+function",
                (Some(_), None) => "bedrock",
                _ => "function",
            };
            format!("{}({by})", slot.key.name)
        })
        .collect();
    if !slots.is_empty() {
        report.push_str("\n    controller slots: ");
        report.push_str(&slots.join(", "));
    }
    let events = &pack.controllers.events;
    if !events.init.is_empty() || !events.update.is_empty() {
        use std::fmt::Write as _;
        write!(
            report,
            "\n    player events: {} init, {} update",
            events.init.len(),
            events.update.len()
        )
        .expect("writing to a String");
    }
    if let Some(summary) = diagnostics.summary() {
        report.push_str("\n    ");
        report.push_str(&summary);
    }
    Ok(report)
}

/// Reports on every model in the folder named by the first argument.
fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(dir) = args.next().map(PathBuf::from) else {
        eprintln!("usage: ysm_report <model-folder> [locale]");
        std::process::exit(2);
    };
    let fallback = Fallback::read_dir(Path::new(BUILTIN))
        .expect("the built-in model's animations");
    let locale = args.next().unwrap_or_else(|| "zh_cn".into());
    let library = Library::scan(&dir, &locale.to_string_lossy());
    println!(
        "{} models in {} packs under {}",
        library.entries.len(),
        library.packs.len(),
        dir.display()
    );
    for entry in &library.entries {
        let pack = entry
            .pack
            .and_then(|pack| library.packs.get(pack))
            .map_or(String::new(), |pack| format!(" [{}]", pack.name));
        let (name, report) = match &entry.meta {
            Err(error) => ("", format!("unreadable index: {error}")),
            Ok(meta) => (
                meta.metadata.name.as_str(),
                build(entry, &fallback)
                    .unwrap_or_else(|error| format!("cannot load: {error}")),
            ),
        };
        println!("{}{pack} {name}\n    {report}", entry.id);
    }
}
