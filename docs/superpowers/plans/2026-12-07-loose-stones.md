# 地表碎石实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 地上散落石子和燧石：右键捡、左键打掉、Shift+右键放回；石子遍布陆地，燧石只在水边。

**Architecture:**
- **方块与交互**：碎石是带新行为 `loose` 的普通方块，方块物品就是捡起来的物品，不可被替换。拾取和"这只手能不能放"都由 `HeldBlock` 的方法负责，`Target::place_block` 只按右键顺序调用它们。
- **世界生成**：地形块里植物放完后，多一遍按 8×8 小格成簇的处理，写进同一个 `Meadow`。

**Tech Stack:** Rust、Bevy 0.20.1、Python 3（texgen，须通过 `ruff check`）。

**Spec:** [2026-12-07-loose-stones-design.md](../specs/2026-12-07-loose-stones-design.md)

## Global Constraints

- 方块和物品名：`horizon:rock`（石子）、`horizon:flint`（燧石），堆叠 64。
- 方块数据：`hardness: 0`、`solid: false`、`render_layer: "cutout"`、`behaviors: { "needs_support": true, "loose": true }`。
- 碎石不加入 `ground_cover` 或 `replaceable`。这次不做 `knappable` 物品标签，留到第 3 项。
- 翻译：`block.horizon.rock` 是 "Rock" 和"石子"，`block.horizon.flint` 是 "Flint" 和"燧石"。
- 世界生成配置：`"loose": { "rock": "horizon:rock", "flint": "horizon:flint", "rock_chance": 0.3, "flint_chance": 0.6 }`。
  - 整节可省略，省略时不生成碎石；
  - 两个概率必须在 `0..=1` 之间，否则报配置错误。
- 右键顺序：
  1. 打开菜单方块、开关门；
  2. 拾取 `loose` 方块；
  3. 主手放置；
  4. 副手放置。
- 一只手要放置会放出 `loose` 方块的物品，必须同时满足：按住 Shift（左或右），并且对着实心方块的顶面（`hit.face == Face::Up`）。
- 拾取只放进 `Inventory::STORAGE`（0–35 格）。
- 贴图和方块模型由 `tools/texgen` 生成，32 像素；不复制其他游戏的素材。
- 项目规则（AGENTS.md）：
  - 新函数要有英文注释；
  - 超过 3 个字段的结构体用 `typed-builder`；
  - 测试只放在 `#[cfg(test)] mod tests` 或 crate 的 `tests/` 目录里；
  - 有共享上下文的操作做成结构体方法；
  - tracing 宏用全限定写法；
  - Python 通过 `ruff check`。
- 用户要求四个子项目全部做完后再一起提交，所以各任务都不执行 `git commit`。

## Review Focus

1. 背包满、主手拿着可放置的方块时右键碎石：既不捡起，也不放下主手的方块，并显示背包已满提示。（任务 2，`full_bag_pickup_does_nothing`）
2. 手拿石子按 Shift+右键对着另一块碎石：捡起那一块，不放置。（任务 2，`shift_click_on_a_stone_picks_it_up`）
3. 碎石下面的方块被挖掉：碎石变成掉落物，不悬空。（任务 2，`stones_fall_with_their_ground`）
4. 远离水的沙漠里不出燧石；雪地上也有石子。（任务 3，`flint_only_by_water`、`rocks_on_every_dry_cover`）
5. 碎石不在水里，下方不悬空；它也不可被替换，流水和放置都不会让它无声消失。（任务 3 的 `no_stones_in_water_or_midair`，任务 1 的 `loose_stones_load`）

---

### Task 1：内容与 `loose` 行为

**Files:**
- Modify：`crates/voxel-block/src/behavior.rs`（`BehaviorFile.loose`、`BlockBehavior.loose`、`BlockRegistry::is_loose`）
- Modify：
  - `tools/texgen/misc.py`：新增 `rock()`、`flint()` 贴图；
  - `tools/texgen/models.py`：新增 `loose()` 生成两个方块模型，`write` 增加方块模型目录参数；
  - `tools/texgen/texgen.py`：把两张贴图接进 `"block"` 一组，并写出方块模型。
- Create：
  - `assets/content/data/horizon/block/{rock,flint}.json`
  - `assets/content/assets/horizon/blockstates/{rock,flint}.json`
  - `assets/content/assets/horizon/models/item/{rock,flint}.json`
- Generated：`models/block/{rock,flint}.json`、`textures/block/{rock,flint}.png`
- Modify：`lang/{en_us,zh_cn}.json`
- Test：`crates/voxel-assets/tests/load_content.rs`。同时更新第 68 行的方块数 33→35、第 118 行的贴图层数 96→98。

**Interfaces:**
- Produces：
  - `BehaviorFile { loose: bool, .. }`：`#[serde(default)]`，`#[builder(default)]`。
  - `BlockRegistry::is_loose(&self, id: BlockId) -> bool`：带 `#[must_use]`，写法同 `is_crafting_table`。

- [ ] **Step 1：写测试** `loose_stones_load`（`load_content.rs`），检查下面这些：
  - `rock` 和 `flint` 的方块物品存在，`max_stack_size` 是 64；
  - 默认状态 `is_loose` 为真，没有 `replaceable` 标签；
  - 物品的 `model.display.hand.scale` 等于 `Vec3::splat(0.35)`。
- [ ] **Step 2：确认失败。** `cargo test -p voxel-assets --test load_content loose`
- [ ] **Step 3：实现。**
  - **贴图**：都铺满整张 32×32。
    - 石子：灰色卵石面，色阶柔和，左上方高光；
    - 燧石：深灰到黑色，带浅色的贝壳状断口纹。
  - **模型**：
    - 石子是 3 块扁的小盒子，燧石是 2 片薄片；
    - 都贴着地面，`y` 从 0 开始，高度不超过 2.5；
    - 各块绕 Y 轴转 ±22.5° 或 0°；
    - 模型带 `"ambientocclusion": false`。
  - **物品模型**：父模型是 `horizon:block/<名字>`，只写 `display`：
    - `thirdperson_righthand`：`translation [0, 0.5, 0]`，`scale [0.35, 0.35, 0.35]`；
    - `ground`：`scale [1, 1, 1]`。
  - **方块状态**：只有一个变体 `""`。
  - 跑 `python3 tools/texgen/texgen.py` 和 `ruff check tools/texgen`。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-block -p voxel-assets`

### Task 2：拾取与 Shift 放置

**Files:**
- Modify：`crates/voxel-player/src/interaction/mod.rs`（`Clicks::sneaking`、`HeldBlock::pick_up`、`HeldBlock::placeable`、`Target::place_block`）
- Modify：`crates/voxel-player/src/inventory.rs`（`Inventory::room_for`）
- Modify：`crates/voxel-player/tests/common/mod.rs`：
  - 测试方块表加入 `rock` 和 `flint`，读取正式的数据文件，写法和 `torch` 一样；
  - 用生成地形的测试应用把 `config.loose` 设为 `None`。
- Test：`crates/voxel-player/tests/interaction.rs`

**Interfaces:**
- Consumes：任务 1 的 `BlockRegistry::is_loose`；副手栏里的 `Inventory::hand_slot`、`Inventory::held`、`Gestures::play(Gesture, Hand)`、`InventoryFull`。
- Produces：
  - `Clicks::sneaking(&self) -> bool`：左 Shift 或右 Shift 按住时为真。
  - `Inventory::room_for(&self, item: Item) -> bool`：一个 `item` 能否放进 `STORAGE`。用 `slots` 的副本试插一次来判断。
  - `HeldBlock::pick_up(&mut self, world: &mut VoxelWorld, cell: IVec3, kind: u16) -> bool`：
    - 背包放不下就返回 `false`；
    - 放得下就先移除方块，移除成功后再把物品放入背包；
    - 返回是否捡起。
  - `HeldBlock::placeable(&self, hand: Hand, can_set_stone: bool, registry: &BlockRegistry) -> Option<(Item, u16)>`：
    - `loose` 方块要求按住 Shift、射线命中方块的上表面，且该面能提供完整支撑。瞄准可替换植物时，普通方块仍按原有规则放置。

- [ ] **Step 1：写测试。** 场景：碎石放在实心地面的上一格，玩家站在旁边，低头对着它。
  - **拾取**：
    - `right_click_picks_up_a_stone`：空手对着 `rock` 右键。该格变成空气，背包里有 1 个石子，手势是 `(Interact, Main)`。
    - `pickup_beats_placing`：主手拿镐、副手拿火把，对着 `rock` 右键。石子被捡起，火把数量不变。
    - `full_bag_pickup_does_nothing`：0–35 格都塞满原木，主手拿原木，右键。石子还在，背包不变，周围没有放下原木。
    - `shift_click_on_a_stone_picks_it_up`：手拿 `flint`，按住 Shift 对着 `rock` 右键。石子被捡起，燧石数量不变。
  - **放置**：
    - `shift_right_click_places_a_stone_on_top`：手拿 2 个 `rock`，按住 Shift，对着地面顶面右键。上方那格出现 `rock`，手里剩 1 个。
    - `plain_right_click_does_not_place_stones`：同上但不按 Shift。什么都没放。
    - `stones_only_go_on_top_faces`：按住 Shift 对着一块石头方块的侧面右键。侧面外那一格的下方是实心方块，所以拦住它的只能是"必须对着顶面"这条规则。结果是什么都没放。
  - **打掉与支撑**：
    - `left_click_knocks_a_stone_loose`：左键点一下 `rock`。该格变成空气，跑 80 帧后背包里有 1 个石子。
    - `stones_fall_with_their_ground`：`rock` 放在一块泥土上，挖掉泥土后，石子那格变成空气，附近出现石子掉落物。
- [ ] **Step 2：确认失败。** `cargo test -p voxel-player --test interaction stone`
- [ ] **Step 3：实现。**
  - **拾取**：放在开关门分支之后。目标方块 `is_loose` 时调用 `held.pick_up`：
    - 成功就播放 `(Interact, Main)` 手势；
    - 失败就发 `InventoryFull`；
    - 无论成败都 `return`。
  - **放置**：把 `accepts_placement`（可替换判断）移到挑选手之前。挑选时用 `[Hand::Main, Hand::Off]` 依次调用 `held.placeable(...)`，取第一个返回 `Some` 的手。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-player`

### Task 3：世界生成

**Files:**
- Modify：`crates/voxel-worldgen/src/config.rs`（`LooseBlocks<T>`，`WorldgenConfig.loose`，概率校验）
- Modify：`crates/voxel-worldgen/src/ids.rs`（解析，并修改单元测试 `disabled_rules_do_not_enter_runtime_tables`，把 `loose` 设为 `None`）、`crates/voxel-worldgen/src/lib.rs`（导出）
- Create：`crates/voxel-worldgen/src/meadow/loose.rs`（`LooseTile`）
- Modify：
  - `crates/voxel-worldgen/src/meadow/habitat.rs`：`Footprint::marked` 和 `contains` 改成 `pub(super)`；
  - `crates/voxel-worldgen/src/meadow/mod.rs`：新增 `Meadow::scatter`；
  - `crates/voxel-worldgen/src/surface.rs`：标记候选格并调用。
- Modify：`assets/content/data/horizon/worldgen/settings.json`
- 其他读取 `settings.json` 的地方，把 `rock`、`flint` 补进方块名单：
  - `crates/voxel-world/tests/common/mod.rs`：测试方块表；
  - `crates/voxel-worldgen/benches/worldgen.rs`；
  - `crates/voxel-worldgen/tests/worldgen/common.rs`：`NAMES`。
- Modify：
  - `crates/voxel-worldgen/tests/worldgen/meadow.rs`：第 95 行的"裸地"配置同时把 `loose` 设为 `None`；
  - `crates/voxel-assets/tests/load_content.rs`：重新生成带植物的参考指纹（第 812 行附近）；不带植物的指纹在过滤时也排除 `is_loose` 方块。
- Create：`crates/voxel-worldgen/tests/worldgen/loose.rs`，并在 `main.rs` 里加 `mod loose`。

**Interfaces:**
- Produces：
  - `pub struct LooseBlocks<T = ResourceLocation> { pub rock: T, pub flint: T, pub rock_chance: f32, pub flint_chance: f32 }`：
    - 用 `Deserialize`、`deny_unknown_fields` 和 `TypedBuilder`；
    - `WorldgenConfig.loose: Option<LooseBlocks>` 写法同 `habitats`；
    - 运行时表里是 `ids.loose: Option<LooseBlocks<BlockId>>`；
    - 概率超出 `0..=1` 时报 `WorldgenError` 配置错误。
  - `Meadow::scatter(&mut self, cell: IVec3, stone: BlockId, keep: &[BlockId])`：
    - 该格已记录的植物在 `keep` 里时，什么都不做；
    - 否则去掉该格原有的记录，再记录 `stone`。
  - `LooseTile<'a> { g: &'a TerrainGenerator, blocks: &'a LooseBlocks<BlockId>, columns: &'a [Column; 1024], origin: IVec2 }`：
    - 用 `TypedBuilder`；
    - 方法 `populate(&self, ground: &Footprint, keep: &[BlockId], meadow: &mut Meadow)`；
    - 先放石子，再放燧石，燧石的 `keep` 不含石子，所以重叠时燧石顶替石子；
    - `keep` 传花和芦苇。

- [ ] **Step 1：写测试**（`loose.rs`，区域是以 `(-1134, -306)` 为中心的 256×256，种子用 `REFERENCE_SEED`；判断用 `World`、`g.surface_at` 和 `name_of`）：
  - `stones_are_seeded`：同一种子的两个生成器，区域内 `rock` 和 `flint` 的位置完全相同。
  - `rocks_on_every_dry_cover`：
    - 每块 `rock` 下方是 `grass`、`snowy_grass`、`sand` 或 `snow`；
    - 另外在一片有雪的区域里，能找到至少一块下方是 `snow` 或 `snowy_grass` 的石子。实现时先在雪线以上的高山扫描，选定一个坐标写进测试。
  - `rock_density`：只统计每列都是候选格（干燥，顶面属于上面四种）的 32×32 块，平均每块的石子数在 6 到 12 之间。
  - `flint_only_by_water`：
    - 区域内至少 1 块燧石；
    - 每块燧石所在列半径 `R` 内，有一列的水面高于该列地面。
    - `R` 先实测：取全部燧石到最近水面列的最大距离，向上取整再加 1。
  - `stones_stay_inside_their_cell`：每块碎石的 `x.rem_euclid(8)` 和 `z.rem_euclid(8)` 都在 `1..=6` 之内。
  - `no_stones_in_water_or_midair`：每块碎石那一格不是水，下方方块不是空气。
  - `no_loose_config_no_stones`：`loose` 设为 `None` 时，区域内没有碎石。
- [ ] **Step 2：确认失败。** `cargo test -p voxel-worldgen --test worldgen loose`
- [ ] **Step 3：实现。**
  - **候选格**：在 `surface.rs` 遍历各列时，`land.water` 为空、`top` 是四种之一的列，放进新的 `Footprint` `ground`。
  - **调用**：`HabitatTile::populate` 之后调用 `LooseTile::populate`，再执行 `exclude_surface_caves`。
  - **成簇**：每个 8×8 小格用 `ColumnHash::new(seed, cx, cz, SALT)`，石子盐值 `0x726f_636b`，燧石 `0x666c_696e`。令 `h` 为哈希值：
    - `unit() < chance` 时出一簇；
    - 簇中心偏移是 `(2 + h % 4, 2 + (h >> 8) % 4)`；
    - 块数是 `1 + (h >> 16) % 3`；
    - 中心之外的块依次取 `DIRS[(h >> 20) % 4]` 和 `DIRS[((h >> 20) + 1) % 4]`，其中 `DIRS` 是四个相邻方向。
    - 燧石的格子还要求该列 `land.shore`。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-worldgen`，以及 `cargo test -p voxel-assets -p voxel-world`。

### Task 4：截图验收与全量验证

**Files:**
- Modify：`crates/voxel-game/examples/avatar_preview/main.rs`
- 如有需要：`crates/voxel-game/examples/meadow/route.rs`。它会检查固定参考点上的方块；如果碎石正好落在参考点上，就改参考点或允许碎石。

**Interfaces:**
- Consumes：任务 1–3 的全部内容。
- Produces：
  - `Stage` 增加 `rock: Item` 和 `flint: Item`，在 `Stage::build` 里查好，查不到就报错退出。
  - `Stage::build` 在 `PickUp` 镜头的起点前方一格的平台上放一块 `rock`。
  - 新增 `Act` 变体：
    - `PickUp`：低头（`pitch -0.9`），在 `LEAD` 帧右键，在 `LEAD + 5` 帧截图；
    - `Flint`：快捷栏下标 4 放 8 个燧石并选中它，副手放 8 个燧石；
    - `OpenBag`：快捷栏下标 4 放燧石、下标 5 放石子、副手放燧石，然后打开背包。
  - 每个镜头第 0 帧清空快捷栏下标 4、5 和副手，所以其他镜头画面不变；`PickUp` 捡起的石子会落在下标 4。

- [ ] **Step 1：实现镜头** `fp-pickup-rock`（`PickUp`）、`fp-flint-both`（`Flint`）、`inventory-stones`（`OpenBag`，放最后），在隔离的 KWin 会话里用 `--fov=60` 运行。
  - 另外运行 `cargo run --release -p voxel-game --example meadow -- <目录> --shots`，确认退出码为 0，并在截图里能看到石子和燧石。
- [ ] **Step 2：全量验证。** 以下全部通过：
  - `cargo test --workspace --no-fail-fast`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo fmt --all --check`
  - `ruff check .`
  - `pre-commit run --all-files`
  - `avatar` 和 `avatar_preview` 两个示例退出码都为 0
- [ ] **Step 3：交付截图**给用户确认；不提交。
