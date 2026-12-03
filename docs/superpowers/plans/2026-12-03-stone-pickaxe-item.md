# 石镐物品实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 建立独立于方块的物品注册表，让石镐作为不可堆叠、不可放置的物品经过箱子、快捷栏、手持、投掷和拾取，所有物品显示在右手上。

**Architecture:**
- `voxel-block` 解析模型的 `display` 和内置父模型 `builtin/generated`，并把贴图挤出成 `ItemModel`。
- `voxel-inventory` 用自带堆叠上限的 `Item` 句柄取代方块编号。
- `voxel-assets` 构建 `Items` 注册表和 `ItemIcons`。
- `voxel-world` 提供掉落物与手持共用的物品渲染缓存。
- `voxel-player` 在两个 `RightHandGrip` 下显示选中的物品。

**Tech Stack:** Rust 2024、Bevy 0.20、glam、serde、typed-builder、thiserror。

**Spec:** `docs/superpowers/specs/2026-12-03-stone-pickaxe-item-design.md`

## Global Constraints

- 遵守 AGENTS.md，包括以下规则：
  - 新增函数都要有英文的函数级注释。
  - 超过 3 个字段的结构体用 `typed-builder` 构造，`Option` 字段加 `#[builder(default)]`。
  - 测试代码只能放在 `#[cfg(test)] mod tests` 或 crate 的 `tests/` 目录。
  - 日志用 `tracing::info!()` 这类全路径宏，并使用普通格式化参数。
  - 共享上下文的函数挂在持有上下文的结构体上。
- 用户未明确许可前不执行 `git commit`。各任务不单独提交，全部完成后先过 pre-commit，再按 `.gitmessage` 请求提交许可。
- 编号与上限：
  - `max_stack_size` 只接受 1 到 64，未写时为 64。物品文件出现未知字段时报错。
  - 编号 0 保留给空。方块物品按方块顺序排在前面（第 k 种方块的物品编号是 k），非方块物品按名字排在其后。
- 文件约定：
  - 物品 `<ns>:<name>` 的数据文件是 `data/<ns>/item/<name>.json`，模型是 `<ns>:item/<name>`。
  - 内置父模型是 `horizon:builtin/generated`。
- `display` 只解析 `firstperson_righthand`、`thirdperson_righthand` 和 `ground` 三个场合：
  - 子模型按场合整体覆盖父模型，缺失的场合取单位变换。
  - `translation` 的单位是 1/16 格；`rotation` 用角度，按 XYZ 内旋顺序。
- 挤出模型：
  - 正面朝 +Z，位于 z = 8.5/16；背面朝 −Z，位于 z = 7.5/16。
  - 侧面四个角的贴图坐标都取所属像素的中心。
  - 网格进入 `Layer::Cutout`。
- 掉落物碰撞盒保持 `DropMotion::SIZE = 0.30`。
- 石镐贴图取自 Squareful v26.3.0，原样复制，不得修改。
- 正常开局不提供石镐。
- 窗口测试一律通过 `agent-desktop` 在隔离的 KWin 虚拟 Wayland 会话中运行。

## Review Focus

1. **没有物品文件、`block/block.json` 也没有 `display` 的内容包**仍应加载成功。方块物品取单位变换，挖掘、放置和图标照常工作。Task 2 的 `block_only_registry_has_identity_display` 覆盖这一点。
2. **内容包切换后背包里残留的旧 `Item`。** `ItemRegistry::get` 对未知编号返回 `None`；HUD、手持和掉落物都应跳过，而不是 panic。由 Task 2 的 `unknown_item_ids_resolve_to_none` 和 Task 5 的 `unknown_held_item_shows_nothing` 覆盖。
3. **扔出或拖走正在手持的石镐**后，手上应立即变空，不能留下残影。Task 5 的 `throwing_the_selected_pickaxe_empties_the_hand` 覆盖这一点。
4. **物品模型的 `layer0` 指向不存在的贴图，或者物品缺少模型**时，应报出指名该物品的加载错误，而不是 panic。由 Task 2 的 `item_model_errors_name_the_item` 覆盖。
5. **挂在相机或手臂下的物品**应按自己所在的世界格采光，不能用父级的局部坐标或原点；第一帧取样前保持隐藏。Task 4 的 `child_items_sample_their_world_cell` 覆盖这一点。

---

### Task 1: 模型 `display`、内置 generated 父模型与挤出

**Files:**
- Modify: `crates/voxel-block/src/schema/model.rs`（`ModelFile.display`、`DisplayFile`、`TransformFile`）
- Create: `crates/voxel-block/src/schema/item_data.rs`（`ItemDataFile`）
- Modify: `crates/voxel-block/src/schema/mod.rs`、`crates/voxel-block/src/lib.rs`（导出）
- Modify: `crates/voxel-block/src/resolve.rs`（`display`、`generated_layer`，以及在内置父模型处终止继承链）
- Modify: `crates/voxel-block/src/error.rs`（`RegistryError::NotGenerated { model: String }`）
- Create: `crates/voxel-block/src/item.rs`（`DisplayTransform`、`ItemDisplay`、`ItemModel`）
- Modify: `crates/voxel-mesh/src/buffers.rs`（`impl From<&ItemModel> for MeshBuffers`）

**Interfaces:**
- Produces:
  - `pub struct TransformFile { rotation: [f32; 3], translation: [f32; 3], scale: [f32; 3] }`：缺省值依次为 0、0、1。
  - `pub struct DisplayFile { firstperson_righthand, thirdperson_righthand, ground: Option<TransformFile> }`：忽略其他场合的键。
  - `ModelFile.display: Option<DisplayFile>`
  - `pub struct ItemDataFile { pub max_stack_size: u8 }`：使用 `deny_unknown_fields`，缺省为 64，实现 `FromJson`。
  - `#[derive(Clone, Copy, Debug, PartialEq)] pub struct DisplayTransform { pub translation: Vec3, pub rotation: Quat, pub scale: Vec3 }`
    - `Default` 为单位变换。
    - `impl From<&TransformFile>`：平移除以 16，角度转为弧度后用 `Quat::from_euler(EulerRot::XYZ, ..)`。
  - `#[derive(Clone, Copy, Debug, Default, PartialEq)] pub struct ItemDisplay { pub first_person, pub third_person, pub ground: DisplayTransform }`
  - `#[derive(Clone, Debug, PartialEq, TypedBuilder)] pub struct ItemModel { pub faces: Vec<BakedFace>, pub layer: Layer, pub display: ItemDisplay, #[builder(default)] pub sprite: Option<TextureRef> }`
  - `ItemModel::generated(sprite: TextureRef, edge: u32, opaque: impl Fn(UVec2) -> bool, display: ItemDisplay) -> Self`：`opaque` 的像素坐标以贴图左上角为原点，x 向右、y 向下。
  - `ModelResolver::GENERATED: &str = "builtin/generated"`
  - `ModelResolver::display(&self, id: &ResourceLocation) -> Result<ItemDisplay, RegistryError>`
  - `ModelResolver::generated_layer(&self, id: &ResourceLocation) -> Result<ResourceLocation, RegistryError>`
  - `impl From<&ItemModel> for MeshBuffers`：模型居中，`item_light = true`，规则与 `cropped` 的完整窗口相同。

- [ ] **Step 1: 写失败测试**

`resolve.rs` 的 tests 中用现有的 `models()` 辅助函数构造以下三个模型：
- `item/generated`：`{"parent":"builtin/generated","display":{"ground":{"scale":[2,2,2]}}}`
- `item/handheld`：`{"parent":"item/generated","display":{"thirdperson_righthand":{"rotation":[0,0,90],"translation":[16,0,0]}}}`
- `item/pick`：`{"parent":"item/handheld","textures":{"layer0":"item/pick"}}`

```rust
#[test]
fn child_display_overrides_parent_per_context() {
    let d = resolver.display(&id("item/pick")).unwrap();
    assert_eq!(d.ground.scale, Vec3::splat(2.));
    assert_eq!(d.third_person.translation, Vec3::X);
    assert!(d.third_person.rotation.abs_diff_eq(Quat::from_rotation_z(FRAC_PI_2), 1e-6));
    assert_eq!(d.first_person, DisplayTransform::default());
}
#[test]
fn builtin_generated_parent_needs_no_file() {
    assert!(resolver.resolve(&id("item/pick")).unwrap().elements.is_empty());
    assert_eq!(resolver.generated_layer(&id("item/pick")).unwrap().to_string(), "horizon:item/pick");
}
#[test]
fn generated_layer_requires_the_builtin_parent() {
    // A plain cube model (existing fixture) is not an extruded sprite.
    assert!(matches!(resolver.generated_layer(&id("block/cube")), Err(RegistryError::NotGenerated { .. })));
}
```

`item.rs` 的 tests：

```rust
/// A 2×1 bar at texels (3,4) and (4,4) of a 16-texel sprite.
fn bar() -> ItemModel {
    ItemModel::generated(TextureRef { base_layer: 7 }, 16,
        |t| t.y == 4 && (3..=4).contains(&t.x), ItemDisplay::default())
}
#[test]
fn extruded_sprite_has_front_back_and_outline_sides() {
    let m = bar();
    assert_eq!(m.faces.len(), 2 + 6);
    assert_eq!(m.layer, Layer::Cutout);
    assert_eq!(m.sprite, Some(TextureRef { base_layer: 7 }));
    let front = m.faces.iter().find(|f| f.normal == Vec3::Z).unwrap();
    assert!(front.corners.iter().all(|c| c.z == 8.5 / 16.));
    assert_eq!((front.corners[3], front.uvs[3]), (Vec3::new(0., 1., 8.5 / 16.), Vec2::ZERO));
    let back = m.faces.iter().find(|f| f.normal == -Vec3::Z).unwrap();
    assert!(back.corners.iter().all(|c| c.z == 7.5 / 16.));
}
#[test]
fn side_faces_sample_their_own_texel() {
    let m = bar();
    let west = m.faces.iter().find(|f| f.normal == -Vec3::X).unwrap();
    assert!(west.corners.iter().all(|c| c.x == 3. / 16.));
    assert!(west.uvs.iter().all(|&uv| uv == Vec2::new(3.5, 4.5) / 16.));
}
#[test]
fn display_transform_converts_minecraft_units() {
    let file: TransformFile = serde_json::from_str(r#"{"rotation":[90,0,0],"translation":[8,0,0],"scale":[2,2,2]}"#).unwrap();
    let t = DisplayTransform::from(&file);
    assert_eq!((t.translation, t.scale), (Vec3::new(0.5, 0., 0.), Vec3::splat(2.)));
    assert!(t.rotation.abs_diff_eq(Quat::from_rotation_x(FRAC_PI_2), 1e-6));
}
```

`item_data.rs` 的 tests：

```rust
#[test]
fn item_data_defaults_and_rejects_unknown_fields() {
    assert_eq!(ItemDataFile::from_json("{}").unwrap().max_stack_size, 64);
    assert_eq!(ItemDataFile::from_json(r#"{"max_stack_size":1}"#).unwrap().max_stack_size, 1);
    assert!(ItemDataFile::from_json(r#"{"stack":1}"#).is_err());
}
```

`voxel-mesh/src/buffers.rs` 的 tests：

```rust
#[test]
fn item_model_mesh_has_one_quad_per_face() {
    // Build the bar() model from Task 1 inline; 8 faces, cutout layer.
    let mesh = MeshBuffers::from(&model);
    assert_eq!(mesh.quad_count(), 8);
    assert!(mesh.decoded().all(|v| v.item_light));
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p voxel-block -p voxel-mesh 2>&1 | tail -30`
Expected: 编译失败，提示 `ItemModel`、`DisplayTransform`、`ItemDataFile`、`display` 和 `generated_layer` 未定义。

- [ ] **Step 3: 实现**

- **继承链终止：** `chain()` 遇到 parent 等于 `horizon:builtin/generated` 时正常结束，不去查找模型文件。`generated_layer` 和 `resolve` 需要知道链是否以它结束。
- **`display`：** 从根模型往叶模型合并，三个场合各自覆盖，最后转为 `DisplayTransform`。
- **`generated_layer`：**
  - 链不以内置父模型结束时，返回 `NotGenerated { model }`。
  - 否则用现有的 `TextureBinding` 解析 `#layer0`；变量未定义时返回现有的变量错误。
- **挤出：** 正面和背面各一个覆盖整个单位方形的面，uv 从 (0,0)（左上）到 (1,1)。背面像镜子一样左右翻转。每个不透明像素的四条边，若邻格越界或透明，就补一个侧面：法线朝外，厚度从 7.5/16 到 8.5/16，`cull`、`boundary`、`ao_face` 和 `tile` 都为 `None`。
- **`From<&ItemModel>`：** 把 `cropped` 内逐面推入的循环提成私有方法，供 `cropped` 和这个新转换共用。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p voxel-block -p voxel-mesh 2>&1 | tail -15`
Expected: 全部通过，包括原有的模型解析测试。

---

### Task 2: `Item` 句柄、`Items` 注册表、图标与内容文件

**Files:**
- Create: `crates/voxel-inventory/src/item.rs`；Modify: `crates/voxel-inventory/src/lib.rs`
- Modify: `crates/voxel-assets/src/path.rs`（`ContentKind::ItemData`）
- Modify: `crates/voxel-assets/src/assemble.rs`：
  - 解析物品数据文件。
  - `item/` 贴图进入贴图数组。
  - 构建 `Items` 和 `ItemIcons`。
  - `ContentStats` 增加物品计数。
- Create: `crates/voxel-assets/src/items.rs`（`ItemDef`、`ItemRegistry`、`ItemBaker`）
- Modify: `crates/voxel-assets/src/content.rs`（`Items` 资源、`Content.items`）
- Modify: `crates/voxel-assets/src/handles.rs`（插入 `Items`）
- Modify: `crates/voxel-assets/src/icons.rs`（`BlockIcons` → `ItemIcons`）
- Modify: `crates/voxel-assets/src/texture_array.rs`（`OpaqueTexels::texel`）
- Modify: `crates/voxel-assets/src/error.rs`（`ContentError::Item`）
- Modify: `crates/voxel-assets/Cargo.toml`（依赖 `voxel-inventory`，按语义分组）
- Create：
  - `assets/content/data/horizon/item/stone_pickaxe.json`
  - `assets/content/assets/horizon/models/item/{generated,handheld,stone_pickaxe}.json`
  - `assets/content/assets/horizon/textures/item/stone_pickaxe.png`
- Modify: `assets/content/assets/horizon/models/block/block.json`、`assets/licenses/squareful.txt`
- Test: `crates/voxel-assets/tests/load_content.rs`

**Interfaces:**
- Consumes: Task 1 的 `ItemModel`、`ItemDisplay`、`ItemDataFile`，以及 `ModelResolver::{display, generated_layer}`。
- Produces:
  - `#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)] pub struct Item { id: u16, max_stack_size: u8 }`，提供以下 `const fn`：
    - `Item::new(id: u16, max_stack_size: u8) -> Self`
    - `id(self) -> u16`
    - `max_stack_size(self) -> u8`
  - `pub struct ItemDef { pub name: ResourceLocation, pub item: Item, pub block: Option<u16>, pub model: ItemModel }`（用 TypedBuilder，`block` 字段 `#[builder(default)]`）。
  - `ItemRegistry`：
    - `ItemRegistry::build(blocks: &BlockRegistry, block_display: ItemDisplay, generated: impl IntoIterator<Item = (ResourceLocation, ItemDataFile, ItemModel)>) -> Result<Self, ContentError>`
    - `get(&self, item: Item) -> Option<&ItemDef>`：编号越界或上限不符时返回 `None`。
    - `block_item(&self, block: u16) -> Option<Item>`：空气返回 `None`。
    - `by_name(&self, name: &ResourceLocation) -> Option<Item>`
    - `iter(&self) -> impl Iterator<Item = &ItemDef>`
  - `ItemBaker<'a> { resolver: ModelResolver<'a>, table: &'a TextureTable, opaque: &'a OpaqueTexels }`（用 TypedBuilder），提供：
    - `model(&self, name: &ResourceLocation) -> Result<ItemModel, ContentError>`
    - `block_display(&self) -> ItemDisplay`：`horizon:block/block` 不存在时取默认值。
  - `#[derive(Clone, Debug, Resource)] pub struct Items(pub Arc<ItemRegistry>)`
  - `ItemIcons::get(&self, item: Item) -> Option<&Handle<Image>>`
  - `ItemIcons::bake(blocks: &BlockRegistry, items: &ItemRegistry, textures: &TextureArray, images: &mut Assets<Image>) -> Self`
  - `OpaqueTexels::texel(&self, layer: u16, texel: UVec2) -> bool`
  - `ContentError::Item { item: String, reason: String }`：显示为 `` item `{item}`: {reason} ``。

- [ ] **Step 1: 取得石镐贴图**

1. 在一个新建的空临时目录里，从 `https://api.modrinth.com/v2/project/xekrsquarepattern/version` 找到 `version_number` 为 `v26.3.0` 的主文件并下载。
2. 解压后，把 `assets/minecraft/textures/item/stone_pickaxe.png` 原样复制到 `assets/content/assets/horizon/textures/item/stone_pickaxe.png`。
3. 在 `squareful.txt` 补一句：`item/` 下的贴图同样是原样副本。

Run: `file assets/content/assets/horizon/textures/item/stone_pickaxe.png && cmp <解压路径>/stone_pickaxe.png assets/content/assets/horizon/textures/item/stone_pickaxe.png`
Expected: `PNG image data, 16 x 16`，`cmp` 没有输出。如果资源包里没有这个文件，或者尺寸不是 16×16，停下来询问用户。

- [ ] **Step 2: 写内容文件**

- `item/stone_pickaxe.json`：`{"max_stack_size": 1}`
- `models/item/generated.json`：`{"parent": "horizon:builtin/generated", "display": {"ground": {"translation": [0, 2, 0], "scale": [2, 2, 2]}}}`
- `models/item/handheld.json`：`{"parent": "horizon:item/generated", "display": {"thirdperson_righthand": {"rotation": [0, -90, 55], "translation": [0, 4, 0.5], "scale": [0.85, 0.85, 0.85]}, "firstperson_righthand": {"rotation": [0, -90, 25], "translation": [1.13, 3.2, 1.13], "scale": [0.68, 0.68, 0.68]}}}`
- `models/item/stone_pickaxe.json`：`{"parent": "horizon:item/handheld", "textures": {"layer0": "horizon:item/stone_pickaxe"}}`
- `models/block/block.json`：`{"display": {"firstperson_righthand": {"rotation": [0, 45, 0], "scale": [0.4, 0.4, 0.4]}, "thirdperson_righthand": {"rotation": [75, 45, 0], "translation": [0, 2.5, 0], "scale": [0.375, 0.375, 0.375]}}}`

这里的手持数值只是初值，Task 6 会按实机截图调整。`ground` 不写，即为单位变换，方块掉落物的外观保持不变。

- [ ] **Step 3: 写失败测试**

`path.rs` 的 `classifies_layout_paths` 增加一行：`("content/data/horizon/item/stone_pickaxe.json", Some((ContentKind::ItemData, "horizon:stone_pickaxe")))`。

`items.rs` 的 tests 用 `content.rs` tests 中构造 `BlockRegistry` 的方式造两个方块 `a` 和 `b`：

```rust
#[test]
fn block_items_share_block_numbers() {
    let items = ItemRegistry::build(&blocks, ItemDisplay::default(), []).unwrap();
    let b = blocks.block_by_name("b").unwrap();
    let item = items.block_item(b).unwrap();
    assert_eq!((item.id(), item.max_stack_size()), (b, 64));
    assert_eq!(items.get(item).unwrap().block, Some(b));
    assert_eq!(items.block_item(0), None);
}
#[test]
fn block_only_registry_has_identity_display() {
    let items = ItemRegistry::build(&blocks, ItemDisplay::default(), []).unwrap();
    assert!(items.iter().all(|d| d.model.display == ItemDisplay::default()));
}
#[test]
fn generated_items_follow_blocks_in_name_order() {
    // Two extra items "zeta" (max 1) and "alpha" (max 16), passed in that order.
    let alpha = items.by_name(&id("alpha")).unwrap();
    let zeta = items.by_name(&id("zeta")).unwrap();
    assert_eq!((alpha.id(), zeta.id()), (3, 4));
    assert_eq!((alpha.max_stack_size(), zeta.max_stack_size()), (16, 1));
    assert_eq!(items.get(zeta).unwrap().block, None);
}
#[test]
fn item_named_like_a_block_is_an_error() { /* extra item "b" → ContentError::Item naming "horizon:b" */ }
#[test]
fn stack_size_outside_1_to_64_is_an_error() { /* 0 and 65 each → ContentError::Item */ }
#[test]
fn unknown_item_ids_resolve_to_none() {
    assert!(items.get(Item::new(999, 64)).is_none());
    assert!(items.get(Item::new(1, 1)).is_none()); // id of a block item with the wrong limit
}
#[test]
fn item_model_errors_name_the_item() {
    // ItemBaker over in-memory models: "x" has no item/x model; "y"'s layer0 is not in the table.
    for (name, needle) in [("x", "horizon:x"), ("y", "horizon:y")] {
        let err = baker.model(&id(name)).unwrap_err().to_string();
        assert!(err.contains(needle), "{err}");
    }
}
```

在 `load_content.rs` 新增：

```rust
#[test]
fn stone_pickaxe_loads_as_an_unplaceable_single_item() {
    // real pack
    let pick = items.by_name(&"horizon:stone_pickaxe".parse().unwrap()).unwrap();
    let def = items.get(pick).unwrap();
    assert_eq!((pick.max_stack_size(), def.block), (1, None));
    assert_eq!(def.model.layer, Layer::Cutout);
    assert!(def.model.sprite.is_some() && def.model.faces.len() > 2);
    assert_ne!(def.model.display.third_person, DisplayTransform::default());
    let icon = images.get(icons.get(pick).unwrap()).unwrap();
    assert_eq!(icon.size(), UVec2::splat(16));
    let stone = blocks.block_by_name("horizon:stone").unwrap();
    assert_eq!(items.block_item(stone).unwrap().id(), stone);
}
```

另外，把 `inventory_icons_show_models_and_textures_from_the_pack` 改用 `ItemIcons` 和 `block_item`。

- [ ] **Step 4: 运行测试，确认失败**

Run: `cargo test -p voxel-assets 2>&1 | tail -30`
Expected: 编译失败，提示 `Item`、`ItemRegistry`、`ItemIcons` 和 `ContentKind::ItemData` 未定义。

- [ ] **Step 5: 实现**

- **组装顺序：**
  1. 贴图数组（含 `item/` 前缀）。
  2. 方块注册表。
  3. `OpaqueTexels`。
  4. `ItemBaker` 为每个物品文件生成模型。
  5. `ItemRegistry::build`。
  6. `ItemIcons::bake`。
- **`ItemBaker::model`：**
  - 模型 `<ns>:item/<name>` 不存在时，报 `ContentError::Item`，`reason` 为 ``missing model `…` ``。
  - `layer0` 不在贴图表里时，报 `ContentError::Item`，`reason` 为 ``texture `…` not found``。
  - 其余解析错误包进 `ContentError::Item`，原文作为 `reason`。
  - 成功时调用 `ItemModel::generated(tex, opaque.edge(), |t| opaque.texel(tex.base_layer, t), resolver.display(..)?)`。
- **方块物品：**
  - 模型的 faces 取 `blocks.item_model(b)` 在 `IVec3::ZERO` 处的全部面，`layer` 取该状态的层，`display` 取 `block_display`，`sprite` 为 `None`。
  - 名字取 `BlockDef::name`。
- **图标：**
  - 有 `sprite` 的物品，图标是这一图层的 16×16 原始像素，采样器为 `ImageSampler::nearest()`。
  - 其余物品沿用 `IconCanvas`。
- **插入时机：** `handles.rs` 与 `Blocks` 一起插入 `Items` 和 `ItemIcons`。

- [ ] **Step 6: 运行测试，确认通过**

Run: `cargo test -p voxel-assets -p voxel-inventory 2>&1 | tail -15`
Expected: 全部通过。工作区其他 crate 此时仍引用 `BlockIcons`，编译失败是预期的，Task 3 会处理。

---

### Task 3: 堆叠改用 `Item`，全工作区迁移

**Files:**
- Modify: `crates/voxel-inventory/src/{stack.rs,container/mod.rs,container/pickup.rs,container/transfer.rs}`、`crates/voxel-inventory/tests/containers.rs`
- Modify: `crates/voxel-world/src/drops/{mod.rs,merge.rs,render.rs,index.rs}`、`crates/voxel-world/src/chest.rs`
- Modify：
  - `crates/voxel-player/src/{inventory.rs,lib.rs}`
  - `crates/voxel-player/src/interaction/{mod.rs,mining.rs}`
  - `crates/voxel-player/src/menu/{mod.rs,player.rs,storage.rs,gesture.rs}`
  - `crates/voxel-player/src/hud/{slot.rs,preview.rs}`
- Modify: `crates/voxel-game/examples/tour.rs`
- Modify: `crates/voxel-player/tests/common/mod.rs`、`crates/voxel-world/tests/common/mod.rs`：插入 `Items`，并提供辅助函数 `pickaxe_items(&BlockRegistry, ItemDisplay) -> ItemRegistry`。它在方块物品之外加入 `horizon:stone_pickaxe`（上限 1），模型用 `ItemModel::generated(TextureRef { base_layer: 0 }, 16, |_| true, display)`。
- Test：
  - `crates/voxel-inventory/tests/containers.rs`
  - `crates/voxel-world/tests/{chests.rs,drops.rs}`
  - `crates/voxel-player/tests/interaction.rs`
  - 其余引用 `ItemStack` 的测试，只做迁移

**Interfaces:**
- Consumes: Task 2 的 `Item`、`Items`、`ItemIcons`，以及 `ItemRegistry::{get, block_item}`。
- Produces:
  - `pub struct ItemStack { pub item: Item, pub count: u8 }`
  - `ItemStack::is_valid(self) -> bool`：编号非 0，且 `1 <= count <= item.max_stack_size()`。
  - `ItemStack::is_full(self) -> bool`
  - 删除 `ItemStack::LIMIT`。
  - `Container::take_one(&mut self, slot) -> Option<Item>`
  - `Container::reserve_one(&mut self, item: Item) -> Option<Pickup<'_>>`
  - `Container::collect_one(&mut self, item: Item) -> bool`
  - `Inventory::collect_one(&mut self, item: Item) -> bool`
  - `DroppedItem::mined(item: Item, cell: IVec3, face: Face) -> Option<Self>`

- [ ] **Step 1: 写失败测试**

在 `containers.rs` 新增（`pick = Item::new(40, 1)`，`stone = Item::new(3, 64)`）：

```rust
#[test]
fn single_item_stacks_never_merge() {
    let mut c = Container::<3>::default();
    assert!(c.collect_one(pick) && c.collect_one(pick) && c.collect_one(pick));
    assert!(!c.collect_one(pick));
    assert!((0..3).all(|s| c.stack(s) == Some(ItemStack { item: pick, count: 1 })));
}
#[test]
fn dropping_a_pickaxe_onto_a_pickaxe_changes_nothing() {
    // slots 0 and 1 each hold one pickaxe
    assert!(!c.transfer_within(0, 1, TransferAmount::Stack));
    assert!(!c.transfer_within(0, 1, TransferAmount::One));
}
#[test]
fn block_items_still_fill_to_64() {
    let mut c = Container::<1>::default();
    assert_eq!(c.insert(ItemStack { item: stone, count: 70 }), 6);
}
```

在 `chests.rs` 新增 `pickaxe_round_trips_between_inventory_and_chest`：石镐和 5 块石头放进背包，石镐移入箱子再移回。最终背包里恰好有一把上限为 1 的石镐、5 块石头，箱子为空。

在 `drops.rs` 新增 `thrown_pickaxes_stay_separate_and_return_whole`：在同一点生成两个石镐掉落物，等待超过合并所需的帧数后仍是两个实体，拾取后背包占两格，每格 1 把。

在 `interaction.rs` 新增：
- `pickaxe_does_not_place_blocks`：快捷栏 0 放石镐，对着地面右键。目标格仍是空气，背包不变。
- `pickaxe_still_opens_chests`：沿用现有开箱测试的布置，换成持石镐，断言箱子菜单打开。

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p voxel-inventory 2>&1 | tail -20`
Expected: 编译失败，`ItemStack` 没有 `item` 字段。

- [ ] **Step 3: 实现迁移**

- **voxel-inventory：** 所有原先写 `ItemStack::LIMIT` 的地方改用 `stack.item.max_stack_size()` 或 `is_full()`，`Pickup` 持有 `Item`。
- **voxel-world：**
  - `MergeSlot` 以 `item: Item` 作键，跳过已满的堆。
  - `DropModels` 以物品编号作键，模型取 `items.get(item)` 的 `ItemModel`，网格用 `MeshBuffers::from(&def.model)`。找不到定义时跳过并 `tracing::debug!`。
- **voxel-player：**
  - `HeldBlock` 增加 `items: Res<Items>`，`block()` 返回 `items.get(stack.item)?.block`。
  - 放置成功后，`debug_assert_eq!(removed, Some(stack.item))`。
  - 挖掘掉落用 `items.block_item(kind)`。
  - HUD 和拖拽预览改用 `ItemIcons::get(stack.item)`，比较也改为比较 `item`。
  - 日志里的 `block` 改为物品名。
- **测试辅助：** 两个 `common/mod.rs` 在插入 `Blocks` 时同时插入 `Items(Arc::new(ItemRegistry::build(&registry, ItemDisplay::default(), [])?))`，需要石镐的测试改用 `pickaxe_items`。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test --workspace 2>&1 | tail -20`
Expected: 全部通过，`cargo clippy --workspace --all-targets -- -D warnings` 无输出。

---

### Task 4: 共享物品渲染、地面姿态与世界坐标采光

**Files:**
- Modify: `crates/voxel-world/src/drops/render.rs`（`DropModels` 改名为 `ItemModels`，新增 `ItemRenderer`、`ItemVisual`、`GroundPose`）
- Modify: `crates/voxel-world/src/drops/motion.rs`（`animate` 叠加 `GroundPose`）
- Modify: `crates/voxel-world/src/drops/lighting.rs`（非掉落物按 `GlobalTransform` 采光）
- Modify: `crates/voxel-world/src/drops/mod.rs`、`crates/voxel-world/src/lib.rs`（导出）
- Test: `crates/voxel-world/tests/drops.rs`

**Interfaces:**
- Consumes: Task 2 的 `Items`、`ItemDef.model.display`，Task 3 的 `ItemStack.item`。
- Produces:
  - `#[derive(SystemParam)] pub struct ItemRenderer<'w>`：持有 `ResMut<ItemModels>`、`Res<Items>`、`Res<VoxelMaterials>`、`ResMut<Assets<Mesh>>`。
  - `ItemRenderer::visual(&mut self, item: Item) -> Option<ItemVisual>`：首次调用时生成网格并缓存。
  - `#[derive(Clone)] pub struct ItemVisual { pub display: ItemDisplay, mesh: Mesh3d, material: MeshMaterial3d<VoxelMaterial> }`
  - `ItemVisual::lit(self) -> impl Bundle`：包含网格、材质、`ItemLight::default()` 和 `MeshTag::default()`。
  - `#[derive(Component)] pub(crate) struct GroundPose(Transform)`

- [ ] **Step 1: 写失败测试**

以下测试放在 `drops.rs`，使用世界测试应用，`Items` 用 `pickaxe_items`，传入的 `display` 把 `ground.scale` 设为 2：

```rust
#[test]
fn dropped_pickaxe_renders_at_its_ground_pose() {
    // spawn a pickaxe drop and a stone drop on the floor, run a few updates
    assert_eq!(transform_of(pick).scale, Vec3::splat(0.30 * 2.));
    assert_eq!(transform_of(stone).scale, Vec3::splat(0.30));
    assert!(has_mesh(pick) && has_mesh(stone));
}
#[test]
fn child_items_sample_their_world_cell() {
    // Parent at a lit cell far from the origin; child carries ItemVisual::lit() and Visibility::Hidden.
    // App includes TransformPlugin. After the first update the child is still hidden;
    // once the parent's chunk field exists the child's MeshTag equals the light at the parent's cell,
    // not at the origin cell.
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p voxel-world --test drops 2>&1 | tail -20`
Expected: 失败。石镐的缩放是 0.30 而不是 0.60；`ItemVisual` 未定义。

- [ ] **Step 3: 实现**

- **`DropModels::attach`：** 改用 `ItemRenderer::visual`，插入 `visual.lit()` 和 `GroundPose(Transform { translation, rotation, scale })`，三项都取自 `display.ground`。
- **`animate`：** 有 `GroundPose` 时写入 `motion.transform(..) * pose.0`。
- **`ItemLight::sample`：**
  - 掉落物继续用 `DroppedItem::position()`。
  - 其他物体用 `GlobalTransform::translation()`。
  - 本轮刚加入、还没传播过的 `GlobalTransform`（`Ref::is_added`）跳过。
- **清理：** `ItemModels::clear` 沿用原来的清理时机。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test -p voxel-world -p voxel-player 2>&1 | tail -15`
Expected: 全部通过，包括 `voxel-player/tests/mining.rs` 中的碎屑测试。

---

### Task 5: 右手手持模型

**Files:**
- Create: `crates/voxel-player/src/avatar/held.rs`
- Modify: `crates/voxel-player/src/avatar/mod.rs`：
  - `RightHandGrip` 改为枚举。
  - 生成握持点时标明场合。
  - 注册跟随系统。
- Modify: `crates/voxel-player/src/lib.rs`（导出）
- Test: `crates/voxel-player/tests/held.rs`（新建）

**Interfaces:**
- Consumes: Task 4 的 `ItemRenderer::visual` 和 `ItemVisual::lit`，Task 2 的 `ItemDisplay`。
- Produces:
  - `#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)] #[require(Transform = …, Visibility)] pub enum RightHandGrip { FirstPerson, ThirdPerson }`：`require` 的变换值与原来相同。
  - `#[derive(Component)] pub struct HeldModel(pub Item)`：放在握持点的子实体上。
  - `HeldModel::follow`：
    - 运行时机：`Update`，在 `PlayerSet::Interact` 之后，仅在 `InGame` 状态且 `VoxelMaterials` 存在时运行。
    - 读取快捷栏选中格的物品。每个握持点只保留一个对应的子实体；物品变化时先删除再生成，选中空格时删除。
    - 子实体包含 `HeldModel`、`visual.lit()`、`Visibility::Hidden`，以及对应场合的 `display` 变换。
    - 第一人称的子实体额外加 `NotShadowCaster`。

- [ ] **Step 1: 写失败测试**

`held.rs` 使用玩家测试应用：
- 加入 `init_asset::<Mesh>()`、`init_asset::<VoxelMaterial>()` 和默认句柄的 `VoxelMaterials`。
- `Items` 用 `pickaxe_items`。
- 手动生成两个实体 `RightHandGrip::FirstPerson` 和 `RightHandGrip::ThirdPerson`。

```rust
#[test]
fn grips_follow_the_selected_hotbar_item() {
    // slot 0: pickaxe, slot 1: stone; selection starts at 0
    assert_eq!(held(&app, first), Some(pick));
    assert_eq!(held(&app, third), Some(pick));
    assert_eq!(held_transform(&app, third), display_of(pick).third_person);
    select(&mut app, 1);
    assert_eq!(held(&app, first), Some(stone));
    select(&mut app, 2); // empty
    assert_eq!(held(&app, first), None);
    assert_eq!(children_with_held_model(&app, first), 0);
}
#[test]
fn throwing_the_selected_pickaxe_empties_the_hand() {
    // throw slot 0 through the existing throw input used by tests/inventory_input/throwing.rs
    assert_eq!(held(&app, third), None);
}
#[test]
fn unknown_held_item_shows_nothing() {
    // put ItemStack { item: Item::new(999, 1), count: 1 } directly into slot 0
    assert_eq!(held(&app, first), None);
}
```

- [ ] **Step 2: 运行测试，确认失败**

Run: `cargo test -p voxel-player --test held 2>&1 | tail -20`
Expected: 编译失败，提示 `RightHandGrip::FirstPerson` 和 `HeldModel` 未定义。

- [ ] **Step 3: 实现**

- `avatar/mod.rs` 生成握持点时：手臂下用 `RightHandGrip::ThirdPerson`，`Joint::HandView` 下用 `RightHandGrip::FirstPerson`。
- 跟随系统在 `AvatarPlugin::build` 中无条件注册，靠 `run_if` 控制运行，所以无头测试也能执行它。
- 显示变换转成 `Transform { translation, rotation, scale }`。

- [ ] **Step 4: 运行测试，确认通过**

Run: `cargo test --workspace 2>&1 | tail -15`
Expected: 全部通过。

---

### Task 6: 示例场景、实机调姿与收尾

**Files:**
- Modify: `crates/voxel-game/examples/avatar/main.rs`：在 `Scene::stage` 中预置快捷栏。0 号格放石镐，1 到 3 号格放石头、木板和玻璃，选中 0 号格。
- Modify（只改数值）：`assets/content/assets/horizon/models/item/{generated,handheld}.json`、`models/block/block.json`
- Modify: `docs/superpowers/specs/2026-12-03-stone-pickaxe-item-design.md`，在「验收」下补写最终的 `display` 数值和截图结论。

- [ ] **Step 1: 预置快捷栏并截图**

`Scene` 增加 `inventory: ResMut<Inventory>` 和 `items: Res<Items>`，用 `items.by_name` 和 `block_item` 填入物品。

Run（在私有 `XDG_RUNTIME_DIR` 下，通过 `agent-desktop` 执行）：
- `dbus-run-session -- kwin_wayland --virtual --exit-with-session -- cargo run --release -p voxel-game --example avatar -- <空目录>`
- 再运行一次，参数加 `--shoulders`。

Expected: 示例正常退出，第一人称挥击帧和过肩帧的 PNG 都写出。

- [ ] **Step 2: 看图调姿**

读取截图，逐项确认：
- 第一人称：镐头朝前上方，握柄落在手掌位置，不穿过镜头。
- 过肩：镐由右手握住，镐头朝前，挥击时随手臂一起动。
- 地面掉落的镐约为方块掉落物的两倍大，不陷入地面。

不符合时只调整三份模型 JSON 的 `display` 数值，然后重跑 Step 1。最终数值写入设计文档。

- [ ] **Step 3: 方块手持检查**

在示例里临时选中 1 号格截一张图，确认手上显示的是缩小的石头。确认后恢复为选中 0 号格。

Expected: 手上的石头方块带贴图、受光照，没有朝向错误。

- [ ] **Step 4: 全量验证**

Run: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace 2>&1 | tail -20`
Expected: 无格式差异，没有 clippy 警告，测试全部通过。

Run: `git add -A && pre-commit run --all-files`
Expected: 全部 Passed，不修改任何文件。注意：不要用 `git add -N`。

- [ ] **Step 5: 请求提交许可**

先读 `.gitmessage`，拟好提交信息：标题 `feat(items): add item registry and a held stone pickaxe`，正文按模板写两条要点。然后向用户报告并等待许可，不要自行提交。
