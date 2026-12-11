//! A model's flat display strings, scoped to its own manifest and language directory.

use std::collections::HashMap;

use serde::Deserializer as _;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

use super::Manifest;

/// The translations supplied by one model, indexed by locale and then by YSM field path.
#[derive(Clone, Debug, Default)]
pub struct Languages {
    tables: HashMap<String, HashMap<String, String>>,
}

/// Display text for the selected locale, with English and then the manifest as fallbacks.
#[derive(Clone, Copy, Default)]
pub struct ModelText<'a> {
    selected: Option<&'a HashMap<String, String>>,
    english: Option<&'a HashMap<String, String>>,
}

impl Languages {
    /// Reads direct JSON children of the manifest's language directory from model-relative files.
    pub(super) fn from_files(
        manifest: &Manifest,
        files: &HashMap<String, Vec<u8>>,
    ) -> Self {
        let mut languages = Self::default();
        if let Some(dir) = manifest.language_dir() {
            for (path, bytes) in files {
                if let Some(code) = path
                    .strip_prefix(dir)
                    .and_then(|path| path.strip_prefix('/'))
                    .and_then(|name| name.strip_suffix(".json"))
                    .filter(|code| !code.is_empty() && !code.contains('/'))
                {
                    languages.insert(code, path, bytes, DisplayFields::All);
                }
            }
        }
        languages
    }

    /// Adds one optional translation file; malformed entries cannot hide the model.
    pub(crate) fn insert(
        &mut self,
        locale: &str,
        path: &str,
        bytes: &[u8],
        fields: DisplayFields,
    ) {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let mut json = serde_json::Deserializer::from_slice(bytes);
        match json.deserialize_map(fields).and_then(|table| {
            json.end()?;
            Ok(table)
        }) {
            Ok((table, ignored)) => {
                if ignored != 0 {
                    tracing::warn!(
                        "ignored {ignored} non-text entries in model language file {path}"
                    );
                }
                if !table.is_empty() {
                    self.tables.insert(locale.to_owned(), table);
                }
            },
            Err(error) => {
                tracing::warn!("skipping model language file {path}: {error}")
            },
        }
    }

    /// Whether any dictionary supplied usable text.
    pub(crate) fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// Selects the language used to draw this model's text without reloading it.
    #[must_use]
    pub fn select(&self, locale: &str) -> ModelText<'_> {
        ModelText {
            selected: self.tables.get(locale),
            english: self.tables.get("en_us"),
        }
    }
}

impl<'a> ModelText<'a> {
    /// Looks up a field, falling back per key to English and then to its authored text.
    #[must_use]
    pub fn text<'b>(&self, key: &str, original: &'b str) -> &'b str
    where
        'a: 'b,
    {
        self.first(&[key]).unwrap_or(original)
    }

    /// Tries a wheel's scoped key before its shared key within each fallback language.
    pub(crate) fn slot<'b>(
        &self,
        wheel: Option<&str>,
        key: &str,
        original: &'b str,
    ) -> &'b str
    where
        'a: 'b,
    {
        if self.selected.is_none() && self.english.is_none() {
            return original;
        }
        let shared = format!("properties.extra_animation.{key}");
        match wheel {
            Some(id) => {
                let scoped = format!(
                    "properties.extra_animation_classify.{id}.extra_animation.{key}"
                );
                self.first(&[&scoped, &shared]).unwrap_or(original)
            },
            None => self.text(&shared, original),
        }
    }

    /// Tries more specific keys before shared keys within each language.
    pub(crate) fn first(&self, keys: &[&str]) -> Option<&'a str> {
        [self.selected, self.english]
            .into_iter()
            .flatten()
            .find_map(|table| {
                keys.iter()
                    .find_map(|key| table.get(*key).map(String::as_str))
            })
    }
}

/// The selector needs credits only; skip unrelated JSON values while scanning a catalog.
pub(crate) enum DisplayFields {
    All,
    Credits,
}

impl<'de> Visitor<'de> for DisplayFields {
    type Value = (HashMap<String, String>, usize);

    /// Describes the expected flat YSM language dictionary.
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a map of model display strings")
    }

    /// Retains the requested strings and counts malformed values for a single diagnostic.
    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> Result<Self::Value, A::Error> {
        let mut table = HashMap::new();
        let mut ignored = 0;
        while let Some(key) = map.next_key::<String>()? {
            if matches!(self, Self::Credits)
                && !matches!(key.as_str(), "metadata.name" | "metadata.tips")
                && !key
                    .strip_prefix("metadata.authors.")
                    .and_then(|rest| rest.strip_suffix(".name"))
                    .is_some_and(|index| index.parse::<usize>().is_ok())
            {
                map.next_value::<IgnoredAny>()?;
            } else if let Value::String(text) = map.next_value()? {
                table.insert(key, text);
            } else {
                ignored += 1;
                table.remove(&key);
            }
        }
        Ok((table, ignored))
    }
}
