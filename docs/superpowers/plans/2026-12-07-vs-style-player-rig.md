# 复古物语式人物骨骼与关键帧动画实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用一套由 texgen 生成的形状 JSON 和关键帧动作取代手写姿态，让第一、第三人称共用同一骨骼和动作，并交付预览截图。

**Architecture:**
- `tools/texgen` 生成两份文件：`assets/shapes/player.shape.json`（元素树 + 动作）和 `assets/textures/player.png`。
- `voxel-player` 的 avatar 模块用一个 Bevy `AssetLoader` 读取形状，做三件事：
  - 每个元素生成一个关节实体，网格挂在关节的子实体上；
  - 每个动作转成 `AnimationClip`，按身体分组挂进 `AnimationGraph`，分移动层和动作层混合；
  - 动画之后叠加视线俯仰。
- 第一人称只是同一骨骼换播 `-fp` 动作，并隐藏手臂以外的网格。

**Tech Stack:** Rust、Bevy 0.20.1（`bevy_animation`：`AnimationClip`、`AnimationGraph`、`AnimationPlayer`、`AnimationTargetId`、`AnimatedBy`、`UnevenSampleAutoCurve`）、serde_json、Python 3 标准库（texgen）。

**Spec:** [2026-12-07-vs-style-player-rig-design.md](../specs/2026-12-07-vs-style-player-rig-design.md)

## Global Constraints

- 不读取、不复制 `/opt/vintagestory` 下的任何文件。所有尺寸、关键帧和像素都由 texgen 中的原创表生成；生成的 PNG 和 JSON 不手改。
- 形状单位为 1/16 m，全身高 28.8 单位，眼睛 25.92 单位（`Player::EYE_HEIGHT` = 1.62 m）。
- 朝向：模型朝向 -Z，角色的右侧是 +X。顶层元素的坐标系以 (8, 0, 8) 为脚底中心。
- 嵌套约定（同 VS/Blockbench）：子元素的 `from`、`to`、`rotationOrigin` 都以父元素的 `from` 为原点。
- 旋转：静止旋转和关键帧增量都按度数存储，换算为 `Quat::from_euler(EulerRot::XYZ, x, y, z)`。关键帧最终姿态为 `rest_rotation * delta`，位移为 `rest_translation + offset / 16`。
- 贴图每单位 2 像素。`faces.*.uv` 是 `[u1, v1, u2, v2]`，单位为 `player.png` 的像素，只支持 `rotation: 0`。图集 128×128，放不下时改为 128×256。
- 关节名（精确拼写）：
  `root, LowerTorso, UpperTorso, Neck, Head, UpperArmR, LowerArmR, ItemAnchor, UpperArmL, LowerArmL, ItemAnchorL, UpperLegR, LowerLegR, UpperLegL, LowerLegL`。
  衣物和头发是这些关节下的子元素，名字全局唯一，比如 `Shirt`、`SleeveR`、`BootL`、`HairTop`。
- 身体分组 `BodyGroup`：
  - `Legs`：`LowerTorso` 本身，加上两条腿的子树；
  - `Torso`：`UpperTorso`、`Neck`、`Head`，以及它们下面除手臂以外的子元素；
  - `ArmR`：`UpperArmR` 子树；
  - `ArmL`：`UpperArmL` 子树；
  - `root` 不属于任何组，不进动画。
- 动作代码（精确拼写），每个都有对应的 `<code>-fp`：
  `idle, walk, sprint, jump, fall, land, swim, swimidle, pickaxe, axechop, shoveldig, breakhand, helditemready, holdblock, placeblock, interact`。
- 项目规则：
  - 新函数要有英文函数级注释；
  - 超过 3 个字段的结构体用 `typed-builder`；
  - 用 `Arc::clone(&x)`；
  - 日志写成 `tracing::info!("…{}", x)` 的形式；
  - 测试只放在 `#[cfg(test)] mod tests` 或 crate 的 `tests/` 目录里；
  - 模块有子文件时改用 `name/mod.rs`；
  - 有共享上下文的函数，做成持有该上下文的结构体的方法。
- 未经用户同意不执行 `git commit`。提交前运行 `pre-commit run --all-files`，提交信息按 `.gitmessage` 写。

## Review Focus

1. 挥动途中连按 F5：手持物品要换用另一套显示变换，不能消失或重复。（任务 4 `held.rs` 测试）
2. 第一人称垂直抬头或低头（俯仰 ±π/2）：手臂留在画面里，变换不出现 NaN。（任务 6 叠加测试）
3. 第一人称下按 F4 进入旁观模式：全身可见。（任务 6 可见性测试）
4. 退出世界再进入：骨骼只挂一次，没有重复的关节或动画图。（任务 4 生成测试）
5. 传送或速度暴涨：播放速度限制在 0.5–1.5；浅水里涉水着地时选 `walk`，不选 `swim`。（任务 5 选择测试）

---

### Task 1：texgen 生成形状与皮肤

**Files:**
- Modify（重写）：`tools/texgen/avatar.py`
- Create：`tools/texgen/poses.py`
- Modify：`tools/texgen/texgen.py`
- 输出：`assets/shapes/player.shape.json`、`assets/textures/player.png`

**Interfaces:**
- Produces：
  - `avatar.ELEMENTS`：有序表，每项为 `(name, parent, from, to, origin, rest_rotation_deg, uv_origin, paint)`；
  - `avatar.shape() -> dict`：顶层元素树，含 `textureWidth/Height`、`textures`、`elements`；
  - `avatar.player() -> Image`；
  - `poses.animations() -> list[dict]`，本任务只放占位的 `idle` 和 `idle-fp`，各两帧，增量为零。

- [ ] **Step 1：写自检。** 新的 `avatar.check_layout()` 不再解析 Rust 源码，改为断言以下几点，并在 `player()` 和 `shape()` 开头调用：
  - 每个盒子的展开图都在图集内，且互不重叠；
  - 每个面的 UV 都落在 `paint` 画过的像素内；
  - 名字唯一，全局约束里的 15 个关节都在，父子关系与该表一致；
  - 静止站立时最高点在 28.8 ± 0.2，`Head` 的眼线在 25.92 ± 0.3。
- [ ] **Step 2：运行确认失败。** `python3 tools/texgen/texgen.py` 在表还没填时断言失败。
- [ ] **Step 3：填写 `ELEMENTS` 和绘制函数。**
  - 尺寸用规格「形状与骨骼」一节的数值；
  - 躯干两节静止时各带约 ±3° 的倾斜；
  - 装束和画法沿用旧 `avatar.py` 的配色和布纹函数（`cloth`、`strand` 等），按新盒子重画；
  - `texgen.main()` 额外写出 `assets/shapes/player.shape.json`（`json.dump(indent=1)`，键序固定，保证确定性）。
- [ ] **Step 4：运行两次确认通过且确定。** `python3 tools/texgen/texgen.py && git status --short assets/` 显示 `player.png` 和 `player.shape.json` 有变化；再运行一次后，`git diff --stat` 与第一次相同。

### Task 2：Rust 形状资产与网格

**Files:**
- Create：`crates/voxel-player/src/avatar/shape/mod.rs`（schema、`PlayerShape`、`ShapeLoader`）
- Create：`crates/voxel-player/src/avatar/shape/mesh.rs`（由 `skin.rs` 的盒子网格代码改写）
- Modify：`crates/voxel-player/Cargo.toml`，把 `serde_json = { workspace = true }` 加入 `[dependencies]` 的 Serialization 组

**Interfaces:**
- Produces：
  - Schema：`ShapeFile { texture_width, texture_height, elements: Vec<ElementFile>, animations: Vec<AnimationFile> }`；
  - `ElementFile { name, from: [f32;3], to, rotation_origin, rotation_x/y/z, faces: BTreeMap<Face, FaceFile>, children }`；
  - `AnimationFile { code, quantity_frames, on_animation_end: AnimationEnd, keyframes: Vec<KeyframeFile> }`；
  - `KeyframeFile { frame, elements: BTreeMap<String, ElementFrameFile> }`；
  - `ElementFrameFile { rotation_x/y/z: Option<f32>, offset_x/y/z: Option<f32> }`；
  - `enum AnimationEnd { Repeat, Hold, Stop }`。
  - 以上字段都用 `#[serde(rename_all = "camelCase")]`；超过 3 个字段的结构体用 `TypedBuilder`。
  - `ElementFile::rest(&self, parent: Option<&ElementFile>) -> Transform`：平移为 `(parent.from - parent.rotation_origin + self.rotation_origin) / 16`，顶层元素为 `(self.rotation_origin - (8,0,8)) / 16`；旋转按全局约束。
  - `ElementFile::mesh(&self, texture: Vec2) -> Option<Mesh>`：顶点相对 `rotation_origin`，单位为米；UV 除以图集尺寸；没有面时返回 `None`。
  - `#[derive(Asset, TypePath)] PlayerShape(pub ShapeFile)`，由 `ShapeLoader` 解析。扩展名为 `shape.json`，因为 `json` 已被 `voxel-assets` 的 `TextLoader` 占用；用 `asset_server.load("shapes/player.shape.json")` 加载。

- [ ] **Step 1：写失败测试**（`shape/mod.rs` 中的 `mod tests`）：
  - `generated_shape_parses`：`include_str!("../../../../../assets/shapes/player.shape.json")` 能解析；15 个关节都在，名字唯一。
  - `rest_places_children_relative_to_parent_from`：手写一个两层元素（父 `from=[6,15,5]`、`origin=[8,15,8]`，子 `origin=[2,5,3]`），断言子元素平移为 `([6,15,5]-[8,15,8]+[2,5,3])/16`。
  - `standing_shape_spans_feet_to_crown`：按 `rest` 累乘出世界坐标，最低顶点 y≈0（±0.01），最高顶点 y≈1.8（±0.0125）。
- [ ] **Step 2：确认失败。** `cargo test -p voxel-player shape::` 报未定义。
- [ ] **Step 3：实现 schema、`rest`、`mesh` 和 `ShapeLoader`**，在 `AvatarPlugin` 中 `init_asset::<PlayerShape>().register_asset_loader(ShapeLoader)`。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-player shape::` 全部 PASS。

### Task 3：动作转换与身体分组

**Files:**
- Create：`crates/voxel-player/src/avatar/clip.rs`

**Interfaces:**
- Consumes：Task 2 的 `ShapeFile`、`ElementFile::rest`。
- Produces：
  - `enum BodyGroup { Legs, Torso, ArmR, ArmL }`，带 `const ALL: [Self; 4]` 和 `fn index(self) -> u32`（掩码组号 0–3）。
  - `struct JointTable`，由 `impl From<&ShapeFile> for JointTable` 构建。每个元素记录 `name`、`path: Vec<Name>`（从 `root` 起）、`target: AnimationTargetId`（`AnimationTargetId::from_names(path)`）、`group: Option<BodyGroup>`、`rest: Transform`。
  - `JointTable::tracks(&self, animation: &AnimationFile) -> ClipTracks`。
  - `ClipTracks { duration: f32, groups: u32, tracks: Vec<JointTrack> }`。
  - `JointTrack { target, rotation: UnevenSampleAutoCurve<Quat>, translation: UnevenSampleAutoCurve<Vec3> }`。
  - `impl From<ClipTracks> for AnimationClip`，用 `AnimatableCurve::new(animated_field!(Transform::rotation), …)` 和对应的 translation 曲线。

转换规则（签名之外需要定死的部分）：
- 时间为 `frame / 30` 秒，`duration = quantity_frames / 30`。
- 只在提到某关节的关键帧之间为它插值。首帧之前取第一个提到它的值；末帧之后到 `duration` 取最后一个值。只有一个样本时补成两个相同样本。
- `groups`：动作中至少有一个关键帧提到的关节所属组，按 `1 << group.index()` 位或。动作在这些组内的所有关节都生成轨道，没提到的关节取静止姿态常量。这样每个被播放的组每帧都会被重置，叠加俯仰不会累积。

- [ ] **Step 1：写失败测试**（`clip.rs` 的 `mod tests`，用手写的小形状）：
  - `keyframe_samples_equal_rest_times_delta`：关键帧 0 处 `rotationX: 90`，采样 t=0 的旋转与 `rest * Quat::from_rotation_x(FRAC_PI_2)` 的夹角小于 1e-4。
  - `midpoint_is_slerp`：第 0 帧 0°、第 10 帧 90°，t=5/30 时的夹角为 45° ± 0.1°。
  - `unmentioned_joints_hold_rest_within_touched_groups`：只提到 `LowerArmR` 的动作，`groups == 1 << BodyGroup::ArmR.index()`；`UpperArmR` 的轨道恒等于其静止姿态；`Head` 没有轨道。
  - `groups_follow_ancestry`：`SleeveR` 属于 `ArmR`，`HairTop` 属于 `Torso`，`LowerLegL` 属于 `Legs`，`root` 为 `None`。
- [ ] **Step 2：确认失败。** `cargo test -p voxel-player clip::`
- [ ] **Step 3：实现。**
- [ ] **Step 4：确认通过。** `cargo test -p voxel-player clip::`

### Task 4：生成骨骼、动画图与单一握点

**Files:**
- Modify（重写）：`crates/voxel-player/src/avatar/rig.rs`、`crates/voxel-player/src/avatar/mod.rs`、`crates/voxel-player/src/avatar/held.rs`
- Delete：`crates/voxel-player/src/avatar/pose.rs`、`crates/voxel-player/src/avatar/skin.rs`
- Modify：`crates/voxel-player/src/lib.rs` 的导出；`crates/voxel-player/tests/held.rs`
- 修复引用：`rg -n "RightHandGrip::|ViewForearm|SkinPart|Joint::" crates` 命中的示例和测试

**Interfaces:**
- Consumes：Task 2 的 `PlayerShape`、`ElementFile::mesh`；Task 3 的 `JointTable`、`ClipTracks`、`BodyGroup`。
- Produces：
  - `#[derive(Resource)] AvatarAssets { shape: Handle<PlayerShape>, skin: Handle<StandardMaterial>, built: Option<AvatarRig> }`。
  - `AvatarRig { joints: JointTable, meshes: Vec<Option<Handle<Mesh>>>, graph: Handle<AnimationGraph>, nodes: HashMap<(String, BodyGroup), AnimationNodeIndex> }`：形状加载完成时构建一次。每个动作按它涉及的每个组各加一个节点：`add_clip_with_mask(clip, !(1 << group.index()), 1.0, graph.root)`（`AnimationMask` 中置位的组会被遮掉），并对每个关节调用 `add_target_to_mask_group(target, group.index())`。
  - `#[derive(Component)] Joint(pub usize)`：`JointTable` 的下标，挂在关节实体上。关节实体带 `Name`、`AnimationTargetId`、`AnimatedBy(root)`。
  - `#[derive(Component)] SkinMesh { group: Option<BodyGroup> }`：关节的网格子实体，不带 `Joint`。
  - `#[derive(Component)] RightHandGrip`（改为单元结构体），挂在 `ItemAnchor` 关节实体上。
  - `AvatarRoot`（实体标记）：`root` 实体，带 `AnimationPlayer` 和 `AnimationGraphHandle`。
  - `HeldModel::follow` 按 `Res<PlayerView>` 和 `CameraMode` 选择 `first_person` 或 `third_person`（`CameraMode::Spectator` 一律用 `third_person`）。运行条件增加 `resource_changed::<PlayerView>` 和 `resource_changed::<CameraMode>`。只有一个握点，视角变化时替换已有模型的 `Transform`，不重新生成实体。

- [ ] **Step 1：改写 `tests/held.rs`。**
  - `grip_follows_view`：只生成一个 `RightHandGrip`；`PlayerView::First` 时，模型的 `Transform` 等于 `display().first_person.pose()`；切换到 `Rear` 并 `update` 一次后，等于 `third_person`，且握点下仍只有一个 `HeldModel`。
  - `toggling_mid_swing_keeps_one_model`：设置 `HandSwing` 进入挥动，连续切换 3 次视角，每次后断言握点下恰好一个 `HeldModel`。
  - 原有的 `grips_follow_the_selected_hotbar_item` 改为单握点。
- [ ] **Step 2：写 rig 测试**（`tests/avatar_rig.rs`，加 `AssetPlugin` 和 `AnimationPlugin` 的 headless app，从 `include_str!` 的形状构造 `PlayerShape` 并插入资产）：
  - `rig_spawns_every_element_once`：每个元素名恰好对应一个带 `Joint` 的实体；`RightHandGrip` 的父实体名为 `ItemAnchor`。
  - `reentering_the_world_attaches_once`：`GameState` 进入 InGame、退出、再进入，最终 `AvatarRoot` 恰好 1 个，`Joint` 实体数等于元素数。
  - `graph_has_a_node_per_animation_group`：`nodes` 含 `("idle", g)`，覆盖 idle 涉及的每个组。
- [ ] **Step 3：确认失败。** `cargo test -p voxel-player --test held --test avatar_rig`
- [ ] **Step 4：实现。**
  - 删除 `pose.rs`、`skin.rs`，以及 `Joint` 枚举、`ViewForearm` 和 `VIEW_*` 常量；
  - `AvatarAssets::attach` 在 `AvatarRig` 就绪且 `Added<Player>` 时生成骨骼；
  - 本任务中 `root` 的旋转先只设为 yaw，以 `idle` 全权重播放；
  - 删除 `PoseInput::animate` 的系统注册，并修复所有引用。
- [ ] **Step 5：确认通过。** `cargo test -p voxel-player`，以及 `cargo clippy -p voxel-player --all-targets -- -D warnings`。

### Task 5：状态输入与动作选择

**Files:**
- Modify：`crates/voxel-player/src/components.rs`，新增 `#[derive(Component, Clone, Copy, Default)] pub struct InWater(pub bool);` 并加到玩家的 required components
- Modify：`crates/voxel-player/src/physics.rs`，在 `step` 中写入 `in_water.0 = water.wet`
- Modify：`crates/voxel-player/src/avatar/motion.rs`
  - 删除 `Gait`；
  - 新增 `#[derive(Default, Resource)] pub struct HandGesture(Option<(Gesture, Duration)>)`，`PERIOD = 250ms`；
  - `fn gesture(&mut self, kind: Gesture, now: Duration)`、`fn phase(&self, now: Duration) -> Option<(Gesture, f32)>`；
  - `pub enum Gesture { Place, Interact }`。
- Modify：`crates/voxel-player/src/interaction/mod.rs`
  - `place_block` 成功放置后调用 `gesture(Place)`；
  - 打开菜单或切换方块状态后调用 `gesture(Interact)`。
- Create：`crates/voxel-player/src/avatar/state.rs`

**Interfaces:**
- Produces：
  - `enum HeldPose { Empty, Pickaxe, Axe, Shovel, OtherTool, Item }`；`HeldPose::of(items: &ItemRegistry, blocks: &BlockRegistry, item: Option<Item>) -> Self`，把 `Tool::blocks` 与 `blocks.tag("horizon:mineable/pickaxe|axe|shovel")` 比较。
  - `AvatarInputs`（`TypedBuilder`）：`on_ground: bool`、`in_water: bool`、`velocity: Vec3`、`sprint: bool`、`airborne_for: f32`、`landed_ago: f32`、`swing: Option<f32>`、`gesture: Option<(Gesture, f32)>`、`held: HeldPose`、`first_person: bool`。
  - `AvatarState { locomotion: &'static str, locomotion_speed: f32, locomotion_time: Option<f32>, action: Option<(&'static str, Option<f32>)> }`，由 `impl From<&AvatarInputs> for AvatarState` 得到。名字已带 `-fp` 后缀；`Some(phase)` 表示按相位定位播放。

选择规则：
- 移动层：
  - `in_water && !on_ground`：水平速度 > 0.3 时 `swim`，否则 `swimidle`；
  - `!on_ground`：`velocity.y > 0` 时 `jump`，否则 `fall`；
  - `landed_ago < 0.2` 且着地前 `airborne_for ≥ 0.4`：`land`，`locomotion_time = landed_ago`；
  - 水平速度 < 0.3：`idle`；
  - `sprint`：`sprint`；否则 `walk`。
- 播放速度：`walk` 为速度 / `WALK_SPEED`，`sprint` 为速度 / `SPRINT_SPEED`，`swim` 为速度 / `SWIM_SPEED`，都限制在 0.5–1.5；其余为 1。
- 动作层：
  - 有 `swing` 时：按工具选 `pickaxe`、`axechop`、`shoveldig`，其余选 `breakhand`；
  - 有 `gesture` 时：选 `placeblock` 或 `interact`；
  - 否则：工具选 `helditemready`，`Item` 选 `holdblock`，`Empty` 选 `None`。

- [ ] **Step 1：写失败测试**（`state.rs` 的 `mod tests`，表驱动）：
  - `wading_on_ground_walks_not_swims`：`on_ground=true, in_water=true`、速度 2 → `walk`。
  - `deep_water_swims`、`airborne_rising_jumps`、`airborne_falling_falls`。
  - `short_hop_skips_land`：`airborne_for=0.2, landed_ago=0.05` → 不是 `land`。
  - `teleport_speed_is_clamped`：速度 500 → `locomotion_speed == 1.5`。
  - `first_person_appends_fp`：所有组合下名字以 `-fp` 结尾。
  - `swing_picks_tool_clip`：每种 `HeldPose` 对应正确的动作，相位原样透传。
  - `gesture_phase_expires`：`HandGesture` 在 `PERIOD` 之后返回 `None`。
- [ ] **Step 2：确认失败。** `cargo test -p voxel-player state:: motion::`
- [ ] **Step 3：实现。** 同步修改 `tests/physics.rs`，在至少一个水中测试里断言 `InWater(true)`。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-player`

### Task 6：播放、俯仰叠加与第一人称可见性

**Files:**
- Create：`crates/voxel-player/src/avatar/playback.rs`
- Modify：`crates/voxel-player/src/avatar/mod.rs`（注册系统）

**Interfaces:**
- Consumes：Task 4 的 `AvatarRig.nodes`、`AvatarRoot`、`SkinMesh`；Task 5 的 `AvatarState`、`AvatarInputs`。
- Produces：
  - `#[derive(Component, Default)] LayerBlend`：每个组的当前移动动作、当前动作层动作和 `action_weight: f32`，以及每个节点的权重 `HashMap<AnimationNodeIndex, f32>`。
  - `LayerBlend::advance(&mut self, state: &AvatarState, rig: &AvatarRig, dt: f32)`：目标节点权重以 `dt / 0.15` 的速率趋向 1，其他节点趋向 0。组 g 中移动节点的有效权重为 `w_loco * (1 - action_weight_g)`。只有动作覆盖了 g 时，`action_weight_g` 才趋向 1。
  - 系统 `PlaybackInput::drive`（`SystemParam`，Update，在 `PlayerSet::Interact` 之后）：组装 `AvatarInputs`，推进 `LayerBlend`，再写入 `AnimationPlayer`：
    - 权重为 0 的节点停止播放；
    - `Some(phase)` 的节点 `seek_to(phase * duration)`，速度设为 0；
    - 其余节点按 `locomotion_speed` 播放，`Repeat` 的循环播放。
  - 系统 `ViewPitch::apply`（PostUpdate，`.after(AnimationSystems).before(TransformSystems::Propagate)`）：
    - 第三人称：在动画结果上依次右乘 `UpperTorso` 的 0.25·pitch、`Neck` 的 0.35·pitch、`Head` 的 0.40·pitch（绕 X 轴）；
    - 第一人称：`root.rotation = yaw * Rx(pitch)`，`root.translation = e - (yaw * Rx(pitch)) * e`，其中 `e = (0, EYE_HEIGHT, 0)`；
    - `root` 不进任何动画，每帧都整体赋值。
  - 系统 `SkinMesh::follow_view`（在 `PlayerView` 或 `CameraMode` 变化时，以及骨骼刚生成时运行）：
    - 第一人称且 `CameraMode::Player`：`ArmR`/`ArmL` 组可见，其余 `Visibility::Hidden`；所有可见的网格和手持物品插入 `NotShadowCaster`；
    - 其他情况：全部可见，移除 `NotShadowCaster`。

- [ ] **Step 1：写失败测试**（`playback.rs` 的 `mod tests`）：
  - `crossfade_takes_150ms`：从 `idle` 切到 `walk`，每次 `advance` 0.05 s，3 次后 `walk` 节点权重为 1，`idle` 为 0。
  - `action_masks_only_its_groups`：`pickaxe` 覆盖 `Torso|ArmR|ArmL`，权重满后 `Legs` 组的 `walk` 有效权重为 1，`ArmR` 组的为 0。
  - `fp_pitch_pivots_about_the_eye`：俯仰为 ±π/2、0.7 时，`root` 变换把 `e` 映射回 `e`（误差 < 1e-5），且结果中没有 NaN。
  - `third_person_pitch_does_not_accumulate`：在 headless app 中（`AnimationPlugin`）用同一输入运行 5 帧，`Head` 的 `GlobalTransform` 每帧相同。
  - `spectator_shows_the_whole_body`：`PlayerView::First` 加 `CameraMode::Spectator` 时，所有 `SkinMesh` 不是 `Hidden`；切回 `Player` 时，`Legs` 组为 `Hidden`。
- [ ] **Step 2：确认失败。** `cargo test -p voxel-player playback::`
- [ ] **Step 3：实现**，并把 Task 4 中临时写的 `root` yaw 设定移到 `ViewPitch::apply`。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-player` 和 clippy。

### Task 7：编写全部动作并重调握持变换

**Files:**
- Modify：`tools/texgen/poses.py`（全部动作及其 `-fp` 版本）
- Modify：`tools/texgen/models.py`（工具模板的 `firstperson_righthand` 和 `thirdperson_righthand`）
- Modify：`assets/content/assets/horizon/models/block/block.json`、`.../item/generated.json`、`.../item/handheld.json` 中这两组显示变换
- Test：`crates/voxel-player/src/avatar/clip.rs` 的 `mod tests`

动作要求（节奏参照 VS，数值原创）：
- 帧数：
  - `walk` 30 帧，`sprint` 20 帧，`idle` 90 帧，均为 `Repeat`；
  - 挥动类 30 帧，按相位定位播放，第 15 帧（相位 0.5）是击中的最低点；
  - `placeblock`、`interact` 各 8 帧；`land` 6 帧，为 `Stop`；`jump`、`fall` 为 `Hold`。
- 走路：大腿摆幅约 ±30°；后摆的腿膝盖弯曲，前摆时伸直；双臂反向摆动约 ±20°，肘部微弯；躯干扭转约 ±5°。
- `-fp` 版本：只改动 `ArmR`/`ArmL`/`Torso` 组，把手臂和握点收在眼前 0.35 m 以内、画面右下。右拳静止时的屏幕位置与旧版本大致相同（第一张参考截图）。

- [ ] **Step 1：写失败测试：**
  - `every_animation_has_fp`：动作代码集合等于全局约束的 16 个加上它们的 `-fp`。
  - `keyframes_name_known_joints`：每个关键帧里的关节名都在 `JointTable` 中。
  - `strike_bottoms_out_at_half`：`pickaxe`、`axechop`、`shoveldig` 用 `JointTable` 做正向运动学，`ItemAnchor` 的 y 最小值出现在相位 0.5 ± 0.05。
  - `fp_hands_stay_near_the_eye`：所有 `-fp` 动作每 1/30 s 采样一次，`ItemAnchor` 到眼点的距离 ≤ 0.35 m，且在眼睛前方（z < 0）。
- [ ] **Step 2：确认失败。** `python3 tools/texgen/texgen.py && cargo test -p voxel-player clip::`
- [ ] **Step 3：编写关键帧。** 用 Task 8 的 `avatar` 示例截图逐个调整，直到满足上面的要求；同时重调四处显示变换，让工具柄落在拳头里。
- [ ] **Step 4：确认通过。** `cargo test -p voxel-player`，同时 `cargo test -p voxel-assets` 和 `cargo test -p voxel-block` 仍然通过。

### Task 8：预览截图与交付

**Files:**
- Modify：`crates/voxel-game/examples/avatar/main.rs`、`crates/voxel-game/examples/avatar/output.rs`

**Interfaces:**
- Consumes：前面所有任务的结果。
- Produces：新的 `CaptureMode::Preview`。按帧号驱动输入和视角，写出以下 PNG：
  - `tp-idle-front`、`tp-idle-side`、`tp-idle-back`
  - `tp-walk`、`tp-sprint`、`tp-pickaxe`、`tp-axe`、`tp-shovel`、`tp-swim`
  - `fp-idle`、`fp-walk`、`fp-pickaxe`、`fp-axe`、`fp-shovel`、`fp-place`

  正面和侧面由示例临时把后视相机绕到前方和侧方拍摄。

- [ ] **Step 1：写测试。** 在 `output.rs` 的 `mod tests` 中增加 `preview_requires_every_png`：缺少任一文件时 `finish` 报错。
- [ ] **Step 2：确认失败。** `cargo test -p voxel-game --example avatar`
- [ ] **Step 3：实现 Preview 模式。**
  - 旧的 `Strikes` 和 `Frames` 模式保留，但把引用的旧关节改成新的；
  - 后视画面的校验（角色位于准星上方）保持有效。
- [ ] **Step 4：在隔离会话中运行。**
  ```bash
  export XDG_RUNTIME_DIR=$(mktemp -d); mkdir -p /tmp/vh-preview
  dbus-run-session -- kwin_wayland --virtual --exit-with-session \
    "cargo run --release -p voxel-game --example avatar -- /tmp/vh-preview --preview"
  ```
  - 预期：退出码 0，`/tmp/vh-preview` 中有上面列出的 15 张 PNG。
  - 用同一命令在 `git stash` 后的旧版本上拍 `tp-idle-back` 和 `fp-idle`，与新版拼成对比图 `compare.png`（Python 标准库，借用 texgen 的 `canvas`）。
- [ ] **Step 5：全量验证。** `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --check`、`pre-commit run --all-files` 全部通过。把截图路径发给用户确认；按用户的意见回到 Task 7 调整。
- [ ] **Step 6：提交（需用户同意）。** 按 `.gitmessage` 写信息，例如 `feat(avatar): share one keyframed rig between first and third person`。
