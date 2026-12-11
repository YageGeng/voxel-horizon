//! The player models on offer, the built-in one first and then those in the model folder,
//! and loading the chosen one off the main thread.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use bevy::asset::RenderAssetUsages;
use bevy::image::{CompressedImageFormats, ImageSampler, ImageType};
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{AsyncComputeTaskPool, Task};
use typed_builder::TypedBuilder;
use voxel_assets::{PreparedSound, Translations};
use voxel_player::{LocalPlayer, Player};
use voxel_ui::{AvatarSettings, GameSettings};
use voxel_ysm::library::{Entry, EntryMeta, Library, PackInfo, Source};
use voxel_ysm::pack::{Fallback, Manifest, ModelRead, Pack, PackError};

use super::AvatarAppearance;
use super::assets::{AvatarAssets, RigStores};

/// The built-in model's folder.
const BUILTIN_DIR: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/ysm/default");

/// What a load ends with: the model, or why it cannot be worn.
type Loaded = Result<LoadedPack, String>;

/// How a completed model load is used.
#[derive(Clone, Copy, Eq, PartialEq)]
enum LoadTarget {
    /// A saved selection, which falls back to the built-in model if it fails.
    Startup,
    /// An explicit request to wear a model on the local player.
    Local,
    /// A model referenced by an appearance or needed as a fallback.
    Cache,
}

/// The requested model, what will use it, and the task that reads it.
type ModelLoad = (String, LoadTarget, Task<Loaded>);

/// The player controlled by this client.
type LocalWearer = (With<Player>, With<LocalPlayer>);

/// A model read, built and decoded off the main thread.
pub struct LoadedPack {
    /// The model.
    pub pack: Arc<Pack>,
    /// Its textures by name (file stem), in index order.
    pub textures: Vec<(String, Image)>,
    /// Model-local clips validated on the loading task.
    pub sounds: HashMap<String, PreparedSound>,
}

impl LoadedPack {
    /// Reads the model `id` at `source`, filling the animations it lacks from `fallback`,
    /// and prepares its textures and optional sound clips.
    fn read(id: &str, source: &Source, fallback: Option<&Fallback>) -> Loaded {
        let build = || -> Result<_, PackError> {
            let manifest = Manifest::parse(&source.manifest()?)?;
            let names = manifest.texture_names();
            let model = manifest.load(source, ModelRead::Wear, fallback)?;
            Ok((model.pack, model.diagnostics, model.files, names))
        };
        let (pack, diagnostics, mut files, names) =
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
        let sounds: HashMap<_, _> = pack
            .sounds
            .iter()
            .filter_map(|(name, path)| {
                let bytes = files.remove(path)?;
                match PreparedSound::from_bytes(bytes.into()) {
                    Ok(clip) => Some((name.clone(), clip)),
                    Err(error) => {
                        tracing::warn!(
                            "skipping player model {id} sound {path}: {error}"
                        );
                        None
                    },
                }
            })
            .collect();
        tracing::info!(
            "read player model {} with {} bones, {} animations and {} sounds",
            id,
            pack.main.skeleton.bones.len(),
            pack.animations.names().count(),
            sounds.len()
        );
        Ok(Self {
            pack: Arc::new(pack),
            textures,
            sounds,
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
    #[builder(default)]
    dir: Option<PathBuf>,
    /// The built-in model's folder.
    #[builder(default = PathBuf::from(BUILTIN_DIR))]
    builtin: PathBuf,
    /// The models: the built-in one first, then the model folder's.
    #[builder(default)]
    scanned: Library,
    /// Verified entries take precedence over all local filenames during a network session.
    #[builder(default)]
    remote: Option<Library>,
    /// Advertised choices that can be requested before their bytes are cached.
    #[builder(default)]
    pub(super) downloadable: BTreeSet<String>,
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
    #[builder(default, setter(skip))]
    loading: Option<ModelLoad>,
    /// Background loads that failed and can be retried after a fresh scan.
    #[builder(default)]
    failed_cache: HashSet<String>,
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

    /// Indicates that local appearance components are controlled by the server.
    pub(super) fn remote_active(&self) -> bool {
        self.remote.is_some()
    }

    /// Starts or releases an authoritative catalog and invalidates rigs keyed by local names.
    pub fn set_remote_catalog(
        world: &mut World,
        models: Option<BTreeSet<String>>,
    ) {
        if !world.contains_resource::<Self>() {
            if models.is_none() {
                return;
            }
            world.insert_resource(Self::new(None));
        }
        let mut library = world.resource_mut::<Self>();
        if models.is_none() && library.remote.is_none() {
            return;
        }
        library.loading = None;
        library.pending = None;
        library.failed_cache.clear();
        library.remote = models.as_ref().map(|_| {
            Self::scan(None, library.builtin.clone(), &library.locale)
        });
        library.downloadable = models.unwrap_or_default();
        if let Some(mut assets) = world.get_resource_mut::<AvatarAssets>() {
            assets.rigs.retain(|id, _| id == AvatarSettings::BUILTIN);
        }
    }

    /// Registers the selected model inside an archive whose content digest the caller verified.
    pub fn register_remote_pack(
        &mut self,
        model_id: &str,
        archive: &Path,
    ) -> Result<(), String> {
        let catalog = self.remote.as_mut().ok_or("no remote catalog")?;
        let filename =
            model_id.split('/').next().ok_or("empty archive name")?;
        let mut entry = Library::archive(archive, filename, &self.locale)
            .entries
            .into_iter()
            .find(|entry| entry.id == model_id)
            .ok_or("model missing from downloaded archive")?;
        if let Err(error) = &entry.meta {
            return Err(error.clone());
        }
        // A remote archive is indexed independently of the local pack headings.
        entry.pack = None;
        catalog.entries.retain(|existing| existing.id != model_id);
        catalog.entries.push(entry);
        self.downloadable.remove(model_id);
        self.failed_cache.remove(model_id);
        Ok(())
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
        // The server owns the visible catalog throughout a remote session.
        if self.remote_active() {
            return;
        }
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
            if let Some(remote) = &mut self.remote {
                remote.select_locale(locale);
            }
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
        &self.remote.as_ref().unwrap_or(&self.scanned).entries
    }

    /// The packs entries belong to.
    #[must_use]
    pub fn packs(&self) -> &[PackInfo] {
        &self.remote.as_ref().unwrap_or(&self.scanned).packs
    }

    /// The model loading, or waiting for the first listing to load, if any.
    #[must_use]
    pub fn loading(&self) -> Option<&str> {
        self.loading
            .as_ref()
            .map(|(id, _, _)| id.as_str())
            .or(self.pending.as_deref())
    }

    /// The model explicitly selected by the local client, including its startup choice.
    pub(super) fn local_loading(&self) -> Option<&str> {
        self.loading
            .as_ref()
            .filter(|(_, target, _)| *target != LoadTarget::Cache)
            .map(|(id, _, _)| id.as_str())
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
        self.request_for(id, LoadTarget::Local)
    }

    /// Starts loading the model for a local choice or an independent cache fill.
    fn request_for(&mut self, id: &str, target: LoadTarget) -> bool {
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
        tracing::debug!("loading player model {}", id);
        let fallback = (id != AvatarSettings::BUILTIN)
            .then(|| (Arc::clone(&self.fallback), self.builtin.clone()));
        let task_id = id.to_owned();
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let fallback = fallback.as_ref().and_then(|(cell, builtin)| {
                cell.get_or_init(|| Self::read_fallback(builtin)).as_ref()
            });
            LoadedPack::read(&task_id, &source, fallback)
        });
        self.loading = Some((id.to_owned(), target, task));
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
        library.failed_cache.clear();
        let Some(saved) = library.pending.take() else {
            return;
        };
        // Settings can change while the initial scan runs.
        let saved = settings
            .as_deref()
            .map_or(saved, |settings| settings.avatar.model.clone());
        if !library.request_for(&saved, LoadTarget::Startup) {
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
        self.request_for(AvatarSettings::BUILTIN, LoadTarget::Startup);
    }

    /// Queues a missing rig referenced by a player after the foreground request finishes.
    pub(super) fn load_appearances(
        mut library: ResMut<'_, Self>,
        assets: Res<'_, AvatarAssets>,
        players: Query<'_, '_, &AvatarAppearance, With<Player>>,
    ) {
        if library.loading().is_some() {
            return;
        }
        // Always make the fallback available, including when the saved model is custom.
        let wanted = std::iter::once(AvatarSettings::BUILTIN)
            .chain(players.iter().map(|appearance| appearance.model.as_str()));
        if let Some(id) = wanted
            .filter(|id| {
                !assets.rigs.contains_key(*id)
                    && !library.failed_cache.contains(*id)
            })
            .find(|id| {
                library
                    .entries()
                    .iter()
                    .any(|entry| entry.id == *id && entry.meta.is_ok())
            })
        {
            library
                .bypass_change_detection()
                .request_for(id, LoadTarget::Cache);
        }
    }

    /// Caches a completed rig and applies explicit local selections to the local appearance.
    pub(super) fn finish(
        mut library: ResMut<'_, Self>,
        mut assets: ResMut<'_, AvatarAssets>,
        mut settings: Option<ResMut<'_, GameSettings>>,
        mut stores: RigStores<'_>,
        local: Query<'_, '_, (Entity, Option<&AvatarAppearance>), LocalWearer>,
        mut commands: Commands<'_, '_>,
    ) {
        // Polling is not a change: the model screen redraws only when the load ends.
        let Some((id, _, task)) =
            &mut library.bypass_change_detection().loading
        else {
            return;
        };
        let loaded = if assets.rigs.contains_key(id) {
            Some(Ok(None))
        } else {
            check_ready(task).map(|loaded| loaded.map(Some))
        };
        let Some(loaded) = loaded else {
            return;
        };
        let Some((id, target, _)) =
            library.bypass_change_detection().loading.take()
        else {
            return;
        };
        match loaded {
            Ok(loaded) => {
                if let Some(loaded) = loaded {
                    tracing::info!("cached avatar rig {}", id);
                    assets
                        .rigs
                        .insert(id.clone(), stores.rig(id.clone(), loaded));
                }
                if target == LoadTarget::Cache {
                    return;
                }
                library.error = None;
                // At startup the settings already name the desired model.
                if target == LoadTarget::Local {
                    let texture =
                        if let Some(settings) = settings.as_deref_mut() {
                            if settings.avatar.model != id {
                                settings.avatar.model.clone_from(&id);
                                settings.avatar.texture.clear();
                            }
                            settings.avatar.texture.clone()
                        } else {
                            local
                                .single()
                                .ok()
                                .and_then(|(_, appearance)| appearance)
                                .filter(|appearance| appearance.model == id)
                                .map_or_else(String::new, |appearance| {
                                    appearance.texture.clone()
                                })
                        };
                    // The server echoes accepted local choices in remote sessions.
                    if library.remote.is_none()
                        && let Ok((player, appearance)) = local.single()
                    {
                        let selected = AvatarAppearance { model: id, texture };
                        if appearance != Some(&selected) {
                            commands.entity(player).insert(selected);
                        }
                    }
                }
            },
            Err(error) => {
                tracing::warn!("cannot load player model {}: {}", id, error);
                // A failed cache load also frees the loader for the next requested rig.
                library.failed_cache.insert(id.clone());
                if target == LoadTarget::Cache {
                    return;
                }
                let fall_back = target == LoadTarget::Startup
                    && id != AvatarSettings::BUILTIN
                    && settings
                        .as_deref()
                        .is_some_and(|settings| settings.avatar.model == id);
                if fall_back {
                    // The saved model failed at startup: wear the built-in one instead.
                    library.wear_builtin(settings.as_deref_mut());
                } else if id == AvatarSettings::BUILTIN
                    && assets.rigs.is_empty()
                {
                    tracing::error!(
                        "the built-in player model cannot be loaded; the player has no avatar"
                    );
                }
                library.error = Some((id, error));
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the wearing loader and playback decoder over a user's optional community model collection.
    #[test]
    #[ignore = "requires YSM_MODEL_DIR pointing to a local collection of models with sounds"]
    fn decode_community_model_sounds() {
        let dir = std::env::var_os("YSM_MODEL_DIR").expect("set YSM_MODEL_DIR");
        let library = Library::scan(Path::new(&dir), "zh_cn");
        let mut clips = 0;
        let mut samples = 0;
        let mut triggered = 0;
        for entry in &library.entries {
            let loaded =
                LoadedPack::read(&entry.id, &entry.source, None).unwrap();
            assert_eq!(
                loaded.sounds.len(),
                loaded.pack.sounds.len(),
                "{}",
                entry.id
            );
            // Exercise the same animator entry point that the in-game roulette uses.
            let mut animator = voxel_ysm::controller::Animator::new(
                Arc::clone(&loaded.pack),
                1,
            );
            animator.enable_sounds();
            let state =
                voxel_ysm::EntityState::builder().on_ground(true).build();
            let hand = voxel_ysm::controller::HandInput::default();
            let frame = voxel_ysm::controller::FrameInput::builder()
                .state(&state)
                .main_hand(&hand)
                .off_hand(&hand)
                .dt(1. / 60.)
                .build();
            for action in loaded
                .pack
                .animations
                .names()
                .filter(|name| name.starts_with("extra"))
            {
                assert!(animator.play_extra(action));
                for _ in 0..16 {
                    animator.update(&frame);
                    for event in animator.drain_sounds() {
                        if let voxel_ysm::sound::SoundAction::Play(play) =
                            event.action
                            && event.scope.active()
                            && loaded.sounds.contains_key(play.name.as_ref())
                        {
                            println!(
                                "{} / {action} -> {}",
                                entry.id, play.name
                            );
                            triggered += 1;
                        }
                    }
                }
            }
            let mut assets = Assets::default();
            for (name, sound) in loaded.sounds {
                let clip = sound.register(&mut assets);
                let source = assets.get(clip.handle()).unwrap();
                let pcm = PreparedSound::stream(source, false).unwrap();
                let mut count = 0_usize;
                for sample in pcm {
                    assert!(sample.is_finite(), "{} / {name}", entry.id);
                    count += 1;
                }
                assert!(count > 0, "{} / {name}", entry.id);
                clips += 1;
                samples += count;
            }
        }
        assert!(clips > 0);
        println!(
            "decoded {clips} sounds from {} models ({samples} samples, {triggered} matching roulette sound events)",
            library.entries.len()
        );
    }
}
