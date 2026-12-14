//! State-property ownership checks through the public registry builder.

use std::collections::BTreeMap;

use serde_json::json;
use voxel_block::{
    BlockDataFile, BlockId, BlockRegistry, BlockStateFile, Face, FromJson,
    RegistryBuilder, RegistryError, ResourceLocation, TagFile,
};

/// Registers a panel with five booleans and an optional connection behavior.
fn register_panel(
    toggle: &str,
    connects: bool,
) -> Result<BlockRegistry, RegistryError> {
    let panel: ResourceLocation = "panel".parse().expect("valid panel id");
    let data: BlockDataFile = serde_json::from_value(json!({
        "solid": true,
        "render_layer": "opaque",
        "properties": {
            "north": ["false", "true"], "south": ["false", "true"],
            "east": ["false", "true"], "west": ["false", "true"],
            "open": ["false", "true"]
        },
        "behaviors": {"toggle": toggle, "connects_to": connects.then_some("neighbors")}
    }))
    .expect("valid block data");
    let state = BlockStateFile::from_json(r#"{"multipart":[]}"#)
        .expect("valid blockstate");
    let tag = TagFile::from_json(r#"{"values":["panel"]}"#).expect("valid tag");
    RegistryBuilder::builder()
        .data(&BTreeMap::from([(panel.clone(), data)]))
        .states(&BTreeMap::from([(panel, state)]))
        .tags(&BTreeMap::from([(
            "neighbors".parse().expect("valid tag id"),
            tag,
        )]))
        .models(&Default::default())
        .textures(&Default::default())
        .build()
        .build()
}

/// Each connection property has one writer even when it has a valid toggle domain.
#[test]
fn toggle_cannot_write_a_property_managed_by_connections() {
    for side in ["north", "south", "east", "west"] {
        let error = register_panel(side, true)
            .err()
            .unwrap_or_else(|| panic!("registry accepted toggle on `{side}`"));
        assert!(
            matches!(&error, RegistryError::BadBehavior { block, reason }
                if block == "horizon:panel" && reason.contains(side)
                    && reason.contains("toggle") && reason.contains("connects_to")),
            "{error}"
        );
    }
}

/// An independent toggle survives connection updates, and an unconnected panel may toggle a side.
#[test]
fn independent_toggle_properties_remain_usable() {
    let registry = register_panel("open", true).expect("independent toggle");
    let panel = registry.default_state(
        registry.block_by_name("panel").expect("registered panel"),
    );
    let open = registry.toggled(panel).expect("declared toggle");
    let connected = registry.connected_state(open, |side| {
        Some(if side == Face::North {
            panel
        } else {
            BlockId::AIR
        })
    });
    assert_eq!(registry.property(connected, "open"), Some("true"));
    assert_eq!(registry.property(connected, "north"), Some("true"));

    let registry = register_panel("north", false).expect("standalone toggle");
    let panel = registry.default_state(
        registry.block_by_name("panel").expect("registered panel"),
    );
    let toggled = registry.toggled(panel).expect("declared toggle");
    assert_eq!(registry.property(toggled, "north"), Some("true"));
}

/// Every canonical state round-trips. Invalid assignments must not select another state.
#[test]
fn state_names_round_trip() {
    let registry = register_panel("open", false).expect("panel registry");
    for index in 0..registry.state_count() {
        let id = BlockId(u16::try_from(index).expect("few states"));
        let name = registry.state_name(id);
        assert_eq!(registry.state_by_name(&name), Some(id), "{name}");
    }
    let panel = registry.default_state(
        registry.block_by_name("panel").expect("registered panel"),
    );
    assert_eq!(
        registry.state_name(panel),
        "horizon:panel[east=false,north=false,open=false,south=false,west=false]"
    );
    let open = registry.state_by_name("horizon:panel[open=true]").unwrap();
    assert_eq!(registry.property(open, "open"), Some("true"));
    for name in [
        "horizon:panel[color=red]",
        "horizon:panel[north=maybe]",
        "horizon:panel[open]",
        "horizon:panel[]",
    ] {
        assert_eq!(registry.state_by_name(name), None, "{name}");
    }
    assert_eq!(registry.state_by_name("horizon:missing"), None);
    assert_eq!(registry.state_by_name("horizon:panel[open=true"), None);
}
