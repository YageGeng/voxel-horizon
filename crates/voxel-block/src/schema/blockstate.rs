//! `assets/<ns>/blockstates/*.json`: state-to-model variants.

use std::collections::BTreeMap;
use std::num::{NonZeroU8, NonZeroU32};

use serde::{Deserialize, Deserializer};
use typed_builder::TypedBuilder;

use crate::ResourceLocation;

/// A `blockstates/*.json` file.
#[derive(Clone, Debug, Deserialize, TypedBuilder)]
pub struct BlockStateFile {
    /// Variant key (`"axis=x,half=top"`) to model, in file order.
    #[serde(default, deserialize_with = "BlockStateFile::section")]
    #[builder(default)]
    pub variants: Option<serde_json::Map<String, serde_json::Value>>,
    /// Multipart rules, retained as JSON for diagnostics with the part index.
    #[serde(default, deserialize_with = "BlockStateFile::section")]
    #[builder(default)]
    pub multipart: Option<serde_json::Value>,
    /// Terrain volumes by sprite name, or the empty key on a standalone block.
    /// Inventory projections use the ordinary variants. Picking uses the shared shape catalog.
    #[serde(default)]
    #[builder(default)]
    pub plants: BTreeMap<String, PlantModel>,
    /// A plant on top of this surface uses its frost-covered model if available.
    #[serde(default)]
    #[builder(default)]
    pub snow_cover: bool,
}

/// A contiguous range of original volumetric models with one wind response.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PlantVariants {
    /// First row of the world plant atlas.
    pub first: u16,
    /// Model variations, not including their levels of detail.
    pub count: NonZeroU8,
    /// Relative bending strength in tenths, from zero through ten.
    pub wind: u8,
}

/// Seasonal variations never create additional items or serialized block states.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct PlantModel {
    /// Optional swatch for marked foliage. A standalone block can supply its own.
    #[builder(default)]
    pub tint: Option<crate::BiomeTint>,
    /// Ordinary foliage on unfrozen ground.
    pub normal: PlantVariants,
    /// Optional alternate silhouettes selected by the support block.
    #[builder(default)]
    pub snow: Option<PlantVariants>,
}

impl BlockStateFile {
    /// Records a present section even if its JSON value is null. Only a missing key uses None.
    fn section<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<T>, D::Error> {
        T::deserialize(deserializer).map(Some)
    }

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
                VariantValue::try_from(value)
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
    /// Weighted model choices in declaration order.
    Weighted(Vec<VariantModel>),
}

impl TryFrom<&serde_json::Value> for VariantValue {
    type Error = serde_json::Error;

    /// Parses by shape to preserve the specific serde error inside each candidate.
    fn try_from(value: &serde_json::Value) -> Result<Self, Self::Error> {
        if value.is_array() {
            Vec::<VariantModel>::deserialize(value).map(Self::Weighted)
        } else {
            VariantModel::deserialize(value).map(Self::One)
        }
    }
}

/// A model with the state rotation applied to it.
#[derive(Clone, Debug, Deserialize, TypedBuilder)]
pub struct VariantModel {
    /// Model id.
    pub model: ResourceLocation,
    /// Rotation about X in degrees, applied first.
    #[serde(default)]
    #[builder(default)]
    pub x: u16,
    /// Rotation about Y in degrees, applied second.
    #[serde(default)]
    #[builder(default)]
    pub y: u16,
    /// Compensates the model rotation in the face texture coordinates.
    #[serde(default)]
    #[builder(default)]
    pub uvlock: bool,
    /// Relative likelihood within a model list.
    #[serde(default = "VariantModel::default_weight")]
    #[builder(default = NonZeroU32::MIN)]
    pub weight: NonZeroU32,
}

impl VariantModel {
    /// An unspecified weight counts as one copy of the model.
    const fn default_weight() -> NonZeroU32 {
        NonZeroU32::MIN
    }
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
