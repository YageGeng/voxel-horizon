# 副手栏实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 加入 MC 式副手格：背包第 37 格，按 F 互换，随存档保存，物品显示在人物左手上；右键时主手无可用动作就由左手放置副手物品。

**Architecture:**
- **存储**：副手是 `Inventory.slots` 的第 36 号格。拾取和退回物品只往 `0..STORAGE_END` 放；菜单、拖拽和存档沿用现有机制。
- **持物**：握点改成 `HandGrip(Hand)`，左手挂在已有的 `ItemAnchorL` 上，显示变换是主手变换的镜像。
- **动画**：左手动作由生成器镜像右手动作得到；上半身动作改成按固定优先级排列，每个身体分组依次分配权重。

**Tech Stack:** Rust、Bevy 0.20.1、Python 3（texgen，须通过 `ruff check`）。

**Spec:** [2026-12-07-offhand-slot-design.md](../specs/2026-12-07-offhand-slot-design.md)

## Global Constraints

- `Inventory::OFFHAND = 36`，`Inventory::STORAGE_END = 36`，`Inventory::SLOTS = STORAGE_END + 1 = 37`；快捷栏仍是 `0..HOTBAR`（9 格）。
- 自动放入只用 `0..STORAGE_END`，包括拾取、`collect_one` 和 `return_loose`；副手只由玩家手动放入。
- 只有背包界面显示副手格；HUD 上副手为空时不显示副手格；HUD 副手格隐藏时快捷栏仍然居中。
- 翻译键 `menu.offhand`：英文 "Off hand"，中文"副手"。
- 右键顺序：方块交互 → 主手 → 副手。主手拿着可放置的方块时就用主手，即使这次放置失败，也不转给副手。挖掘和投掷只用主手。
- F 键：
  - 游戏中，选中格和副手互换；背包界面里，悬停格和副手互换；
  - 箱子、熔炉、工作台界面里不做任何事；拖着物品时不做任何事；
  - 两边是同种物品时只交换、不合并。
- 左手镜像：平移 `x` 取反；旋转四元数取 `(x, -y, -z, w)`；缩放不变。生成器里关节左右互换（`…R` ↔ `…L`，`ItemAnchor` ↔ `ItemAnchorL`），所有关节的 `rotationY`、`rotationZ` 和 `offsetX` 取反，镜像两次回到原样。
- 左手动作代码：`helditemready_l`、`holdblock_l`、`placeblock_l`。
- 动作优先级按角色固定：0 主手挥动或主手手势，1 副手手势，2 主手持握，3 副手持握。淡出中的动作保留原来的优先级。
- 项目规则（AGENTS.md）：
  - 新函数要有英文函数级注释；
  - 超过 3 个字段的结构体用 `typed-builder`；
  - 测试只放在 `#[cfg(test)] mod tests` 或 crate 的 `tests/` 目录里；
  - tracing 宏用全限定写法；
  - 有共享上下文的函数做成结构体方法；
  - Python 须通过 `ruff check`。
- 未经用户同意不执行 `git commit`。提交前运行 `pre-commit run --all-files`，提交信息按 `.gitmessage`。

## Review Focus

1. 背包满了、副手里正好拿着同一种可堆叠物品，这时捡起该物品：副手不应变多，物品留在地上。（任务 1）
2. 背包满了、拖着物品关闭菜单：物品被扔出，而不是进入副手。（任务 1，现有测试 `closing_with_a_full_bag_throws_the_carried_stack` 必须继续通过）
3. 主手拿着可放置的方块、但这次放置失败（会卡住玩家），副手拿着火把：右键不应放下火把。（任务 4）
4. 挥镐结束时：手臂在 150 毫秒内从挥动平滑过渡到持握，不跳变。（任务 6）
5. 副手物品被放完（数量归零）：左手模型消失，HUD 副手格隐藏。（任务 3、任务 5）

---

### Task 1：存储、拾取与退回

**Files:**
- Modify：`crates/voxel-inventory/src/container/pickup.rs`
- Modify：`crates/voxel-world/src/drops/mod.rs`（`DroppedItem::collect_into`）以及它在 `crates/voxel-world/tests/drops.rs:463,618` 的调用
- Modify：`crates/voxel-player/src/inventory.rs`（常量、拾取、`collect_one`）
- Modify：`crates/voxel-player/src/menu/mod.rs:292`（`InventoryMenu::return_loose`）
- Modify：`crates/voxel-player/src/menu/layout.rs`（主存储段的 `HOTBAR..SLOTS` 改为 `HOTBAR..STORAGE_END`）
- Test：
  - `crates/voxel-inventory/tests/containers.rs`
  - `crates/voxel-player/tests/inventory.rs`、`tests/save.rs`
  - 更新 `tests/common/mod.rs:554`、`tests/interaction.rs:414,465,497` 中把 `SLOTS` 当主存储末尾的地方
  - `tests/inventory_input/main.rs:139` 保持用 `SLOTS`

**Interfaces:**
- Produces：
  - `Container::insert_within(&mut self, cells: std::ops::Range<usize>, stack: ItemStack) -> u8`：`insert` 改为调用 `insert_within(0..N, stack)`。
  - `DroppedItem::collect_into<const N: usize>(&mut self, bag: &mut Container<N>, cells: Range<usize>) -> u8`。
  - `Inventory::{OFFHAND, STORAGE_END}`；`Inventory::collect_one` 改为调用 `slots.insert_within(0..STORAGE_END, …)`。

- [ ] **Step 1：写测试。**
  - `insert_within_leaves_other_cells_alone`（containers.rs）：`Container<3>` 的第 2 格放着 5 个 A，`insert_within(0..2, 3×A)` 返回 0；第 2 格仍是 5 个，3 个 A 落在第 0 格。
  - `pickup_skips_the_offhand`（inventory.rs）：副手放 1 个石头，0–35 格全部塞满其他物品；玩家旁边掉一个石头，跑若干帧后，掉落物仍在，副手仍是 1 个。
  - `offhand_survives_a_save`（save.rs）：副手放火把，存档再读档，第 36 格仍是火把。
  - 回归测试，改动前就会通过：`old_saves_load_an_empty_offhand`，读一个没有第 36 格的玩家存档，副手为空。
- [ ] **Step 2：确认新测试失败。** `cargo test -p voxel-inventory --test containers insert_within`、`cargo test -p voxel-player --test inventory --test save`
- [ ] **Step 3：实现。** 用 `rg "collect_into\(|Inventory::SLOTS|\.insert\("` 找全调用点，表示主存储的改用 `STORAGE_END`。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-inventory -p voxel-world -p voxel-player`，其中 `closing_with_a_full_bag_throws_the_carried_stack` 也要通过。

### Task 2：菜单、F 键互换与翻译

**Files:**
- Modify：`crates/voxel-player/src/menu/layout.rs`（`INVENTORY` 段顺序和路线，以及 `offhand()`）
- Modify：`crates/voxel-player/src/hud/mod.rs`（`InventoryHud::panel`）
- Modify：`crates/voxel-player/src/menu/input.rs`（`InputWindow::dispatch` 的 `Key` 分支）
- Modify：`assets/content/assets/horizon/lang/{en_us,zh_cn}.json`
- Test：`crates/voxel-player/tests/inventory_input/*.rs`

**Interfaces:**
- Consumes：Task 1 的 `Inventory::{OFFHAND, STORAGE_END}`。
- Produces：
  - `MenuLayout::INVENTORY` 的段顺序改为 `[结果, 网格, 副手, 主存储, 快捷栏]`，各段的路线和标题如下：

    | 段 | 内容 | Shift 移动路线 | 标题 |
    |---|---|---|---|
    | 0 | 结果 | `from_end(4)`、`from_end(3)` | `Some("menu.crafting")` |
    | 1 | 网格 | `from_start(3)`、`from_start(4)` | `None` |
    | 2 | 副手 | `from_start(3)`、`from_start(4)` | `None` |
    | 3 | 主存储 | `from_start(4)` | `None` |
    | 4 | 快捷栏 | `from_start(3)` | `Some("menu.hotbar")` |

    副手段是 `container: PLAYER`、`cells: OFFHAND..OFFHAND+1`、`kind: Slots(Any)`。没有任何路线指向段 2，所以其他格子 Shift 点击不会进副手。
  - `MenuLayout::offhand(&self) -> Option<MenuSlot>`：返回 `cells == OFFHAND..OFFHAND+1` 的那一段，没有就返回 `None`。只有 `INVENTORY` 有这一段。
  - `InventoryHud::panel`：`Result` 分支先把副手格画在这一行的最左边，悬停提示用 `menu.offhand`；主循环跳过副手段。
  - F 键在 `dispatch` 的 `InventoryEvent::Key` 分支里处理：
    - 游戏中且光标锁定，取 `layout.hotbar(selection)`；否则取 `batch.hovered(panel)`；
    - 再对 `layout.offhand()` 调 `storage.act(|menu| menu.swap(slot, offhand))`；
    - `offhand()` 为 `None`，也就是在箱子、熔炉、工作台界面时，不做任何事。
    - 游戏中的布局会回退到 `INVENTORY`，所以游戏中按 F 也走这条路径。

- [ ] **Step 1：写测试：**
  - `f_swaps_selected_and_offhand`：游戏中选中第 0 格（镐），副手是火把；按 F 后两者对调，再按一次恢复原样。
  - `f_in_menu_swaps_hovered_with_offhand`：背包界面悬停第 12 格（石头），按 F 后石头到了副手。
  - `f_while_carrying_does_nothing`：拖着一叠物品时按 F，所有格子和拖着的物品都不变。
  - `f_in_chest_does_nothing`：打开箱子，悬停一格后按 F，什么都不变。
  - `f_swaps_same_items_without_merging`：选中格 3 个石头、副手 5 个石头，按 F 后变成选中格 5 个、副手 3 个。
  - `shift_click_offhand_goes_to_storage`：副手 Shift+点击，物品出现在 9–35 格；快捷栏某格 Shift+点击，物品不会进副手。
  - 回归测试：`q_throws_only_the_main_hand`，主手选中格为空、副手有火把时按 Q，副手仍有火把，地上没有掉落物。
  - `inventory_panel_shows_offhand_cell`：背包面板里 `panel_index()` 不为空的格子正好 `Inventory::SLOTS`（37）个，其中一个是 `Some(Inventory::OFFHAND)`。
- [ ] **Step 2：确认新测试失败。** `cargo test -p voxel-player --test inventory_input`
- [ ] **Step 3：实现**，并加上翻译键。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-player`

### Task 3：HUD 副手格

**Files:**
- Modify：`crates/voxel-player/src/hud/mod.rs`（快捷栏节点）、`crates/voxel-player/src/hud/slot.rs`（名字）
- Test：按 `crates/voxel-player/tests/` 里现有 HUD 测试的写法新增

**Interfaces:**
- Produces：副手格作为快捷栏玻璃条的子节点，用 `PositionType::Absolute` 贴在快捷栏左侧，带 `Name::new("Off hand slot")`。内容是 `InventorySlot::spawn(commands, Slot::Player(Inventory::OFFHAND), None)`。系统 `OffhandSlot::follow`（`OffhandSlot` 是标记组件）在 `Inventory` 变化时，根据副手是否为空切换 `Visibility::Hidden` 或 `Inherited`。

- [ ] **Step 1：写测试** `offhand_hud_follows_the_offhand`：按 `Name` "Off hand slot" 查找。副手为空时隐藏；放入火把后显示；火把被取走后再次隐藏。另断言 HUD 快捷栏玻璃条的布局宽度不受副手格影响。
- [ ] **Step 2：确认失败。**
- [ ] **Step 3：实现。**
- [ ] **Step 4：确认通过。** `cargo test -p voxel-player`

### Task 4：右键的副手使用与手别手势

**Files:**
- Modify：`crates/voxel-player/src/interaction/mod.rs`（`HeldBlock`、`place_block`）
- Modify：`crates/voxel-player/src/avatar/motion.rs`（`HandGesture`、`Gestures`）
- Modify：`crates/voxel-player/src/avatar/mod.rs`、`crates/voxel-player/src/lib.rs`（导出 `Hand`）
- Test：`crates/voxel-player/tests/interaction.rs`、`motion.rs` 的 `mod tests`

**Interfaces:**
- Produces：
  - `pub enum Hand { Main, Off }`（`Clone, Copy, Debug, Eq, PartialEq`），在 `crate::avatar` 中定义并从 crate 根导出。
  - `HeldBlock::block(&self, hand: Hand) -> Option<(Item, u16)>`：`Main` 读选中格，`Off` 读 `OFFHAND`。
  - `place_block` 先试 `Hand::Main`，主手没有可放置的方块时再试 `Hand::Off`。放置成功后，从那只手对应的格子扣一个。
  - `HandGesture(Option<(Gesture, Hand, Duration)>)`；`HandGesture::phase(&self, now) -> Option<(Gesture, Hand, f32)>`；`Gestures::play(&mut self, kind: Gesture, hand: Hand)`。方块交互一律用 `Hand::Main`。

- [ ] **Step 1：写测试**（`tests/interaction.rs`）：
  - `offhand_torch_places_when_main_hand_has_a_tool`：主手拿镐、副手拿 2 个火把，对着地面右键，放下火把，副手剩 1 个，手势是 `(Place, Off)`。
  - `main_hand_block_wins_over_offhand`：主手拿石头、副手拿火把，右键放下的是石头，手势是 `(Place, Main)`。
  - `failed_main_placement_does_not_fall_back`：主手拿石头、副手拿火把，对着会卡住玩家的位置右键，什么都没放，副手数量不变。
  - 回归测试：`chest_opens_regardless_of_hands`，对着箱子右键，箱子打开，两只手的物品都不变。
  - `motion.rs` 里：`gesture_phase_expires` 改为带上 `Hand`。
- [ ] **Step 2：确认新测试失败。** `cargo test -p voxel-player --test interaction`
- [ ] **Step 3：实现。**
- [ ] **Step 4：确认通过。** `cargo test -p voxel-player`

### Task 5：左手持物显示

**Files:**
- Modify：`crates/voxel-block/src/item.rs`（`DisplayTransform::mirrored`）
- Modify：`crates/voxel-player/src/avatar/{mod,rig,held}.rs`
- Test：`crates/voxel-block/src/item.rs` 的 `mod tests`、`crates/voxel-player/tests/held.rs`、`avatar/rig.rs` 的 `mod tests`

**Interfaces:**
- Consumes：Task 4 的 `Hand`。
- Produces：
  - `DisplayTransform::mirrored(self) -> Self`：按全局约束镜像。
  - `#[derive(Component)] pub struct HandGrip(pub Hand)` 取代 `RightHandGrip`（需要 `Transform` 和 `Visibility`）；`rig.rs` 在 `ItemAnchor` 上插 `HandGrip(Hand::Main)`，在 `ItemAnchorL` 上插 `HandGrip(Hand::Off)`。
  - `HeldModel::follow`：每个握点按手别取物品，`Main` 取选中格、`Off` 取 `OFFHAND`；`Off` 使用 `display.hand.mirrored().pose()`。运行条件改为 `any_match_filter::<Added<HandGrip>>`。

- [ ] **Step 1：写测试：**
  - `mirrored_flips_across_the_body`：`DisplayTransform { translation: (1,2,3), rotation: Quat::from_rotation_y(0.5), .. }.mirrored()` 的平移为 `(-1,2,3)`，旋转与 `Quat::from_rotation_y(-0.5)` 的夹角小于 1e-6；镜像两次回到原值。
  - `held.rs`：
    - `each_hand_shows_its_item`：两个握点 `HandGrip(Main)` 和 `HandGrip(Off)`，主手镐、副手火把，各自只挂对应的物品；副手的 `Transform` 等于 `display().hand.mirrored().pose()`。
    - `emptied_offhand_drops_its_model`：副手火把被取走后，左手握点下没有 `HeldModel`。
  - `rig.rs`：`ItemAnchorL` 关节带 `HandGrip(Hand::Off)`。
- [ ] **Step 2：确认失败。** `cargo test -p voxel-block mirrored`、`cargo test -p voxel-player --test held`
- [ ] **Step 3：实现。** 把 `RightHandGrip` 的所有引用都改为 `HandGrip`，包括导出、测试和示例。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-block -p voxel-player`

### Task 6：左手动作与按优先级的动作层

**Files:**
- Modify：`tools/texgen/poses.py`（`mirror(pose)` 和三个 `_l` 动作）
- Modify：`crates/voxel-player/src/avatar/state.rs`、`crates/voxel-player/src/avatar/playback.rs`
- Test：`state.rs`、`playback.rs`、`clip.rs` 的 `mod tests`

**Interfaces:**
- Consumes：Task 4 的 `Hand` 和带手别的手势；Task 5 的 `ItemAnchorL`。
- Produces：
  - `poses.mirror(pose: dict) -> dict`：按全局约束镜像，模块末尾加自检 `mirror(mirror(p)) == p`。`animations()` 新增三个 `_l` 动作，帧数和结束方式与对应的右手动作相同。
  - `AvatarInputs` 的 `held` 改名 `main_held`，新增 `off_held: HeldPose`；`gesture: Option<(Gesture, Hand, f32)>`。
  - `pub(super) type Action = (&'static str, Option<f32>)`。`AvatarState.actions: [Option<Action>; 4]` 取代 `action`，下标就是优先级，因此仍可 `Copy`：
    - 0：主手挥动或主手手势；
    - 1：副手手势（`placeblock_l`）；
    - 2：主手持握（`HeldPose::carry`）；
    - 3：副手持握（`helditemready_l` 或 `holdblock_l`）。
  - 两只手各用一个 `HeldCache`（`PlaybackInput` 里放 `main_held`、`off_held` 两个 `Local`）。
  - `LayerBlend` 的动作层每项记为 `(code, rank, weight)`，其中 `rank` 就是 `actions` 的下标；淡出时保留 `rank`。`weights` 对每个身体分组：按 `rank` 升序，剩余权重从 1 开始，每个覆盖该组的动作拿走 `weight × 剩余`，最后的剩余给移动动作。

- [ ] **Step 1：写测试：**
  - `state.rs`：
    - `offhand_carry_follows_main_actions`：主手镐、副手火把（`Item`），不挥动时 `actions == [None, None, Some(("helditemready", None)), Some(("holdblock_l", None))]`；挥动时 `actions[0] == Some(("pickaxe", Some(p)))`。
    - `offhand_place_uses_the_left_arm`：手势 `(Place, Off, 0.3)` 时，`actions[1] == Some(("placeblock_l", Some(0.3)))`。
  - `playback.rs`：
    - `swing_takes_the_left_arm_before_the_offhand_carry`：镐的挥动和副手持握都覆盖 `ArmL`，两者都满权重时，`ArmL` 组挥动的权重是 1，持握是 0。
    - `offhand_carry_holds_the_left_arm_between_swings`：不挥动时，`ArmL` 组持握的权重是 1，移动动作是 0。
    - `swing_end_fades_into_the_carry`：挥动满权重后不再挥动，推进半个 `FADE`，`ArmL` 组挥动和持握的权重都在 0.5 ± 0.05 之间。
  - `clip.rs`：
    - 辅助函数 `hand()` 加关节名参数，原调用传 `"ItemAnchor"`；`every_animation_exists` 的预期集合补上三个 `_l` 动作。
    - `left_actions_mirror_the_right`：`helditemready_l` 在第 0 帧的 `ItemAnchorL` 位置，等于 `helditemready` 的 `ItemAnchor` 位置把 X 取反（误差 < 1e-4 米）。
    - `left_carry_is_seen_from_the_eyes`：沿用 `tool_heads_are_seen_from_the_eyes` 的算法，`helditemready_l` 的工具头在视野内，且 `x < 0`。
- [ ] **Step 2：确认失败。** `python3 tools/texgen/texgen.py && cargo test -p voxel-player --lib`
- [ ] **Step 3：实现**，并跑 `ruff check tools/texgen`。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-player`、`ruff check .`

### Task 7：预览截图与交付

**Files:**
- Modify：`crates/voxel-game/examples/avatar_preview/main.rs`

**Interfaces:**
- Consumes：前面所有任务的结果。
- Produces：
  - 新增 `Act` 变体：`Offhand(slot)`，站立，主手拿 `slot`、副手拿火把；`SwingOffhand(slot)`，挥动，副手拿火把；`PlaceOff`，主手拿镐，右键由副手放置火把；`OpenInventory`，打开背包界面。
  - 每个镜头第 0 帧先清空副手，只有上面这些副手镜头才放入火把，所以现有 19 个镜头的画面不变。
  - 新增镜头：
    - `tp-offhand-front`、`tp-offhand-swing`：第三人称，检查挥镐时左手的火把会不会穿进镐柄；
    - `fp-offhand`、`fp-offhand-place`：第一人称平视与左手放置；
    - `inventory-offhand`：背包界面；
    - `hud-offhand`：游戏画面里的 HUD 副手格。

- [ ] **Step 1：实现镜头**，在隔离的 KWin 会话里用 `--fov=60` 运行，所有 PNG 写出、退出码为 0。
- [ ] **Step 2：全量验证。** 以下全部通过：
  - `cargo test --workspace --no-fail-fast`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo fmt --all --check`
  - `ruff check .`
  - `pre-commit run --all-files`
  - `avatar` 示例退出码为 0
- [ ] **Step 3：交付截图**给用户确认；提交须经用户同意。
