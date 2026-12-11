# YSM 社区模型兼容 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让 25 个社区模型用到的 `ysm.bone_*(…).x` 写法、生存状态查询和可计算查询在本运行时正确求值。

**Architecture:** voxel-ysm 的 Molang 增加向量值、`.x/.y/.z` 取分量和编译期解析骨骼的 `ysm.bone_*`，求值时读 `Animator` 上一帧提交的姿态；`EntityState` 增加位置、位移、输入、视线和世界时间字段，由 voxel-player 每帧填写；固定值和贴图名作为内建查询。

**Tech Stack:** Rust，Bevy 0.20.1，glam。

**Spec:** `docs/superpowers/specs/2026-12-11-ysm-community-compat-design.md`

## Global Constraints

- 每帧不新增内存分配和字符串查找：骨骼名在编译期解析成编号；贴图名以 `Arc<str>` 克隆读出。
- 固定值：`ysm.food_level` 20，`q.health`、`q.max_health` 20，`ysm.armor_value` 0，`ysm.has_helmet`、`has_chest_plate`、`has_leggings`、`has_boots`、`has_elytra` 0，`q.is_sneaking` 0；`q.is_item_name_any` 是已知函数，返回 0。
- `bone_rot` 换算：静止旋转加偏移，转成度，X、Y 取反；`bone_pos`：位置偏移 × 16，X 取反；`bone_scale` 原样。找不到骨骼时 `bone_rot` 为零向量，`bone_pos`、`bone_scale` 为 `Unset`。
- 眨眼：`(life_time × 20) mod 90` 落在开区间 (85, 90)。
- 输入：水平位移长度小于 1e-4 方块时两个分量都为 0；前后分量向前为正，左右分量向右为正。
- AGENTS.md：超过 3 个字段的结构体用 typed-builder，`Option` 字段加 `#[builder(default)]`；每个新函数有英文文档注释；测试只放在 `tests/` 或 `#[cfg(test)] mod tests`；tracing 宏写全路径；克隆 `Arc` 写 `Arc::clone(&x)`。
- 社区模型只在本机模型文件夹 `~/.local/share/voxel-horizon/models`，不进仓库。

## Review Focus

- 带空格的取分量 `ysm.bone_rot('a') .x`，以及 `-ysm.bone_rot('a').x`（取负作用在分量上）——Task 1 测试。
- 骨骼名大小写不同（`'allbody'` 对 `AllBody`）：按 `Skeleton::find` 的不区分大小写规则找到——Task 1 测试。
- 第一人称手臂程序里的 `bone_rot` 读手臂姿态，不读身体——Task 1 测试。
- 站着不动但在转视角时，输入为 0，不会因除以零得到 NaN——Task 3 测试。
- 模型切换贴图后 `ysm.texture_name` 立刻变化（不必等重新挂模型）——Task 3 测试。

---

### Task 1: 向量、取分量与骨骼查询

**Files:**
- Modify: `crates/voxel-ysm/src/molang/mod.rs`（`Value::Vector`、`Env::bones`、`BoneView`、`Program::compile_for`）
- Modify: `crates/voxel-ysm/src/molang/lexer.rs`（`)` 之后的 `.`）
- Modify: `crates/voxel-ysm/src/molang/parser.rs`（`Expr::Member`、`Expr::Bone`、`BoneQuery`、`Parser::skeleton`）
- Modify: `crates/voxel-ysm/src/molang/eval.rs`
- Modify: `crates/voxel-ysm/src/molang/builtin.rs`（从 `Function::Inert` 里去掉 `ysm.bone_pos`、`bone_rot`、`bone_scale`）
- Modify: `crates/voxel-ysm/src/animation/parse.rs:235`（改用 `compile_for(…, self.skeleton)`）
- Modify: `crates/voxel-ysm/src/controller/mod.rs`（`update` 和 `update_arm` 的 `Env` 传 `bones`）
- Test: `crates/voxel-ysm/tests/molang.rs`、`crates/voxel-ysm/tests/controller.rs`

**Interfaces:**
- Produces:
  - `Value::Vector(glam::Vec3)`：`number()` 为 0，`truthy()` 为真。
  - `pub struct BoneView<'a> { pub skeleton: &'a Skeleton, pub pose: &'a Pose }`（`Clone, Copy`）。
  - `Env` 新字段 `#[builder(default)] pub bones: Option<BoneView<'a>>`。
  - `Program::compile_for(src: &str, layout: &mut VariableLayout, unknown: &mut BTreeSet<String>, skeleton: &Skeleton) -> Result<Program, MolangError>`；`Program::compile` 不变（无骨架）。

- [ ] **Step 1: 写失败的测试**

`tests/molang.rs`：

```rust
/// A component of a value that is not a vector reads 0; dotted names stay variables.
#[test]
fn members_of_non_vectors() {
    assert_eq!(run("v.a = 3; (v.a).x", false), 0.0);
    assert_eq!(run("v.a.x = 4; v.a.x", false), 4.0);
    assert_eq!(run("(v.a).w ?? 6", false), 6.0);
}

/// Bone queries compile without a skeleton and read as missing bones.
#[test]
fn bones_without_a_skeleton() {
    let (value, unknown) =
        eval("ysm.bone_rot('a') .x + 7", &EntityState::default(), MainState::Idle, false);
    assert_eq!(value, 7.0);
    assert!(unknown.is_empty(), "{unknown:?}");
    assert_eq!(run("ysm.bone_pos('a').y ?? 5", false), 5.0);
}
```

`tests/controller.rs`（用现有的 `Rig`、`near`；骨架里 `Body`、`Head` 没有静止旋转）：

```rust
/// `ysm.bone_rot`, `bone_pos` and `bone_scale` read the previous frame's pose in the units
/// keyframes use, and missing bones read zero or nothing.
#[test]
fn bone_queries_read_the_previous_pose() {
    let mut rig = Rig::new(
        r#"{"idle":{"loop":true,"bones":{
            "Head":{"rotation":[30,0,0],"position":[0,2,0],"scale":[1.5,1.5,1.5]},
            "Body":{"rotation":["ysm.bone_rot('head').x",0,0]},
            "RightArm":{"rotation":["-ysm.bone_pos('Head').y * 10",0,0]},
            "Head2":{"rotation":["ysm.bone_scale('Head').x * 10 + ysm.bone_rot('Nope').x",0,0]}}}}"#,
    );
    rig.step(0.01);
    near(rig.pitch("Body"), 0.);
    rig.run(0.1);
    near(rig.pitch("Body"), 30.);
    near(rig.pitch("RightArm"), -20.);
    near(rig.pitch("Head2"), 15.);
}

/// The arms' programs read the arm model's pose, not the body's.
#[test]
fn arm_bone_queries_read_the_arm_pose() {
    let pack = pack_with_arm(
        &format!(r#"{{"idle":{}}}"#, hold("Head", 30.)),
        Some(r#"{"parallel0":{"loop":true,"bones":{"RightArm":{"rotation":["ysm.bone_rot('Head').x + 5",0,0]}}}}"#),
    );
    let mut animator = Animator::new(Arc::clone(&pack), 1);
    let (state, hand) = (EntityState::builder().on_ground(true).build(), HandInput::default());
    let input = FrameInput::builder().state(&state).main_hand(&hand).off_hand(&hand).dt(0.01).build();
    for _ in 0..10 {
        animator.update(&input);
        animator.update_arm(&input);
    }
    let arm = &pack.arm.as_ref().expect("an arm model").skeleton;
    let bone = arm.find("RightArm").expect("the arm bone");
    let pose = animator.update_arm(&input).expect("an arm pose");
    // The arm skeleton has no `Head`, so the query reads a missing bone: 0 + 5.
    near(-pose.bone(bone).rotation.x.to_degrees(), 5.);
}
```


- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-ysm --test molang --test controller`
Expected: 新测试失败（`(v.a).x` 报 “unexpected character”，`bone_queries_read_the_previous_pose` 读到 0）。

- [ ] **Step 3: 实现**

- 词法：遇到 `.`，且上一个 token 是 `Symbol(")")` 时，产生 `Kind::Symbol(".")`。
- 语法：`"."` 在中缀表里为 `(13, 0)`（高于 `[` 和前缀 `PREFIX_BP`）；后面必须是 `Kind::Name`：`x`/`y`/`z` 生成 `Expr::Member(Box<Expr>, usize)`，其他名字生成 `Expr::Const(Value::Unset)`。
- `name()` 里 `ysm.bone_rot`/`bone_pos`/`bone_scale` 带一个字符串常量参数时，生成 `Expr::Bone(BoneQuery, Option<u16>)`，编号用 `self.skeleton.and_then(|s| s.find(name))`；其他参数形式生成 `Expr::Bone(query, None)`。
- 求值：`Member` 在左边是 `Vector` 时取分量，否则为 `Unset`；`Bone` 按 Global Constraints 的换算读 `env.bones`（`pose.bone(i)` 加 `skeleton.bones[i].rotation`），没有 `bones` 或编号为 `None` 时按“找不到骨骼”处理。
- `Value` 的 `==` 对向量按分量比较（沿用 `#[derive(PartialEq)]`）。
- `Animator::update` 传 `BoneView { skeleton: &self.pack.main.skeleton, pose: &self.committed }`；`update_arm` 传手臂骨架和 `&self.arm_committed`。

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test -p voxel-ysm`
Expected: 全部通过。

- [ ] **Step 5: 用报告工具抽查**

Run: `cargo run -q --release -p voxel-ysm --example ysm_report -- ~/.local/share/voxel-horizon/models | grep -c "unexpected character"`
Expected: 0。

### Task 2: 固定值、计算的查询与贴图名

**Files:**
- Modify: `crates/voxel-ysm/src/state.rs`（新字段）
- Modify: `crates/voxel-ysm/src/molang/builtin.rs`（新查询、新函数）
- Modify: `crates/voxel-ysm/src/molang/mod.rs`（`Env::texture`）
- Modify: `crates/voxel-ysm/src/molang/eval.rs`
- Modify: `crates/voxel-ysm/src/controller/mod.rs`（`Animator::set_texture`，三处 `Env` 传 `texture`）
- Test: `crates/voxel-ysm/tests/molang.rs`、`crates/voxel-ysm/tests/controller.rs`

**Interfaces:**
- Produces:
  - `EntityState` 新字段（都带 `#[builder(default)]`）：`position: Vec3`、`position_delta: Vec3`、`input: Vec2`（x 左右、y 前后）、`view_yaw: f32`（度，与 `body_yaw` 同一约定）、`time_stamp: f32`。
  - `Env` 新字段 `#[builder(default)] pub texture: Option<&'a Arc<str>>`。
  - `Animator::set_texture(&mut self, name: &str)`：名字不同才替换内部的 `Arc<str>`；`Animator::texture(&self) -> &str`。

- [ ] **Step 1: 写失败的测试**

`tests/molang.rs`：

```rust
/// States this game lacks read sensible constants, and computed queries read the state.
#[test]
fn survival_constants_and_computed_queries() {
    let state = EntityState::builder()
        .position(Vec3::new(1., 2., 3.))
        .position_delta(Vec3::new(0.1, 0., 0.))
        .input(Vec2::new(-1., 0.5))
        .view_yaw(45.)
        .head_pitch(-10.)
        .time_stamp(1234.)
        .life_time(86. / 20.)
        .build();
    let read = |src: &str| eval(src, &state, MainState::Idle, false);
    for (src, want) in [
        ("ysm.food_level", 20.), ("q.health", 20.), ("q.max_health", 20.),
        ("ysm.armor_value", 0.), ("ysm.has_helmet + ysm.has_chest_plate + ysm.has_leggings + ysm.has_boots + ysm.has_elytra", 0.),
        ("q.is_sneaking", 0.), ("q.is_item_name_any('mainhand', 'minecraft:bow')", 0.),
        ("q.position(1)", 2.), ("q.position_delta(0)", 0.1), ("q.position(3) ?? 9", 9.),
        ("ysm.input_horizontal", -1.), ("ysm.input_vertical", 0.5),
        ("q.eye_target_y_rotation", 45.), ("q.eye_target_x_rotation", -10.),
        ("q.time_stamp", 1234.), ("ysm.is_close_eyes", 1.),
    ] {
        let (value, unknown) = read(src);
        assert!((value - want).abs() < 1e-5, "{src}: {value}");
        assert!(unknown.is_empty(), "{src}: {unknown:?}");
    }
    let open = EntityState::builder().life_time(1.).build();
    assert_eq!(eval("ysm.is_close_eyes", &open, MainState::Idle, false).0, 0.);
}
```

`tests/controller.rs`：

```rust
/// `ysm.texture_name` follows the texture set on the animator.
#[test]
fn texture_name_follows_the_shown_texture() {
    let mut rig = Rig::new(
        r#"{"idle":{"loop":true,"bones":{"Head":{"rotation":["ysm.texture_name == 'pink' ? 20 : 10",0,0]}}}}"#,
    );
    rig.run(0.1);
    near(rig.pitch("Head"), 10.);
    rig.animator.set_texture("pink");
    rig.run(0.1);
    near(rig.pitch("Head"), 20.);
}
```

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-ysm --test molang --test controller`
Expected: 编译失败（`EntityState` 没有新字段、没有 `set_texture`）。

- [ ] **Step 3: 实现**

- 固定值和字段查询加进 `Builtin::resolve` 的表；`ysm.is_close_eyes` 读 `life_time`。
- `ysm.texture_name` 是新的 `Builtin::Texture`；`Expr::Builtin` 的求值改为 `builtin.value(env) -> Value`，`Texture` 读出 `Value::Text(Arc::clone(t))`，`Env::texture` 为 `None` 时为 `Unset`。
- `q.position`、`q.position_delta` 是 `Function::Position`、`Function::PositionDelta`，参数取整后 0/1/2 取分量，其他为 `Unset`；`Function::call` 的返回改为 `Value`（`Math` 照旧包成数字）。
- `q.is_item_name_any` 归入 `Function::Inert`。
- `Animator` 新字段 `texture: Arc<str>`（初始为空串），三处 `Env::builder()` 传 `.texture(Some(&self.texture))`。

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test -p voxel-ysm && cargo clippy -p voxel-ysm --all-targets -- -D warnings`
Expected: 通过，无警告。

### Task 3: voxel-player 填写新状态和贴图名

**Files:**
- Modify: `crates/voxel-player/src/avatar/context.rs`（`PlayerParts` 加 `&PhysicsPos`；`state()` 填新字段；私有函数 `move_input`）
- Modify: `crates/voxel-player/src/avatar/rig.rs`（`AvatarRig::spawn` 的 `configs` 参数换成 `saved: Option<&AvatarSettings>`，spawn 时 `set_texture`）
- Modify: `crates/voxel-player/src/avatar/assets.rs`（`attach` 传 `saved`）
- Modify: `crates/voxel-player/src/avatar/screen.rs`（`click` 切贴图后对每个 `AvatarRoot` 调 `animator_mut().set_texture(next)`）
- Test: `crates/voxel-player/src/avatar/context.rs` 的 `mod tests`；`crates/voxel-player/tests/inventory_input/avatar_screen.rs`

**Interfaces:**
- Consumes: Task 2 的 `EntityState` 字段和 `Animator::set_texture`。
- Produces: `fn move_input(look_yaw: f32, displacement: Vec3) -> Vec2`（context.rs 私有）：x 向右为正、y 向前为正；yaw 0 看向 -Z，正 yaw 转向 -X；水平位移长度 < 1e-4 返回 `Vec2::ZERO`。

- [ ] **Step 1: 写失败的测试**

`context.rs` 的 `mod tests`：

```rust
/// Movement is split along the view: forward and right are positive, standing is zero.
#[test]
fn input_is_relative_to_the_view() {
    let near = |a: Vec2, b: Vec2| assert!((a - b).length() < 1e-4, "{a} != {b}");
    near(move_input(0., Vec3::new(0., 0., -0.1)), Vec2::new(0., 1.));
    near(move_input(0., Vec3::new(0.1, 0., 0.)), Vec2::new(1., 0.));
    near(move_input(PI / 2., Vec3::new(-0.1, 0., 0.)), Vec2::new(0., 1.));
    near(move_input(1., Vec3::new(0., 0.5, 0.)), Vec2::ZERO);
    near(move_input(1., Vec3::ZERO), Vec2::ZERO);
}
```

`avatar_screen.rs`（沿用 `avatar_scene`、`click_named`）：

```rust
/// Changing the texture on the screen reaches the animations' `ysm.texture_name`.
#[test]
fn texture_change_reaches_the_animator() {
    let (mut app, window) = avatar_scene("screen-texture-name");
    tap(&mut app, KeyCode::KeyY);
    click_named(&mut app, window, "Avatar texture", PointerButton::Primary);
    app.update();
    let chosen = app.world().resource::<GameSettings>().avatar.texture.clone();
    assert!(!chosen.is_empty());
    let world = app.world_mut();
    let root = world.query::<&AvatarRoot>().single(world).expect("one avatar");
    assert_eq!(root.animator().texture(), chosen);
}
```

Task 2 的 `Animator` 因此同时提供 `pub fn texture(&self) -> &str`。

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-player --lib avatar::context && cargo test -p voxel-player --test inventory_input texture_change`
Expected: 编译失败或断言失败。

- [ ] **Step 3: 实现**

- `state()`：`position` 取 `PhysicsPos::curr`；`position_delta = velocity × dt`；`input = move_input(look.yaw, position_delta)`；`view_yaw = look.yaw` 转度；`time_stamp = day.ticks`（没有世界时为 0）。
- `spawn` 用 `self.texture_name(&saved.texture)` 设置贴图名，`saved.configs.get(&self.id)` 取配置。

- [ ] **Step 4: 运行全部测试和 clippy**

Run: `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings`
Expected: 全部通过，无警告。

### Task 4: 验收

**Files:**
- Possibly modify: 根据问题而定
- Commit: `crates/voxel-ysm/examples/ysm_report.rs`、spec、plan

- [ ] **Step 1: 跑报告**

Run: `cargo run -q --release -p voxel-ysm --example ysm_report -- ~/.local/share/voxel-horizon/models > /tmp/ysm-report-after.txt`
Expected: 失败的表达式只剩作者笔误（`expected ';'` 一类，出自 `tac.animation.json` 的多余 `)` 和 `?1 5:0`）；“unknown names” 只剩 `ctrl.*`、`tlm.*`。逐条核对，有其他残留就修。

- [ ] **Step 2: 实机截图**

Run（每个模型一次）：`cargo run -q --release -p voxel-game --example avatar_preview -- /tmp/vh-compat-after/<id> --models=$HOME/.local/share/voxel-horizon/models --wear=<id> tp-idle-front tp-walk`，`<id>` 为 `YSM-Mili`、`wine_fox/01_taisho_maid`、`wine_fox/10_zhiban`、`wine_fox/15_kluonoa`。
Expected: 站立时不抬手到脸边；头顶没有悬空细棍。若细棍还在，用 systematic-debugging 查明是哪根骨骼、哪条表达式，再修或记录原因。

- [ ] **Step 3: 提交前检查**

Run: `pre-commit run --all-files`
Expected: fmt、clippy 通过。提交等用户说。
