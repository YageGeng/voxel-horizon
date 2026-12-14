//! Mapping file paths under `content/` to content kinds and ids.

use std::path::Path;

use voxel_block::{LocationError, ResourceLocation};

/// What a file under `content/` is.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum ContentKind {
    /// `assets/<ns>/blockstates/<block>.json`.
    BlockState,
    /// `assets/<ns>/models/<path>.json`.
    Model,
    /// `assets/<ns>/textures/<path>.png`.
    Texture,
    /// `assets/<ns>/textures/<path>.png.mcmeta`.
    McMeta,
    /// `assets/<ns>/textures/<path>.json`, built from other textures at load time.
    CompositeTexture,
    /// `data/<ns>/block/<block>.json`.
    BlockData,
    /// Shared half-open voxel bounds, in atlas order.
    PlantShapes,
    /// `data/<ns>/tags/block/<tag>.json`.
    Tag,
    /// `data/<ns>/tags/item/<tag>.json`.
    ItemTag,
    /// `data/<ns>/recipe/<recipe>.json`.
    Recipe,
    /// `data/<ns>/data_maps/item/furnace_fuels.json`, NeoForge's fuel data map.
    Fuels,
    /// `data/<ns>/worldgen/settings.json`.
    Worldgen,
    /// `data/<ns>/hotbar.json`.
    Hotbar,
    /// `data/<ns>/item/<item>.json`, for items that are not blocks.
    ItemData,
    /// `assets/<ns>/lang/<locale>.json`, display strings by key.
    Lang,
    /// A namespace's sound event definitions.
    SoundEvents,
    /// An Ogg Vorbis file under the namespace's sounds directory.
    SoundClip,
}

impl ContentKind {
    /// The pack folder every content path starts with.
    pub(crate) const ROOT: &str = "content";

    /// Classifies `content/<assets|data>/<ns>/...` into a kind and id.
    ///
    /// Returns `Ok(None)` for files outside the layout.
    ///
    /// # Errors
    /// A layout file whose name is not a valid id.
    #[cfg(any(test, feature = "client"))]
    pub(crate) fn classify(
        path: &Path,
    ) -> Result<Option<(ContentKind, ResourceLocation)>, LocationError> {
        let Ok(relative) = path.strip_prefix(Self::ROOT) else {
            return Ok(None);
        };
        Self::classify_relative(relative, |_| true)
    }

    /// Classifies the rule files and texture names inside a content directory.
    pub(crate) fn classify_rules(
        relative: &Path,
    ) -> Result<Option<(Self, ResourceLocation)>, LocationError> {
        Self::classify_relative(relative, |kind| {
            !matches!(
                kind,
                Self::McMeta | Self::Lang | Self::SoundEvents | Self::SoundClip
            )
        })
    }

    /// Classifies the selected kinds relative to the pack root before validating their IDs.
    fn classify_relative(
        relative: &Path,
        include: impl FnOnce(Self) -> bool,
    ) -> Result<Option<(Self, ResourceLocation)>, LocationError> {
        let parts: Vec<&str> =
            relative.iter().filter_map(|part| part.to_str()).collect();
        let [side, namespace, rest @ ..] = parts.as_slice() else {
            return Ok(None);
        };
        let rest = rest.join("/");
        let found = match *side {
            "assets" => ContentKind::asset(&rest),
            "data" => ContentKind::data(&rest),
            _ => None,
        };
        found
            .filter(|(kind, _)| include(*kind))
            .map(|(kind, id_path)| {
                Ok((kind, ResourceLocation::new(namespace, &id_path)?))
            })
            .transpose()
    }

    /// Kind and id path of a file under `assets/<ns>/`.
    fn asset(rest: &str) -> Option<(ContentKind, String)> {
        if rest == "sounds.json" {
            return Some((Self::SoundEvents, "sounds".to_owned()));
        }
        if let Some(name) = rest.strip_prefix("sounds/") {
            return Some((
                Self::SoundClip,
                name.strip_suffix(".ogg")?.to_owned(),
            ));
        }
        if let Some(name) = rest.strip_prefix("blockstates/") {
            return Some((
                ContentKind::BlockState,
                name.strip_suffix(".json")?.to_owned(),
            ));
        }
        if let Some(name) = rest.strip_prefix("models/") {
            return Some((
                ContentKind::Model,
                name.strip_suffix(".json")?.to_owned(),
            ));
        }
        if let Some(locale) = rest.strip_prefix("lang/") {
            return Some((
                ContentKind::Lang,
                locale.strip_suffix(".json")?.to_owned(),
            ));
        }
        let name = rest.strip_prefix("textures/")?;
        if let Some(texture) = name.strip_suffix(".png.mcmeta") {
            return Some((ContentKind::McMeta, texture.to_owned()));
        }
        if let Some(texture) = name.strip_suffix(".json") {
            return Some((ContentKind::CompositeTexture, texture.to_owned()));
        }
        Some((ContentKind::Texture, name.strip_suffix(".png")?.to_owned()))
    }

    /// Kind and id path of a file under `data/<ns>/`.
    fn data(rest: &str) -> Option<(ContentKind, String)> {
        match rest {
            "plant_shapes.json" => {
                return Some((
                    ContentKind::PlantShapes,
                    "plant_shapes".to_owned(),
                ));
            },
            "worldgen/settings.json" => {
                return Some((
                    ContentKind::Worldgen,
                    "worldgen/settings".to_owned(),
                ));
            },
            "hotbar.json" => {
                return Some((ContentKind::Hotbar, "hotbar".to_owned()));
            },
            "data_maps/item/furnace_fuels.json" => {
                return Some((ContentKind::Fuels, "furnace_fuels".to_owned()));
            },
            _ => {},
        }
        if let Some(name) = rest.strip_prefix("block/") {
            return Some((
                ContentKind::BlockData,
                name.strip_suffix(".json")?.to_owned(),
            ));
        }
        if let Some(name) = rest.strip_prefix("item/") {
            return Some((
                ContentKind::ItemData,
                name.strip_suffix(".json")?.to_owned(),
            ));
        }
        let (kind, name) = [
            ("tags/block/", ContentKind::Tag),
            ("tags/item/", ContentKind::ItemTag),
            ("recipe/", ContentKind::Recipe),
        ]
        .into_iter()
        .find_map(|(prefix, kind)| Some((kind, rest.strip_prefix(prefix)?)))?;
        Some((kind, name.strip_suffix(".json")?.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// Classifies `path`, unwrapping the id.
    fn kind_of(path: &str) -> Option<(ContentKind, String)> {
        ContentKind::classify(Path::new(path))
            .unwrap()
            .map(|(kind, id)| (kind, id.to_string()))
    }

    /// Every layout path maps to its kind and id; others are skipped.
    #[test]
    fn classifies_layout_paths() {
        let cases = [
            (
                "content/assets/horizon/blockstates/log.json",
                ContentKind::BlockState,
                "horizon:log",
            ),
            (
                "content/assets/horizon/models/block/cube.json",
                ContentKind::Model,
                "horizon:block/cube",
            ),
            (
                "content/assets/horizon/textures/block/stone.png",
                ContentKind::Texture,
                "horizon:block/stone",
            ),
            (
                "content/assets/horizon/textures/block/water.png.mcmeta",
                ContentKind::McMeta,
                "horizon:block/water",
            ),
            (
                "content/assets/horizon/textures/block/dirt_grass.json",
                ContentKind::CompositeTexture,
                "horizon:block/dirt_grass",
            ),
            (
                "content/data/horizon/block/log.json",
                ContentKind::BlockData,
                "horizon:log",
            ),
            (
                "content/data/horizon/tags/block/replaceable.json",
                ContentKind::Tag,
                "horizon:replaceable",
            ),
            (
                "content/data/horizon/tags/item/logs.json",
                ContentKind::ItemTag,
                "horizon:logs",
            ),
            (
                "content/data/horizon/recipe/stick.json",
                ContentKind::Recipe,
                "horizon:stick",
            ),
            (
                "content/data/horizon/data_maps/item/furnace_fuels.json",
                ContentKind::Fuels,
                "horizon:furnace_fuels",
            ),
            (
                "content/data/horizon/worldgen/settings.json",
                ContentKind::Worldgen,
                "horizon:worldgen/settings",
            ),
            (
                "content/data/horizon/hotbar.json",
                ContentKind::Hotbar,
                "horizon:hotbar",
            ),
            (
                "content/data/horizon/item/stone_pickaxe.json",
                ContentKind::ItemData,
                "horizon:stone_pickaxe",
            ),
            (
                "content/assets/horizon/lang/zh_cn.json",
                ContentKind::Lang,
                "horizon:zh_cn",
            ),
        ];
        for (path, kind, id) in cases {
            assert_eq!(kind_of(path), Some((kind, id.to_owned())), "{path}");
        }
        assert_eq!(kind_of("content/readme.txt"), None);
        assert_eq!(
            kind_of("content/assets/horizon/sounds/a.ogg"),
            Some((ContentKind::SoundClip, "horizon:a".into()))
        );
        assert_eq!(
            kind_of("content/assets/other/sounds.json"),
            Some((ContentKind::SoundEvents, "other:sounds".into()))
        );
    }

    /// Malformed names are errors, not silently skipped files.
    #[test]
    fn bad_file_name_is_error() {
        let err = ContentKind::classify(Path::new(
            "content/assets/horizon/blockstates/Log.json",
        ))
        .unwrap_err();
        assert!(err.text.contains("Log"));
    }
}
