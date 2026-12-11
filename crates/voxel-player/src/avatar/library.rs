//! The player models on offer, the built-in one first and then those in the model folder,
//! and loading the chosen one off the main thread.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use bevy::asset::RenderAssetUsages;
use bevy::image::{CompressedImageFormats, ImageSampler, ImageType};
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{AsyncComputeTaskPool, Task};
use typed_builder::TypedBuilder;
use voxel_assets::Translations;
use voxel_ysm::library::{Entry, EntryMeta, Library, PackInfo, Source};
use voxel_ysm::pack::{Fallback, Manifest, Pack, PackError};

use super::assets::{AvatarAssets, RigStores};
use super::first_person::FirstPersonArms;
use super::rig::{AvatarRoot, HasAvatar};
use crate::{AvatarSettings, GameSettings};

/// The built-in model's folder.
const BUILTIN_DIR: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/ysm/default");

/// The entities an avatar is made of: the body's root and the first-person arms' holder,
/// each with its bones below.
type Worn = Or<(With<AvatarRoot>, With<FirstPersonArms>)>;

/// What a load ends with: the model, or why it cannot be worn.
type Loaded = Result<LoadedPack, String>;

/// A model read, built and decoded off the main thread.
pub struct LoadedPack {
    /// The model.
    pub pack: Arc<Pack>,
    /// Its textures by name (file stem), in index order.
    pub textures: Vec<(String, Image)>,
}

impl LoadedPack {
    /// Reads the model `id` at `source`, filling the animations it lacks from `fallback`,
    /// and decodes its textures.
    fn read(id: &str, source: &Source, fallback: Option<&Fallback>) -> Loaded {
        let build = || -> Result<_, PackError> {
            let manifest = Manifest::parse(&source.manifest()?)?;
            let files = manifest.read_source(source, true)?;
            let names = manifest.texture_names();
            let (pack, diagnostics) = Pack::build(manifest, &files, fallback)?;
            Ok((pack, diagnostics, files, names))
        };
        let (pack, diagnostics, files, names) =
            build().map_err(|error| error.to_string())?;
        if let Some(summary) = diagnostics.summary() {
            tracing::warn!("player model {}: {}", id, summary);
        }
        let textures: Vec<_> = pack
            .textures
            .iter()
            .zip(names)
            .filter_map(|(path, name)| {
                let extension = Path::new(path)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or("png");
                let image = Image::from_buffer(
                    files.get(path)?,
                    ImageType::Extension(extension),
                    CompressedImageFormats::NONE,
                    true,
                    ImageSampler::nearest(),
                    RenderAssetUsages::default(),
                );
                match image {
                    Ok(image) => Some((name, image)),
                    Err(error) => {
                        tracing::warn!(
                            "player model {}: texture {}: {}",
                            id,
                            path,
                            error
                        );
                        None
                    },
                }
            })
            .collect();
        if textures.is_empty() {
            return Err("no texture could be read".to_owned());
        }
        tracing::info!(
            "read player model {} with {} bones and {} animations",
            id,
            pack.main.skeleton.bones.len(),
            pack.animations.names().count()
        );
        Ok(Self {
            pack: Arc::new(pack),
            textures,
        })
    }
}

/// The player models on offer and the one loading.
#[derive(Resource, TypedBuilder)]
// Built only by `AvatarLibrary::new`; its task type is private.
#[builder(
    builder_method(vis = ""),
    builder_type(vis = ""),
    build_method(vis = "")
)]
pub struct AvatarLibrary {
    /// The model folder, if there is one.
    dir: Option<PathBuf>,
    /// The built-in model's folder.
    #[builder(default = PathBuf::from(BUILTIN_DIR))]
    builtin: PathBuf,
    /// The models: the built-in one first, then the model folder's.
    #[builder(default)]
    scanned: Library,
    /// Language in which the current catalog should be displayed.
    #[builder(default)]
    locale: String,
    /// A listing in progress, which replaces `scanned` when done.
    #[builder(default)]
    scanning: Option<Task<(Library, String)>>,
    /// A model asked for before the first listing finished: the saved one at startup.
    #[builder(default)]
    pending: Option<String>,
    /// The model loading and its task; dropping the task cancels it.
    #[builder(default)]
    loading: Option<(String, Task<Loaded>)>,
    /// The last model that failed to load, and why.
    #[builder(default)]
    error: Option<(String, String)>,
    /// The built-in model's animations, read once by the first load that needs them.
    #[builder(default)]
    fallback: Arc<OnceLock<Option<Fallback>>>,
}

impl AvatarLibrary {
    /// A library over the model folder `dir`, created if missing; without one only the
    /// built-in model is offered. Nothing is scanned until [`Self::rescan`].
    #[must_use]
    pub fn new(dir: Option<PathBuf>) -> Self {
        let dir = dir.filter(|dir| match std::fs::create_dir_all(dir) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(
                    "cannot create the model folder {}: {}",
                    dir.display(),
                    error
                );
                false
            },
        });
        Self::builder().dir(dir).build()
    }

    /// The model folder, if there is one.
    #[must_use]
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Lists the models again in the background, naming packs in language `locale` (such
    /// as `zh_cn`); the current list stays until the new one is done.
    pub fn rescan(&mut self, locale: &str) {
        self.select_locale(locale);
        let (dir, builtin, locale) =
            (self.dir.clone(), self.builtin.clone(), locale.to_owned());
        self.scanning = Some(AsyncComputeTaskPool::get().spawn(async move {
            (Self::scan(dir.as_deref(), builtin, &locale), locale)
        }));
    }

    /// Switches the catalog language immediately, including while a refresh is pending.
    fn select_locale(&mut self, locale: &str) {
        if self.locale != locale {
            self.scanned.select_locale(locale);
            locale.clone_into(&mut self.locale);
        }
    }

    /// Updates the visible catalog before a completed scan is applied or an open menu draws.
    pub(super) fn sync_locale(
        mut library: ResMut<'_, Self>,
        settings: Option<Res<'_, GameSettings>>,
        translations: Option<Res<'_, Translations>>,
    ) {
        if let (Some(settings), Some(translations)) = (settings, translations) {
            let locale = settings.locale(&translations);
            if locale != library.locale {
                library.select_locale(locale);
            }
        }
    }

    /// Whether a listing is in progress.
    #[must_use]
    pub fn scanning(&self) -> bool {
        self.scanning.is_some()
    }

    /// The built-in model at `builtin`, then the models in `dir`, packs named in `locale`.
    fn scan(dir: Option<&Path>, builtin: PathBuf, locale: &str) -> Library {
        let mut scanned = dir
            .map(|dir| Library::scan(dir, locale))
            .unwrap_or_default();
        let builtin = Source::Folder(builtin);
        scanned.entries.insert(
            0,
            Entry::builder()
                .id(AvatarSettings::BUILTIN.to_owned())
                .meta(EntryMeta::read_for(&builtin, locale))
                .source(builtin)
                .build(),
        );
        tracing::info!(
            "found {} player models in {} packs",
            scanned.entries.len(),
            scanned.packs.len()
        );
        scanned
    }

    /// The models: the built-in one first, then the model folder's in path order.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.scanned.entries
    }

    /// The packs entries belong to.
    #[must_use]
    pub fn packs(&self) -> &[PackInfo] {
        &self.scanned.packs
    }

    /// The model loading, or waiting for the first listing to load, if any.
    #[must_use]
    pub fn loading(&self) -> Option<&str> {
        self.loading
            .as_ref()
            .map(|(id, _)| id.as_str())
            .or(self.pending.as_deref())
    }

    /// Whether a listing is in progress: the run condition of [`Self::listed`].
    pub(super) fn listing(library: Res<'_, Self>) -> bool {
        library.scanning()
    }

    /// Whether a model is loading: the run condition of [`Self::finish`].
    pub(super) fn busy(library: Res<'_, Self>) -> bool {
        library.loading.is_some()
    }

    /// The last model that failed to load and why, until one loads.
    #[must_use]
    pub fn error(&self) -> Option<(&str, &str)> {
        self.error
            .as_ref()
            .map(|(id, error)| (id.as_str(), error.as_str()))
    }

    /// Starts loading model `id` in the background, abandoning any load in progress; false,
    /// with the error recorded, if the list has no readable model by that id.
    pub fn request(&mut self, id: &str) -> bool {
        let entry = self.entries().iter().find(|entry| entry.id == id);
        let source = match entry.map(|entry| (&entry.meta, &entry.source)) {
            Some((Ok(_), source)) => source.clone(),
            Some((Err(error), _)) => {
                self.error = Some((id.to_owned(), error.clone()));
                return false;
            },
            None => {
                self.error = Some((id.to_owned(), "not found".to_owned()));
                return false;
            },
        };
        // Models other than the built-in one borrow its animations for what they lack.
        let fallback = (id != AvatarSettings::BUILTIN)
            .then(|| (Arc::clone(&self.fallback), self.builtin.clone()));
        let task_id = id.to_owned();
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let fallback = fallback.as_ref().and_then(|(cell, builtin)| {
                cell.get_or_init(|| Self::read_fallback(builtin)).as_ref()
            });
            LoadedPack::read(&task_id, &source, fallback)
        });
        self.loading = Some((id.to_owned(), task));
        true
    }

    /// The built-in model's animations at `builtin`, or `None` if they cannot be read.
    fn read_fallback(builtin: &Path) -> Option<Fallback> {
        Fallback::read_dir(builtin)
            .inspect_err(|error| {
                tracing::warn!(
                    "cannot read the built-in model's animations: {}",
                    error
                );
            })
            .ok()
    }

    /// Lists the models; the saved one, else the built-in one, loads once they are listed.
    pub(super) fn start(
        mut library: ResMut<'_, Self>,
        settings: Option<Res<'_, GameSettings>>,
        translations: Option<Res<'_, Translations>>,
    ) {
        let locale = settings
            .as_deref()
            .zip(translations.as_deref())
            .map_or(Translations::FALLBACK, |(settings, translations)| {
                settings.locale(translations)
            });
        library.rescan(locale);
        library.pending = Some(settings.map_or_else(
            || AvatarSettings::BUILTIN.to_owned(),
            |settings| settings.avatar.model.clone(),
        ));
    }

    /// Once a listing finishes, shows it, and loads the model waiting for it: the saved
    /// one, else the built-in one.
    pub(super) fn listed(
        mut library: ResMut<'_, Self>,
        mut settings: Option<ResMut<'_, GameSettings>>,
    ) {
        // Polling is not a change: the model screen redraws only when the list arrives.
        let Some(task) = &mut library.bypass_change_detection().scanning else {
            return;
        };
        let Some((mut scanned, locale)) = check_ready(task) else {
            return;
        };
        if locale != library.locale {
            scanned.select_locale(&library.locale);
        }
        library.scanning = None;
        library.scanned = scanned;
        let Some(saved) = library.pending.take() else {
            return;
        };
        if !library.request(&saved) {
            tracing::warn!(
                "saved player model {} is unavailable; wearing the built-in one",
                saved
            );
            library.wear_builtin(settings.as_deref_mut());
        }
    }

    /// Loads the built-in model in place of a saved one that cannot be worn, and saves
    /// that choice.
    fn wear_builtin(&mut self, settings: Option<&mut GameSettings>) {
        if let Some(settings) = settings {
            settings.avatar.model = AvatarSettings::BUILTIN.to_owned();
        }
        self.request(AvatarSettings::BUILTIN);
    }

    /// Once a load finishes, replaces the worn avatar with the new model, or reports why it
    /// failed and keeps the current one.
    #[expect(
        clippy::too_many_arguments,
        reason = "a swap touches the library, the settings, the rig and the old avatar"
    )]
    pub(super) fn finish(
        mut library: ResMut<'_, Self>,
        mut assets: ResMut<'_, AvatarAssets>,
        mut settings: Option<ResMut<'_, GameSettings>>,
        mut stores: RigStores<'_>,
        worn: Query<'_, '_, Entity, Worn>,
        wearers: Query<'_, '_, Entity, With<HasAvatar>>,
        mut commands: Commands<'_, '_>,
    ) {
        // Polling is not a change: the model screen redraws only when the load ends.
        let Some((_, task)) = &mut library.bypass_change_detection().loading
        else {
            return;
        };
        let Some(loaded) = check_ready(task) else {
            return;
        };
        let Some((id, _)) = library.loading.take() else {
            return;
        };
        match loaded {
            Ok(loaded) => {
                let texture = match settings.as_deref_mut() {
                    Some(settings) if settings.avatar.model == id => {
                        settings.avatar.texture.clone()
                    },
                    // A newly chosen model starts on its own default texture.
                    Some(settings) => {
                        settings.avatar.model.clone_from(&id);
                        settings.avatar.texture.clear();
                        String::new()
                    },
                    None => String::new(),
                };
                for entity in &worn {
                    commands.entity(entity).despawn();
                }
                for player in &wearers {
                    commands.entity(player).remove::<HasAvatar>();
                }
                tracing::info!("wearing player model {}", id);
                assets.rig = Some(stores.rig(id, loaded, &texture));
                library.error = None;
            },
            Err(error) => {
                tracing::warn!("cannot load player model {}: {}", id, error);
                let fall_back =
                    assets.rig.is_none() && id != AvatarSettings::BUILTIN;
                library.error = Some((id, error));
                if fall_back {
                    // The saved model failed at startup: wear the built-in one instead.
                    library.wear_builtin(settings.as_deref_mut());
                } else if assets.rig.is_none() {
                    tracing::error!(
                        "the built-in player model cannot be loaded; the player has no avatar"
                    );
                }
            },
        }
    }
}
