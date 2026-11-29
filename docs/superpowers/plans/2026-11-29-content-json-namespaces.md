# Content JSON + Namespaces + Tags Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the RON content formats with MC-style JSON (blockstates, models with `parent`/`elements`, `.png.mcmeta`), give every content id a `namespace:path`, add block tags, with rendering and terrain unchanged.

**Architecture:** `voxel-block` gains `ResourceLocation`, JSON file types, a `ModelResolver` that flattens `parent` chains and texture variables, an element baker (auto-UV, element rotation, state rotation) and a tag table. `voxel-assets` loads one `content/` folder (raw JSON text + mcmeta + PNG), classifies files by path into ids, parses them with `serde_json` (line/column errors kept), and assembles the registry as before. A temporary parity harness proves the mesh output is unchanged.

**Tech Stack:** Rust 2024, Bevy 0.20.1 asset system, serde + serde_json, glam.

**Spec:** `docs/superpowers/specs/2026-11-29-content-json-namespaces-design.md`

## Global Constraints

- Built-in pack at `assets/content/`; namespace `horizon`; an id without namespace means `horizon` (deliberately not `minecraft`). Shaders stay in `assets/shaders/`.
- MC formats (blockstates, models, mcmeta, tags) ignore unknown fields; own formats (block data, worldgen, hotbar) use `deny_unknown_fields`.
- Not supported this round → startup error, naming the block and "sub-project 3": blockstate `multipart`, variant arrays (weighted). Tag entries `{"id":…,"required":false}` → error.
- Element rotation angles only {-45, -22.5, 0, 22.5, 45}; `rescale` scales the two non-axis directions by `1/cos(angle)`.
- mcmeta `frametime` in ticks (1 tick = 50 ms, default 1); other animation fields → one `tracing::warn!` with texture id and field, then ignored.
- Texture array stays (no atlas); layer count checked against `RenderDevice` `max_texture_array_layers` when the resource exists.
- Old RON content, folders and loaders are deleted; no dual format.
- `serde_json` declared in root `[workspace.dependencies]`; crates use `{ workspace = true }` (AGENTS.md rules 8–9). Remove `ron` from crates that no longer use it.
- AGENTS.md: English doc comment on every new function (tests included), typed-builder for structs with > 3 fields, rule 13 (types + `impl`, extension traits for foreign types), fully qualified `tracing::` macros, tests only in `#[cfg(test)] mod tests` or `tests/`.
- No `git commit` without the user's explicit permission (AGENTS.md rule 2).

## Review Focus

1. Variant keys listing properties in another order than the block data (`"half=top,axis=x"`) → must still match (Task 5 `variant_key_order_does_not_matter`).
2. A parent's element uses `#side`, only a grandchild defines `side` → resolves through the whole chain (Task 4 `grandchild_binds_parent_variable`).
3. A model whose `parent` does not exist → error names both the child and the missing parent (Task 4 `missing_parent_names_child`).
4. `"stone"` and `"horizon:stone"` written in different files → the same block; `"Horizon:Stone"` → error with the original text (Task 2 tests).
5. A block with a blockstate file but no data file, or the reverse → error naming the block (Task 5 `block_needs_state_and_data_files`).

---

### Task 1: Mesh parity harness and reference dump (before any change)

**Files:**
- Create: `crates/voxel-world/tests/mesh_parity.rs` (temporary; deleted in Task 10). It lives in `voxel-world` because that crate already depends on `voxel-assets`, `voxel-worldgen`, `voxel-mesh` and `voxel-chunk`; `voxel-game` does not.

**Interfaces:**
- Produces: a test `mesh_parity` that, with `PARITY_WRITE=<file>`, writes the reference, and with `PARITY_CHECK=<file>`, compares against it; without either env var it returns early (so the normal suite is unaffected).

- [ ] **Step 1: Write the harness**

Load the real content headlessly (copy the `app_for` / `run_until_settled` pattern from `crates/voxel-assets/tests/load_content.rs`, `file_path` = `../../assets`). Take `Blocks` and `WorldgenSettings`, build a `voxel_worldgen::Generator`, generate chunk columns x, z ∈ -2..=2 for every y in `ChunkPos::MIN_Y..ChunkPos::MAX_Y`, and mesh the inner columns x, z ∈ -1..=1 with `ChunkMesher` (neighbourhoods from the generated ring; below `MIN_Y` insert `Chunk::Uniform(stone)` exactly as `voxel-world` builds `WorldFloor` in `crates/voxel-world/src/lib.rs`; register `ImageLoader` and `ShaderBuffer` like `load_content.rs` does). For each chunk and layer (solid, translucent), turn every quad into one text line: the four positions, normal, uv0 and uv1 (each rounded to 1e-4), skipping quads whose normal is not axis-aligned (cross plants change on purpose). Sort the lines per chunk. Write `chunk x y z layer` headers plus lines.

- [ ] **Step 2: Write the reference**

Run: `PARITY_WRITE=.superpowers/sdd/2026-11-29-content-json-namespaces/parity-ref.txt cargo test -p voxel-world --test mesh_parity -- --nocapture`
Expected: PASS; the file exists and is non-empty.

- [ ] **Step 3: Self-check**

Run: `PARITY_CHECK=.superpowers/sdd/2026-11-29-content-json-namespaces/parity-ref.txt cargo test -p voxel-world --test mesh_parity`
Expected: PASS (identical against itself).

---

### Task 2: `ResourceLocation`

**Files:**
- Create: `crates/voxel-block/src/location.rs`
- Modify: `crates/voxel-block/src/lib.rs` (export), root `Cargo.toml` (`serde_json = { version = "1", features = ["preserve_order"] }` in `[workspace.dependencies]`; `preserve_order` keeps variant order for first-match-wins), `crates/voxel-block/Cargo.toml` (`serde_json = { workspace = true }`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize)]
  #[serde(try_from = "String")]
  pub struct ResourceLocation { namespace: String, path: String }
  impl ResourceLocation {
      pub const DEFAULT_NAMESPACE: &str = "horizon";
      pub fn new(namespace: &str, path: &str) -> Result<Self, LocationError>;
      pub fn namespace(&self) -> &str;
      pub fn path(&self) -> &str;
  }
  impl FromStr for ResourceLocation { type Err = LocationError; }   // "a:b" or "b" → horizon:b
  impl TryFrom<String> for ResourceLocation { type Error = LocationError; }
  impl Display for ResourceLocation                                  // always "ns:path"
  #[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
  #[error("invalid id `{text}`: {reason}")]
  pub struct LocationError { pub text: String, pub reason: &'static str }
  ```
- Namespace chars `[a-z0-9_.-]`, path chars `[a-z0-9_.-/]`, both non-empty, at most one `:`.

- [ ] **Step 1: Write failing tests** (in `location.rs`)

```rust
/// An unqualified id gets the default namespace.
#[test] fn bare_path_defaults_to_horizon() {
    assert_eq!("stone".parse::<ResourceLocation>().unwrap(), "horizon:stone".parse().unwrap());
}
/// Display always writes the namespace and round-trips.
#[test] fn display_round_trips() {
    let id: ResourceLocation = "block/cube_all".parse().unwrap();
    assert_eq!(id.to_string(), "horizon:block/cube_all");
    assert_eq!(id.to_string().parse::<ResourceLocation>().unwrap(), id);
}
/// Upper case, empty parts and extra colons are rejected with the text.
#[test] fn invalid_ids_name_the_text() {
    for bad in ["Horizon:Stone", ":stone", "horizon:", "a:b:c", "horizon:st one"] {
        let err = bad.parse::<ResourceLocation>().unwrap_err();
        assert_eq!(err.text, bad);
    }
}
/// Ids deserialize from JSON strings.
#[test] fn deserializes_from_json_string() {
    let id: ResourceLocation = serde_json::from_str("\"horizon:log\"").unwrap();
    assert_eq!(id.path(), "log");
}
```

- [ ] **Step 2: Run** `cargo test -p voxel-block location` — Expected: compile error (type missing).
- [ ] **Step 3: Implement** in `location.rs`.
- [ ] **Step 4: Run** `cargo test -p voxel-block location && cargo clippy -p voxel-block --tests -- -D warnings` — Expected: PASS, clean.

---

### Task 3: JSON file types

**Files:**
- Create: `crates/voxel-block/src/json.rs` (new types; the old RON types in `def.rs` stay until Task 5)
- Modify: `crates/voxel-block/src/lib.rs`

**Interfaces:**
- Produces (all `Deserialize`, `Clone`, `Debug`; MC types without `deny_unknown_fields`, own types with it):
  ```rust
  pub trait FromJson: DeserializeOwned { fn from_json(src: &str) -> Result<Self, serde_json::Error>; } // blanket impl
  pub struct BlockStateFile { pub variants: Option<serde_json::Map<String, serde_json::Value>>, pub multipart: Option<serde_json::Value> }
  impl BlockStateFile {
      /// Variants in file order, each value parsed.
      pub fn variant_list(&self) -> Result<Vec<(String, VariantValue)>, serde_json::Error>;
  }
  #[serde(untagged)] pub enum VariantValue { One(VariantModel), Weighted(Vec<VariantModel>) }
  pub struct VariantModel { pub model: ResourceLocation, #[serde(default)] pub x: u16, #[serde(default)] pub y: u16 }
  pub struct ModelFile { pub parent: Option<ResourceLocation>, #[serde(default)] pub textures: BTreeMap<String, String>, pub elements: Option<Vec<ElementFile>> }
  pub struct ElementFile { pub from: [f32; 3], pub to: [f32; 3], pub rotation: Option<RotationFile>, pub faces: BTreeMap<Face, FaceFile> }
  pub struct RotationFile { pub origin: [f32; 3], pub axis: Axis, pub angle: f32, #[serde(default)] pub rescale: bool }
  pub struct FaceFile { pub texture: String, pub cullface: Option<Face>, pub uv: Option<[f32; 4]> }
  #[serde(deny_unknown_fields)] pub struct BlockDataFile { #[serde(default)] pub properties: BTreeMap<String, Vec<String>>, pub solid: bool, #[serde(default = "…true")] pub selectable: bool, pub render_layer: Layer, #[serde(default)] pub cull_same: bool }
  pub struct TagFile { #[serde(default)] pub replace: bool, pub values: Vec<TagEntry> }
  #[serde(untagged)] pub enum TagEntry { Id(String), Object(serde_json::Value) }
  pub struct McMeta { pub animation: Option<AnimationMeta> }
  pub struct AnimationMeta { #[serde(default = "…1")] pub frametime: u32, #[serde(flatten)] pub other: BTreeMap<String, serde_json::Value> }
  impl AnimationMeta { /// Frame length: `frametime` ticks of 50 ms. pub fn frame_ms(&self) -> u32; }
  ```
- Existing `Face`, `Axis` (`face.rs`) and `Layer` deserialize with `#[serde(rename_all = "lowercase")]` (MC names `down/up/north/south/west/east`, `x/y/z`; layers `opaque/cutout/translucent`). The old capitalized RON names go away with the RON formats; no mirror enums.
- Serde file types are exempt from the typed-builder rule (they are built by serde, as `BlockFile` was); every other new struct with more than 3 fields uses `TypedBuilder` (`ResolvedElement`, `ResolvedFace`, `RegistryBuilder`).

- [ ] **Step 1: Write failing tests** (in `json.rs`)

```rust
/// MC models ignore fields this engine does not use.
#[test] fn model_ignores_unknown_mc_fields() {
    let m = ModelFile::from_json(r#"{"parent":"block/cube","display":{},"gui_light":"side","textures":{"all":"block/stone"}}"#).unwrap();
    assert_eq!(m.parent.unwrap().to_string(), "horizon:block/cube");
}
/// Block data rejects typos.
#[test] fn block_data_rejects_unknown_fields() {
    let e = BlockDataFile::from_json(r#"{"solid":true,"render_layer":"opaque","colour":1}"#).unwrap_err();
    assert!(e.to_string().contains("colour"));
}
/// Variant arrays and multipart parse, so baking can name them.
#[test] fn weighted_variants_and_multipart_parse() {
    let s = BlockStateFile::from_json(r#"{"variants":{"b=1":{"model":"x"},"":[{"model":"a"},{"model":"b"}]}}"#).unwrap();
    let list = s.variant_list().unwrap();
    assert_eq!(list[0].0, "b=1");   // file order kept
    assert!(matches!(list[1].1, VariantValue::Weighted(_)));
    assert!(BlockStateFile::from_json(r#"{"multipart":[]}"#).unwrap().multipart.is_some());
}
/// Elements, faces, uv and rotation read with MC names.
#[test] fn element_with_rotation_parses() {
    let m = ModelFile::from_json(r#"{"elements":[{"from":[0.8,0,8],"to":[15.2,16,8],
      "rotation":{"origin":[8,8,8],"axis":"y","angle":45,"rescale":true},
      "faces":{"north":{"texture":"#cross","uv":[0,0,16,16]}}}]}"#).unwrap();
    let e = &m.elements.unwrap()[0];
    assert!(e.rotation.as_ref().unwrap().rescale);
    assert_eq!(e.faces[&Face::North].uv, Some([0., 0., 16., 16.]));
}
/// mcmeta keeps unsupported animation fields for the warning.
#[test] fn mcmeta_collects_unsupported_fields() {
    let m = McMeta::from_json(r#"{"animation":{"frametime":2,"interpolate":true}}"#).unwrap();
    let a = m.animation.unwrap();
    assert_eq!(a.frametime, 2);
    assert!(a.other.contains_key("interpolate"));
}
/// frametime is in ticks of 50 ms and defaults to one tick.
#[test] fn frametime_ticks_become_milliseconds() {
    assert_eq!(McMeta::from_json(r#"{"animation":{"frametime":3}}"#).unwrap().animation.unwrap().frame_ms(), 150);
    assert_eq!(McMeta::from_json(r#"{"animation":{}}"#).unwrap().animation.unwrap().frame_ms(), 50);
}
```

- [ ] **Step 2: Run** `cargo test -p voxel-block json` — Expected: compile error.
- [ ] **Step 3: Implement** `json.rs`.
- [ ] **Step 4: Run** `cargo test -p voxel-block json && cargo clippy -p voxel-block --tests -- -D warnings` — Expected: PASS (dead-code warnings on not-yet-used items are acceptable only if `pub`; all items above are `pub`).

---

### Task 4: `ModelResolver` (parent chains, texture variables, auto-UV)

**Files:**
- Create: `crates/voxel-block/src/resolve.rs`
- Modify: `crates/voxel-block/src/error.rs` (new `RegistryError` variants), `lib.rs`

**Interfaces:**
- Consumes: `ModelFile`, `ElementFile`, `FaceFile`, `ResourceLocation` (Tasks 2–3).
- Produces:
  ```rust
  pub struct ModelResolver<'a> { pub models: &'a HashMap<ResourceLocation, ModelFile> }
  impl ModelResolver<'_> {
      /// Flattens `id`'s parent chain into elements with concrete textures and UVs.
      pub fn resolve(&self, id: &ResourceLocation) -> Result<ResolvedModel, RegistryError>;
  }
  pub struct ResolvedModel { pub elements: Vec<ResolvedElement> }
  pub struct ResolvedElement { pub from: Vec3, pub to: Vec3, pub rotation: Option<RotationFile>, pub faces: Vec<ResolvedFace> }  // from/to in 0..16
  pub struct ResolvedFace { pub side: Face, pub texture: ResourceLocation, pub cullface: Option<Face>, pub uv: [f32; 4] }        // uv in 0..16
  ```
- New `RegistryError` variants (messages name every id involved):
  `MissingModel { model, referrer }` (replaces the old one), `ModelCycle { chain: String }` (`"a -> b -> a"`), `ModelTooDeep { model }` (depth > 32), `UnresolvedTexture { model, variable }`, `TextureVariableCycle { model, variable }`.
- Auto-UV table exactly as spec §3.1; `elements` of the nearest model in the chain that has them; `textures` merged child-over-parent; texture values starting with `#` resolve recursively, others parse as `ResourceLocation`.

- [ ] **Step 1: Write failing tests** (in `resolve.rs`; build the `HashMap` from JSON strings via `FromJson`)

```rust
/// Child textures override the parent's; elements come from the parent.
#[test] fn child_overrides_parent_textures() { /* cube(elements #all) <- cube_all(all=#side?) <- stone(all=block/stone): every face texture == horizon:block/stone */ }
/// A variable used by a parent's element is bound by a grandchild.
#[test] fn grandchild_binds_parent_variable() { /* base elements use #side; mid has no textures; leaf sets side → resolved */ }
/// Child elements replace the parent's elements entirely.
#[test] fn child_elements_replace_parent_elements() { /* parent 1 element, child 2 → 2 */ }
/// Cycles name the whole chain; depth over 32 is an error.
#[test] fn parent_cycle_and_depth_are_errors() {
    // a -> b -> a  => ModelCycle { chain: "horizon:a -> horizon:b -> horizon:a" }
    // 33-model chain => ModelTooDeep
}
/// A missing parent names the child that referenced it.
#[test] fn missing_parent_names_child() { /* MissingModel { model: "horizon:gone", referrer: "horizon:child" } */ }
/// Unbound and cyclic texture variables are errors.
#[test] fn texture_variable_errors() { /* #a -> #b -> #a => TextureVariableCycle; #missing => UnresolvedTexture */ }
/// Auto-UV follows MC for every side of a slab-shaped element.
#[test] fn auto_uv_matches_mc_table() {
    // element from [0,0,0] to [16,8,16], all six faces without uv:
    // down [0,0,16,16], up [0,0,16,16], north [0,8,16,16],
    // south [0,8,16,16], west [0,8,16,16], east [0,8,16,16]
}
```

- [ ] **Step 2: Run** `cargo test -p voxel-block resolve` — Expected: compile error.
- [ ] **Step 3: Implement** `ModelResolver` (iterative parent walk with a visited list for the cycle chain).
- [ ] **Step 4: Run** `cargo test -p voxel-block resolve && cargo clippy -p voxel-block --tests -- -D warnings` — Expected: PASS.

---

### Task 5: Bake from JSON; new `RegistryBuilder`; migrate every fixture

**Files:**
- Modify: `crates/voxel-block/src/bake.rs` (bake `ResolvedModel`, element rotation, uv mapping, variant keys), `registry.rs` (`BlockDef.name: ResourceLocation`, `block_by_id`), `texture.rs` (`TextureTable(HashMap<ResourceLocation, TextureRef>)`), `error.rs`, `lib.rs`
- Delete: old RON types in `def.rs` (`BlockFile`, `VariantFile`, old `ModelFile`, `Shape`, old `FaceFile`, `AnimFile`, `FromRon`); keep `Layer` (move to `json.rs` or `state.rs`)
- Modify (fixtures → JSON): `voxel-block` bake tests, `voxel-mesh/src/mesher.rs` tests, `voxel-mesh/benches/mesh.rs`, `voxel-worldgen/src/generator.rs` tests, `voxel-worldgen/benches/worldgen.rs`, `voxel-world/tests/common/mod.rs`, `voxel-player/tests/common/mod.rs`, `voxel-assets/src/content.rs` tests
- Modify: `voxel-assets` minimally so the workspace compiles: delete `BlockAsset`/`ModelAsset`/`AnimAsset` and their loaders; `ContentAssets::assemble` returns `ContentError::Load { path: "content", reason: "content format migration in progress" }` before touching blocks; `TextureArrayBuilder::push` takes `&ResourceLocation` and `Option<u32>` frame milliseconds. Worldgen/hotbar RON loading stays until Task 7. The full loader switch is Task 7.

**Interfaces:**
- Consumes: Tasks 2–4.
- Produces:
  ```rust
  #[derive(TypedBuilder)]   // 5 fields (AGENTS.md rule 4); callers use RegistryBuilder::builder()
  pub struct RegistryBuilder<'a> {
      pub states: &'a BTreeMap<ResourceLocation, BlockStateFile>,
      pub data: &'a BTreeMap<ResourceLocation, BlockDataFile>,
      pub models: &'a HashMap<ResourceLocation, ModelFile>,
      pub textures: &'a TextureTable,
      pub tags: &'a BTreeMap<ResourceLocation, TagFile>,   // expanded in Task 8; ignored here
  }
  impl BlockRegistry {
      pub fn block_by_id(&self, id: &ResourceLocation) -> Option<u16>;
      pub fn block_by_name(&self, name: &str) -> Option<u16>;   // parses (default namespace), then block_by_id
  }
  ```
- New errors: `MissingBlockState { block }`, `MissingBlockData { block }`, `UnsupportedFeature { block, feature: &'static str }` (`"multipart (sub-project 3)"`, `"weighted variants (sub-project 3)"`), `BadElementRotation { model, angle: String }`, `BadVariantKey { block, key }`.
- Block set = keys of `data`; each must have a `states` entry and vice versa. State numbering unchanged (blocks by id order, properties by name order, values in listed order).
- Variant matching: parse `"k=v,k2=v2"` (empty string = no constraints) into a map; a state matches when every pair equals its value; first match in `variant_list()` order (file order) wins.
- Baking per element face: corners from the element box via the existing `FaceQuad` corner logic (cell units = `/16`), UVs from `uv` mapped bl→(u1,v2), br→(u2,v2), tr→(u2,v1), tl→(u1,v1) divided by 16; element rotation about `origin/16` with optional rescale; then state pose (x then y, existing `Pose`). Rotated elements: `ao_face`/`tile` = `None`, normal from corners. `cull` = `cullface` turned by the pose. `occludes`/`tile` rules unchanged (opaque, on boundary, full).
- Boxes: each element contributes the AABB of its rotated, posed corners; `collision` = those boxes when `solid`, `selection` = those boxes when `selectable` (cross selection becomes ~0.05..0.95, an expected change).
- Expected temporary state (record in the ledger): from this task until Task 7 the game cannot load content (old files, new types); tests use fixtures only. The workspace must compile and `cargo test --workspace` pass except `voxel-assets/tests/load_content.rs` and `voxel-world/tests/mesh_parity.rs`, which are expected to fail until Task 7.

- [ ] **Step 1: Write failing tests** (bake tests rewritten on JSON fixtures; keep every existing test's assertion, plus:)

```rust
/// Property order in a variant key does not matter.
#[test] fn variant_key_order_does_not_matter() { /* "half=top,axis=x" matches state axis=x,half=top */ }
/// Blocks need both a blockstate and a data file.
#[test] fn block_needs_state_and_data_files() { /* data only → MissingBlockState{block:"horizon:a"}; state only → MissingBlockData */ }
/// Multipart and weighted variants are reported, not ignored.
#[test] fn unsupported_blockstate_features_are_errors() { /* UnsupportedFeature with "sub-project 3" in the message */ }
/// The MC cross model bakes four non-culled, AO-free quads through the cell centre.
#[test] fn cross_model_bakes_rotated_planes() { /* MC cross JSON: 4 faces, ao_face None, tile None, every corner y in {0,1}, every corner x and z equal to 0.05 or 0.95 within 1e-5 */ }
/// An element rotation outside ±22.5/±45 is an error.
#[test] fn bad_element_rotation_is_error() { /* angle 30 → BadElementRotation */ }
/// Explicit uv maps to the corners bottom-left .. top-left.
#[test] fn explicit_uv_maps_to_corners() { /* up face uv [0,0,8,8] → uvs (0,.5),(.5,.5),(.5,0),(0,0) */ }
```
Existing assertions that must survive unchanged: state numbering, occlusion of cube vs slab, column rotation (end texture east for axis=x), orientable facing, CCW winding, slab collision half height, tile keys (Task 1 of greedy plan), placement tests.

- [ ] **Step 2: Run** `cargo test -p voxel-block` — Expected: compile errors / failures on the new API.
- [ ] **Step 3: Implement** bake + registry + texture table changes; delete old RON types; migrate all listed fixtures to JSON strings.
- [ ] **Step 4: Run** `cargo test --workspace 2>&1 | tail` and `cargo clippy --workspace --tests --examples --benches -- -D warnings` — Expected: all pass except the two content-loading tests named above; clippy clean.

---

### Task 6: Worldgen and hotbar types use ids

**Files:**
- Modify: `crates/voxel-worldgen/src/config.rs` (`OreConfig.block`, every `WorldgenBlocks` field → `ResourceLocation`), `ids.rs` (lookup via `block_by_id`, error carries the id), tests/benches touched by the type change; `crates/voxel-assets/src/content.rs` (`Hotbar::resolve(names: Vec<ResourceLocation>, …)`)

**Interfaces:**
- Consumes: `ResourceLocation`, `BlockRegistry::block_by_id`.
- Produces: `WorldgenError::UnknownBlock { field: String, name: ResourceLocation }`; `ContentError::UnknownHotbarBlock { name: ResourceLocation }`.

- [ ] **Step 1: Write failing test** — in `ids.rs` tests: `unknown_block_reports_full_id` asserting the message contains `horizon:granite`.
- [ ] **Step 2: Run** `cargo test -p voxel-worldgen` — Expected: FAIL / compile error.
- [ ] **Step 3: Implement** the type change.
- [ ] **Step 4: Run** `cargo test -p voxel-worldgen -p voxel-assets --lib` — Expected: PASS.

---

### Task 7: Load `content/`; migrate assets; layer-limit check

**Files:**
- Modify: `crates/voxel-assets/src/loader.rs` (`JsonAsset { text: String }` for `.json`, `McMetaAsset { text: String }` for `.mcmeta`; delete RON loaders/assets), `handles.rs` (`LoadingHandles { content: Handle<LoadedFolder>, started }`), `assemble.rs` (classify, parse, build, layer check), `texture_array.rs` (signature from Task 5: `push(&ResourceLocation, &Image, Option<u32>)`; callers pass `AnimationMeta::frame_ms()`), `error.rs`, `content.rs` (`ContentStats.tags`), `Cargo.toml` (`serde_json`, drop `ron`)
- Create: `crates/voxel-assets/src/path.rs` — content path classification
- Create: `assets/content/...` (all migrated files), `assets/licenses/kenney.txt` (moved license)
- Delete: `assets/blocks/`, `assets/models/`, `assets/textures/`, `assets/worldgen.ron`, `assets/hotbar.ron`
- Modify: `crates/voxel-assets/tests/fixtures/broken/` (migrate to the new layout; same failure: texture missing), `crates/voxel-assets/tests/load_content.rs`

**Interfaces:**
- Consumes: Tasks 2–6.
- Produces:
  ```rust
  /// What a file under `content/` is.
  pub(crate) enum ContentKind { BlockState, Model, Texture, McMeta, BlockData, Tag, Worldgen, Hotbar }
  impl ContentKind {
      /// Classifies `content/<assets|data>/<ns>/...` into a kind and id; None for files outside the layout.
      pub(crate) fn classify(path: &Path) -> Option<(ContentKind, ResourceLocation)>;
  }
  ```
  Ids: blockstates `horizon:<stem>`; models `horizon:<path under models/ without .json>`; textures `horizon:<path under textures/ without .png>`; mcmeta → the texture id; block data `horizon:<stem>`; tags `horizon:<path under tags/block/>`; worldgen/hotbar fixed files.
- `ContentAssets` gains `device: Option<Res<'w, RenderDevice>>`. Error `ContentError::TooManyLayers { layers: u32, limit: u32, largest: String }` (top three animated textures with frame counts).
- Textures pushed in `ResourceLocation` order (keeps layer indices identical to before, so parity uv1 matches).
- JSON parse errors: `ContentError::Load { path, reason }` with serde_json's line/column.
- Migration content (spec §4.3): base models `horizon:block/{block,cube,cube_all,cube_column,cube_bottom_top,orientable,cross,slab,slab_top}` written as MC JSON; one model per block binding textures (e.g. `horizon:block/log` parent `horizon:block/cube_column`); blockstates mirroring today's variants and rotations; `data/horizon/block/*.json` from today's `solid/selectable/layer/cull_same/properties`; `data/horizon/tags/block/replaceable.json` = water, tall_grass; `water.png.mcmeta` frametime 3 (= 0.15 s); worldgen and hotbar JSON with `horizon:` ids.

- [ ] **Step 1: Write failing tests**

```rust
// path.rs
/// Every layout path maps to its kind and id; others are skipped.
#[test] fn classifies_layout_paths() {
    // content/assets/horizon/blockstates/log.json      → BlockState, horizon:log
    // content/assets/horizon/models/block/cube.json    → Model, horizon:block/cube
    // content/assets/horizon/textures/block/stone.png  → Texture, horizon:block/stone
    // content/assets/horizon/textures/block/water.png.mcmeta → McMeta, horizon:block/water
    // content/data/horizon/block/log.json              → BlockData, horizon:log
    // content/data/horizon/tags/block/replaceable.json → Tag, horizon:replaceable
    // content/readme.txt → None
}
// assemble (unit test on the check helper)
/// Too many layers name the count, the limit and the largest animation.
#[test] fn layer_limit_error_names_counts() {}
```
`load_content.rs`: `real_content_reaches_in_game` keeps 17 blocks, 9 hotbar slots, seed 20261128, 23 layers, 23×8 animation bytes. `broken_content_exits_with_error` expects `"block \`horizon:granite\`: texture \`horizon:block/granite\` not found"` (exact text follows the migrated `MissingTexture` message).

- [ ] **Step 2: Run** `cargo test -p voxel-assets` — Expected: failures/compile errors.
- [ ] **Step 3: Implement** loaders, classification, assembly, layer check; write migrated content; delete old content.
- [ ] **Step 4: Run** `cargo test --workspace && cargo clippy --workspace --tests --examples --benches -- -D warnings && cargo fmt --all --check` — Expected: all pass (mesh_parity returns early without env vars).

---

### Task 8: Block tags

**Files:**
- Create: `crates/voxel-block/src/tags.rs`
- Modify: `registry.rs` (`tags` field, query API), `bake.rs` (`RegistryBuilder::build` expands tags), `error.rs`

**Interfaces:**
- Consumes: `TagFile`, `TagEntry` (Task 3), `RegistryBuilder.tags` (Task 5).
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)] pub struct TagId(u16);
  impl BlockRegistry {
      pub fn tag(&self, id: &ResourceLocation) -> Option<TagId>;
      pub fn has_tag(&self, state: BlockId, tag: TagId) -> bool;   // O(1): bit test
  }
  ```
- Storage: per tag a `Vec<u64>` bitset over state ids (all states of each member block set).
- Errors: `TagCycle { chain }`, `MissingTagEntry { tag, entry }`, `UnsupportedFeature { block: tag, feature: "object tag entries" }`.

- [ ] **Step 1: Write failing tests**

```rust
/// Nested tags include every state of every member block.
#[test] fn nested_tag_covers_all_states() { /* #logs ⊂ #wood; log has 3 states → has_tag true for all three under #wood */ }
/// Tag cycles and missing entries are errors.
#[test] fn tag_cycle_and_missing_entry_are_errors() { /* a → #b → #a ; "horizon:nope" */ }
/// Object entries are reported as unsupported.
#[test] fn object_tag_entry_is_error() {}
/// Unknown tag ids return None; air is in no tag.
#[test] fn unknown_tag_and_air() {}
```

Also in `crates/voxel-assets/tests/load_content.rs`: `real_content_reaches_in_game` asserts `blocks.0.tag(&"horizon:replaceable".parse().unwrap())` is `Some` and `has_tag` holds for the default states of `horizon:water` and `horizon:tall_grass`.

- [ ] **Step 2: Run** `cargo test -p voxel-block tags` — Expected: compile error.
- [ ] **Step 3: Implement** `tags.rs` (a `TagExpander` operation struct borrowing the files and the block index; DFS with a stack for the cycle chain).
- [ ] **Step 4: Run** `cargo test -p voxel-block && cargo clippy -p voxel-block --tests -- -D warnings` — Expected: PASS.

---

### Task 9: `horizon:replaceable` in block placement

**Files:**
- Modify: `crates/voxel-player/src/interaction.rs` (`Placement::replaces_solid` → `Placement::blocked`), `crates/voxel-player/tests/common/mod.rs` (fixture tag), `crates/voxel-player/tests/interaction.rs`

**Interfaces:**
- Consumes: `BlockRegistry::tag`, `has_tag` (Task 8).
- Produces: placement allowed iff the target cell is air or its state has `horizon:replaceable`; if the tag does not exist, only air is replaceable.

- [ ] **Step 1: Write failing tests** (`tests/interaction.rs`)

```rust
/// Blocks replace water and tall grass but not stone.
#[test] fn placement_replaces_only_tagged_blocks() {}
/// A non-solid block outside the tag is not replaced.
#[test] fn untagged_non_solid_block_is_kept() { /* fixture: non-solid "rail" not in tag → placement refused */ }
```
- [ ] **Step 2: Run** `cargo test -p voxel-player --test interaction` — Expected: the second test FAILS (today non-solid means replaceable).
- [ ] **Step 3: Implement**.
- [ ] **Step 4: Run** `cargo test -p voxel-player` — Expected: PASS.

---

### Task 10: Parity, visuals, cleanup

- [ ] **Step 1: Mesh parity**

Run: `PARITY_CHECK=.superpowers/sdd/2026-11-29-content-json-namespaces/parity-ref.txt cargo test -p voxel-world --test mesh_parity`
Expected: PASS (identical except the skipped cross quads). A mismatch is a bug in Tasks 4/5/8, fixed with a regression test there.

- [ ] **Step 2: Screenshots**

Run `VOXEL_SCREENSHOT=/tmp/vh-shots/static_json.png cargo run -q -p voxel-render --example static_chunk` and `cargo run -p voxel-game --release --example tour -- /tmp/vh-shots/tour-json`.
Expected: same as `/tmp/vh-shots/static_greedy.png` and `/tmp/vh-shots/tour-greedy-1/*` except slightly narrower cross plants; log line lists namespaces and tag count.

- [ ] **Step 3: Delete the harness**

Delete `crates/voxel-world/tests/mesh_parity.rs` and the reference file. Run `cargo test --workspace && cargo clippy --workspace --tests --examples --benches -- -D warnings && cargo fmt --all --check` — Expected: all pass.

- [ ] **Step 4: Report** results; ask the user before any commit.
