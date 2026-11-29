//! `assets/<ns>/blockstates/*.json`: state-to-model variants.

use serde::Deserialize;

use crate::ResourceLocation;

/// A `blockstates/*.json` file.
#[derive(Clone, Debug, Deserialize)]
pub struct BlockStateFile {
    /// Variant key (`"axis=x,half=top"`) to model, in file order.
    pub variants: Option<serde_json::Map<String, serde_json::Value>>,
    /// Multipart definition; not supported yet, kept to report it.
    pub multipart: Option<serde_json::Value>,
}

impl BlockStateFile {
    /// Variants in file order, each value parsed.
    ///
    /// # Errors
    /// [`BadVariant`] naming the first variant whose value is neither a
    /// model nor a list of models.
    pub fn variant_list(
        &self,
    ) -> Result<Vec<(String, VariantValue)>, BadVariant> {
        self.variants
            .iter()
            .flatten()
            .map(|(key, value)| {
                // Parsed by shape rather than as an untagged enum, so the
                // error keeps serde's real message.
                let parsed = if value.is_array() {
                    Vec::<VariantModel>::deserialize(value)
                        .map(VariantValue::Weighted)
                } else {
                    VariantModel::deserialize(value).map(VariantValue::One)
                };
                parsed
                    .map(|v| (key.clone(), v))
                    .map_err(|error| BadVariant {
                        key: key.clone(),
                        error,
                    })
            })
            .collect()
    }
}

/// A variant whose value does not parse.
#[derive(Debug, thiserror::Error)]
#[error("variant `{key}`: {error}")]
pub struct BadVariant {
    /// The variant key as written.
    pub key: String,
    /// Why the value does not parse.
    pub error: serde_json::Error,
}

/// The value of one variant.
#[derive(Clone, Debug)]
pub enum VariantValue {
    /// A single model.
    One(VariantModel),
    /// Weighted random models; not supported yet, kept to report it.
    Weighted(Vec<VariantModel>),
}

/// A model with the state rotation applied to it.
#[derive(Clone, Debug, Deserialize)]
pub struct VariantModel {
    /// Model id.
    pub model: ResourceLocation,
    /// Rotation about X in degrees, applied first.
    #[serde(default)]
    pub x: u16,
    /// Rotation about Y in degrees, applied second.
    #[serde(default)]
    pub y: u16,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FromJson;

    /// Variant arrays and multipart parse, so baking can name them.
    #[test]
    fn weighted_variants_and_multipart_parse() {
        let s = BlockStateFile::from_json(
            r#"{"variants":{"b=1":{"model":"x","y":90},
                "":[{"model":"a"},{"model":"b"}]}}"#,
        )
        .unwrap();
        let list = s.variant_list().unwrap();
        // File order is kept.
        assert_eq!(list[0].0, "b=1");
        assert!(matches!(&list[0].1, VariantValue::One(v) if v.y == 90));
        assert!(matches!(list[1].1, VariantValue::Weighted(_)));
        let multipart =
            BlockStateFile::from_json(r#"{"multipart":[]}"#).unwrap();
        assert!(multipart.multipart.is_some());
    }
}
