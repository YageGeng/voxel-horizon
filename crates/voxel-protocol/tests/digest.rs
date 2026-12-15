//! Handshake compatibility across independently assembled block and item registries.

use std::collections::BTreeMap;
use voxel_block::{
    BlockDataFile, BlockRegistry, BlockStateFile, FromJson, RegistryBuilder,
    ResourceLocation,
};
use voxel_protocol::ContentDigest;

/// Builds a block whose two numeric state IDs follow the supplied property values.
fn registry(values: [&str; 2]) -> BlockRegistry {
    let name: ResourceLocation = "panel".parse().expect("panel identifier");
    let data = BlockDataFile::builder()
        .solid(true)
        .render_layer(voxel_block::Layer::Opaque)
        .properties(BTreeMap::from([(
            "side".into(),
            values.map(str::to_owned).to_vec(),
        )]))
        .build();
    RegistryBuilder::builder()
        .data(&BTreeMap::from([(name.clone(), data)]))
        .states(&BTreeMap::from([(
            name,
            BlockStateFile::from_json(r#"{"multipart":[]}"#)
                .expect("empty multipart model"),
        )]))
        .tags(&Default::default())
        .models(&Default::default())
        .textures(&Default::default())
        .build()
        .build()
        .expect("valid panel registry")
}

/// Reordered numeric IDs in either namespace must prevent an ambiguous handshake.
#[test]
fn digest_tracks_content() {
    let a = registry(["left", "right"]);
    let same = registry(["left", "right"]);
    let reordered = registry(["right", "left"]);
    let digest = ContentDigest::from_registry(&a, ["ab", "c"]);
    assert_eq!(digest, ContentDigest::from_registry(&same, ["ab", "c"]));
    assert_ne!(digest, ContentDigest::from_registry(&same, ["c", "ab"]));
    assert_ne!(
        digest,
        ContentDigest::from_registry(&reordered, ["ab", "c"])
    );
    assert_ne!(digest, ContentDigest::from_registry(&a, ["a", "bc"]));
}
