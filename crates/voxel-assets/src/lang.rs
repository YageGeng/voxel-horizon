//! Display strings from every namespace's `lang/<locale>.json`, in Minecraft's flat key format.

use std::collections::{BTreeMap, HashMap};

use bevy::prelude::Resource;
use voxel_block::ResourceLocation;
use voxel_inventory::Item;

use crate::{ItemDef, Items};

/// Display strings of every language the content pack provides.
#[derive(Clone, Debug, Default, Resource)]
pub struct Translations {
    /// Strings by key, per lowercase locale code such as `en_us`.
    locales: BTreeMap<String, HashMap<String, String>>,
}

impl Translations {
    /// Language consulted when the selected one lacks a key.
    pub const FALLBACK: &str = "en_us";
    /// Key holding a language's name written in that language.
    pub const NAME_KEY: &str = "language.name";

    /// Adds one `<ns>:<locale>` file; a key another namespace already defined is replaced.
    pub fn merge(
        &mut self,
        file: &ResourceLocation,
        entries: BTreeMap<String, String>,
    ) {
        let table = self.locales.entry(file.path().to_owned()).or_default();
        for (key, text) in entries {
            if let Some(previous) = table.insert(key.clone(), text) {
                tracing::warn!(
                    "{} replaces the {} text of `{}`, previously `{}`",
                    file,
                    file.path(),
                    key,
                    previous
                );
            }
        }
    }

    /// Text of `key` in `locale`, then in English; `None` when neither defines it.
    #[must_use]
    pub fn get(&self, locale: &str, key: &str) -> Option<&str> {
        [locale, Self::FALLBACK].into_iter().find_map(|code| {
            self.locales.get(code)?.get(key).map(String::as_str)
        })
    }

    /// Interface text: a missing key shows itself, so gaps are visible rather than blank.
    #[must_use]
    pub fn text<'a>(&'a self, locale: &str, key: &'a str) -> &'a str {
        self.get(locale, key).unwrap_or(key)
    }

    /// Whether the pack names `locale`, the condition for offering it as a language.
    #[must_use]
    pub fn offers(&self, locale: &str) -> bool {
        self.locales
            .get(locale)
            .is_some_and(|table| table.contains_key(Self::NAME_KEY))
    }

    /// The offered locale nearest to `wanted`: itself, another region of its language, else English.
    #[must_use]
    pub fn closest<'a>(&'a self, wanted: &'a str) -> &'a str {
        if self.offers(wanted) {
            return wanted;
        }
        // `zh_tw` reads `zh_cn` sooner than English.
        let language = wanted.split('_').next();
        self.languages()
            .map(|(code, _)| code)
            .find(|code| code.split('_').next() == language)
            .unwrap_or(Self::FALLBACK)
    }

    /// Selectable languages as `(code, own name)`, ordered by code.
    pub fn languages(&self) -> impl Iterator<Item = (&str, &str)> {
        self.locales.iter().filter_map(|(code, table)| {
            Some((code.as_str(), table.get(Self::NAME_KEY)?.as_str()))
        })
    }

    /// Item name in `locale`; block items share their block's key, untranslated ones show their id.
    #[must_use]
    pub fn item_name(&self, locale: &str, def: &ItemDef) -> String {
        let kind = if def.block.is_some() { "block" } else { "item" };
        let key = format!(
            "{kind}.{}.{}",
            def.name.namespace(),
            def.name.path().replace('/', ".")
        );
        self.get(locale, &key)
            .map_or_else(|| def.name.to_string(), str::to_owned)
    }

    /// Name in `locale` of `item`, or `None` if `items` does not know it.
    #[must_use]
    pub fn name_of(
        &self,
        locale: &str,
        items: &Items,
        item: Item,
    ) -> Option<String> {
        items.0.get(item).map(|def| self.item_name(locale, def))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table from `(key, text)` pairs.
    fn entries(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
            .collect()
    }

    /// Lookups try the language, then English, then report the gap.
    #[test]
    fn lookups_fall_back_to_english_then_the_key() {
        let mut lang = Translations::default();
        lang.merge(
            &"horizon:en_us".parse().unwrap(),
            entries(&[("language.name", "English"), ("a", "A"), ("b", "B")]),
        );
        lang.merge(
            &"horizon:zh_cn".parse().unwrap(),
            entries(&[("language.name", "简体中文"), ("a", "甲")]),
        );
        assert_eq!(lang.text("zh_cn", "a"), "甲");
        assert_eq!(lang.text("zh_cn", "b"), "B");
        assert_eq!(lang.text("fr_fr", "a"), "A");
        assert_eq!(lang.text("zh_cn", "c"), "c");
        assert!(lang.offers("zh_cn") && !lang.offers("fr_fr"));
        assert_eq!(
            lang.languages().collect::<Vec<_>>(),
            [("en_us", "English"), ("zh_cn", "简体中文")]
        );
    }

    /// A plugin's language is found by its code; other regions share a language, the rest
    /// read English.
    #[test]
    fn closest_prefers_the_same_language_then_english() {
        let mut lang = Translations::default();
        for (file, name) in [
            ("horizon:en_us", "English"),
            ("horizon:zh_cn", "简体中文"),
            ("plugin:ja_jp", "日本語"),
        ] {
            lang.merge(
                &file.parse().unwrap(),
                entries(&[(Translations::NAME_KEY, name)]),
            );
        }
        assert_eq!(lang.closest("ja_jp"), "ja_jp");
        assert_eq!(lang.closest("zh_tw"), "zh_cn");
        assert_eq!(lang.closest("fr_fr"), "en_us");
        assert_eq!(lang.closest("c"), "en_us");
    }

    /// Namespaces share one table per language, and a later file replaces a repeated key.
    #[test]
    fn later_namespaces_replace_repeated_keys() {
        let mut lang = Translations::default();
        lang.merge(
            &"horizon:en_us".parse().unwrap(),
            entries(&[("menu.inventory", "Inventory")]),
        );
        lang.merge(
            &"plugin:en_us".parse().unwrap(),
            entries(&[("menu.inventory", "Bag"), ("block.plugin.ore", "Ore")]),
        );
        assert_eq!(lang.text("en_us", "menu.inventory"), "Bag");
        assert_eq!(lang.text("en_us", "block.plugin.ore"), "Ore");
    }
}
