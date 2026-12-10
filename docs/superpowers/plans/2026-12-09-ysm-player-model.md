# 玩家模型改用 YSM 格式（子项目 1）实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用 YSM 2.6.5 模型包替换现有角色：新 crate `voxel-ysm` 负责解析几何体、Molang、动画和控制器，`voxel-player/src/avatar` 改成 Bevy 胶水；第一人称只显示 `arm.json` 的手臂。

**Architecture:** `voxel-ysm` 不依赖 Bevy ECS，输入是“路径 → 字节”的映射，输出骨骼表、网格数据和每帧的骨骼姿态。`voxel-player` 用 Bevy `AssetLoader` 读取 `assets/ysm/default/ysm.json` 及其引用的文件，生成 `SkinnedMesh` 和骨骼实体，每帧把游戏状态写进 `EntityState`，再把 `Animator` 输出的姿态写回骨骼 `Transform`。

**Tech Stack:** Rust 2024、Bevy 0.20.1、glam 0.33、serde_json、fastrand。

**Spec:** `docs/superpowers/specs/2026-12-09-ysm-player-model-design.md`

## Global Constraints

- 遵守 `AGENTS.md`：
  - 新增和修改的代码写英文注释，每个新函数都有函数级注释；
  - 超过 3 个字段的结构体用 `typed-builder`；
  - `Arc` 用 `Arc::clone(&x)` 克隆；
  - 测试只放在 crate 的 `tests/` 或 `#[cfg(test)] mod tests`；
  - tracing 宏写全路径，消息用普通格式化参数；
  - 模块加第一个子文件时改成 `name/mod.rs`；
  - 依赖在根 `[workspace.dependencies]` 声明，子 crate 写 `{ workspace = true }`，按语义分组并按字母排序。
- `voxel-ysm` 只依赖 `glam`、`serde`、`serde_json`、`fastrand`、`thiserror`、`tracing`、`typed-builder`，不依赖 Bevy。
- 目标格式：`ysm.json` `spec: 2`，Bedrock geometry 1.12.0，animation 1.8.0。`origin_ver` 主版本低于 3 时用 2.x 语义，缺省按 3。
- 16 像素等于 1 格；`width_scale`、`height_scale` 缺省 0.7。
- 过渡时长：进入 0.1 s（main、hold、use），退出 0.15 s；swing 和 parallel 不过渡。
- 头相对身体的偏航限制在 ±85°；静止时头身夹角超过 50° 身体才跟上。
- `loop(n, …)` 上限 1024 次。
- Molang 告警一次性汇总，最多列 5 处位置。
- 性能：最高画质帧时间不回退（现在约 9.3 ms）；角色更新的 CPU 时间不超过 0.2 ms。
- Python 改动后跑 `ruff check tools/texgen`。
- 不要 `git commit`，提交由用户最后决定。

- zip 模型包和“默认补全”属于子项目 3，本计划不做（spec 已注明）。

## Review Focus

1. **四元数和角度符号。** 几何体的 X、Y 取反，动画旋转同样取反，Head 叠加的符号要和 `ysm.head_pitch` 一致。抬头时模型的头必须向上转，右臂必须在 +X 一侧，脸必须朝 −Z。由 Task 2 的 `right_arm_is_on_plus_x_and_face_points_minus_z` 和 Task 6 的 `looking_up_raises_the_head` 锁定。
2. **贴图未加载完时生成网格。** 骨骼实体和 `SkinnedMesh` 必须等模型包完整加载后才生成，重新进入世界也只挂一次。由 Task 6 的 `reentering_the_world_attaches_once` 锁定。
3. **连续挥动。** 按住挖掘时 `HandSwing` 每 0.3 s 重新开始，swing 动画每次都必须从头播放，不能停在中途或只播一次。由 Task 5 的 `a_new_stroke_restarts_the_swing` 锁定。
4. **缩放为 0 的骨骼。** 默认模型的并行层用 `scale` 为 0 隐藏部件；逆绑定矩阵和合成都不能因此产生 NaN。由 Task 5 的 `zero_scale_stays_finite` 锁定。
5. **第一人称与后视角来回切换。** 主模型隐藏后，动画状态仍要更新，手持物也要换到正确的挂点上。由 Task 7 的 `views_swap_the_visible_model` 锁定。

---

### Task 1: `voxel-ysm` crate 与 Molang

**Files:**
- Modify: `Cargo.toml`（workspace 成员加 `crates/voxel-ysm`；`[workspace.dependencies]` 的 Internal crates 组加 `voxel-ysm = { path = "crates/voxel-ysm" }`）
- Create: `crates/voxel-ysm/Cargo.toml`、`crates/voxel-ysm/src/lib.rs`
- Create: `crates/voxel-ysm/src/molang/mod.rs`（`Program`、`Env`、`Value`、`VariableLayout`、`Variables`、`MolangError`）
- Create: `crates/voxel-ysm/src/molang/lexer.rs`、`parser.rs`（Pratt 语法分析，输出 `Expr`）、`eval.rs`、`builtin.rs`（`Builtin` 枚举和名字解析）
- Create: `crates/voxel-ysm/src/state.rs`（`EntityState`、`MainState`）
- Test: `crates/voxel-ysm/tests/molang.rs`

**Interfaces:**
- Produces:
  - `pub struct EntityState`（typed-builder，所有字段 `#[builder(default)]`）。字段：`life_time`、`delta_time`、`ground_speed`（水平速度，格/秒，数值等于 YSM 的 20 × 每 tick 位移）、`vertical_speed`、`yaw_speed`（度/秒）、`head_pitch`、`head_yaw`、`body_yaw`（度）、`time_of_day`，以及布尔字段 `on_ground`、`in_water`、`eye_in_water`、`sprinting`、`swimming`、`jumping`、`first_person`、`has_mainhand`、`has_offhand`、`swinging`（`eye_in_water` 不提供）。数值字段为 `f32`；另有 `swing_time: f32`。
  - `pub enum MainState { Idle, Walk, Run, Jump, Swim, SwimStand }`，带 `fn name(self) -> &'static str`，返回 `"idle"`、`"walk"`、`"run"`、`"jump"`、`"swim"`、`"swim_stand"`。
  - `pub struct VariableLayout`：名字到槽位的映射（名字已转小写），用 `fn slot(&mut self, name: &str) -> u16` 分配，`fn len(&self) -> usize`。
  - `pub struct Variables(Vec<Value>)`，`Variables::new(layout: &VariableLayout) -> Self`，初值都是 `Value::Unset`。
  - `pub enum Value { Unset, Number(f32), Text(Arc<str>) }`。
  - `pub struct Env<'a>`，字段为 `vars: &'a mut Variables`、`state: &'a EntityState`、`main: MainState`、`anim_time: f32`、`rng: &'a mut fastrand::Rng`、`legacy_division: bool`。字段超过 3 个，用 typed-builder 构造。
  - `pub struct Program`：`Program::compile(src: &str, layout: &mut VariableLayout, unknown: &mut BTreeSet<String>) -> Result<Program, MolangError>`。不认识的内建名字编译成常量 0，并把名字放进 `unknown`。
  - `Program::eval(&self, env: &mut Env<'_>) -> f32`：返回值转成数字，未设值和字符串得 0，NaN 得 0。
  - `Program::constant(&self) -> Option<f32>`：纯数字字面量直接返回值，供关键帧存成 `f32`。
  - `#[derive(thiserror::Error)] pub enum MolangError { Lex { at: usize }, Parse { at: usize, expected: &'static str } }`。

- [ ] **Step 1: 建 crate 骨架**

`crates/voxel-ysm/Cargo.toml` 的依赖分组照抄 `voxel-player`：Math 组 `fastrand`、`glam`，Serialization 组 `serde`、`serde_json`，Infrastructure 组 `thiserror`、`tracing`、`typed-builder`，全部 `{ workspace = true }`；加 `[lints] workspace = true`。`lib.rs` 写 crate 文档注释，声明 `pub mod molang; mod state; pub use state::{EntityState, MainState};`。

- [ ] **Step 2: 写失败的测试**（`tests/molang.rs`）

用一个辅助函数 `run(src, legacy) -> f32`：新建 layout，编译，再用默认的 `EntityState` 求值。

```rust
assert_eq!(run("1 + 2 * 3", false), 7.0);
assert_eq!(run("v.a = 0; v.a ?? 5", false), 0.0);
assert_eq!(run("v.b ?? 5", false), 5.0);
assert_eq!(run("0 ? 1", false), 0.0);              // a ? b with no else is unset
assert_eq!(run("1 ? 2 : 3", false), 2.0);
assert_eq!(run("1 / 0", true), 0.0);               // legacy (origin_ver < 3) division
assert_eq!(run("Math.Abs(-1)", false), 1.0);       // case-insensitive names
assert_eq!(run("'a' == 'a'", false), 1.0);
assert_eq!(run("t.n = 0; loop(2000, { t.n = t.n + 1; }); return t.n;", false), 1024.0);
assert_eq!(run("math.cos(180)", false), -1.0);     // degrees
assert_eq!(run("math.clamp(5, 0, 2) + math.mod(7, 3)", false), 3.0);
assert_eq!(run("!0 && (2 >= 2) || 0", false), 1.0);
assert_eq!(run("v.x = 3; v.x * 2", false), 6.0);   // last expression statement
assert_eq!(run("(1 ? (15)) + (0 ? (9));", false), 15.0); // the default model's keyframe form
assert_eq!(run("return 4; 5", false), 4.0);
assert_eq!(run("q.unknown_thing + 1", false), 1.0); // unknown builtin is 0 and reported
```

另外三条测试：

- `variables_persist_between_programs`：同一个 layout 和同一份 `Variables` 下，先执行 `v.k = 4`，再求 `v.k + 1` 得 5。
- `state_builtins_read_entity_state`：`ground_speed = 3`、`head_pitch = 10` 时，`q.ground_speed + ysm.head_pitch` 得 13；`main = Walk` 时，`ctrl.walk` 得 1、`ctrl.idle` 得 0。
- `syntax_errors_are_errors`：`Program::compile("1 +", …)` 返回 `Err(MolangError::Parse { .. })`。

- [ ] **Step 3: 跑测试，确认失败**

Run: `cargo test -p voxel-ysm --test molang`
Expected: 编译失败（类型尚未定义）

- [ ] **Step 4: 实现 Molang**

- **词法**：数字、单引号字符串、标识符（含 `.`，转小写）和运算符；`//` 到行尾是注释。
- **语法**：Pratt 语法分析，优先级从低到高：
  - `return` < `=` < `??` < `?:` < `||` < `&&` < `== !=` < `< <= > >=` < `+ -` < `* /` < 一元 `! - +` < `->` < 调用。
  - 语句用 `;` 分隔，`{}` 是块。
  - `loop`、`for_each` 和 `break`、`continue` 都解析成专门的节点；没有数组，`for_each` 不执行循环体。
  - 程序的值：执行到 `return` 时取它的值，否则取最后一条表达式语句的值。
- **标识符**在编译时解析：
  - `v.`/`variable.`/`r.` 开头的进 `VariableLayout`；`v.roaming.x` 的槽名是 `v.roaming.x`，`r.x` 视为 `v.roaming.x`。
  - `t.`/`temp.` 用每个 `Program` 自己的临时槽。
  - 其余交给 `builtin.rs` 的 `Builtin::resolve(name) -> Option<Builtin>`。
- **`Builtin` 覆盖**：
  - spec 中 `q.*`、`ysm.*` 的全部名字，对应 `EntityState` 的字段；`q.anim_time` 取 `Env.anim_time`；`ysm.is_player` 恒为 1，`ysm.elytra_rot_x/y/z` 恒为 0。
  - `ctrl.*` 认识官方全部主状态名（`idle`、`walk`、`run`、`jump`、`sneak`、`sneaking`、`swim`、`swim_stand`、`fly`、`elytra_fly`、`sit`、`ride`、`ride_pig`、`boat`、`climb`、`climbing`、`ladder_up`、`ladder_stillness`、`ladder_down`、`attacked`、`death`、`sleep`、`riptide`），等于 `Env.main` 时为 1，否则为 0。
  - spec 列出的全部 `math.*` 函数和常量。
  - `ysm.second_order(name, input, …)`、`ysm.first_order(...)` 返回第二个参数。
  - `ysm.particle`、`ysm.play_sound`、`ysm.bone_*` 返回 0。
- **`->`** 求值为 0；`c.`、`fn.` 开头的名字直接编译成常量 0，**不**计入 unknown。
- **求值语义**：
  - 未设值读成 0。
  - `??` 只在左边是 `Value::Unset` 时取右边。
  - `legacy_division` 为真时 `x/0` 得 0。
  - 比较两侧都是字符串时比较文本。
- **随机函数** `math.random*`、`math.die_roll*` 使用 `Env.rng`。

- [ ] **Step 5: 跑测试，确认通过**

Run: `cargo test -p voxel-ysm --test molang && cargo clippy -p voxel-ysm --all-targets -- -D warnings`
Expected: PASS，无警告

---

### Task 2: 几何体

**Files:**
- Create: `crates/voxel-ysm/src/geometry/mod.rs`（`Geometry`、`Skeleton`、`Bone`、`GeometryError`）、`geometry/file.rs`（serde 结构）、`geometry/mesh.rs`（`MeshData` 与 cube 烘焙）
- Test: `crates/voxel-ysm/tests/geometry.rs`

**Interfaces:**
- Produces:
  - `pub struct Bone { pub name: String, pub parent: Option<u16>, pub pivot: Vec3, pub rotation: Vec3 }`
    - `pivot` 单位是格，已做 x 取反。
    - `rotation` 单位是弧度，内部空间为 (−rx, −ry, +rz)，按 Rz·Ry·Rx 组合。
  - `pub struct Skeleton { pub bones: Vec<Bone> }`：父骨骼在子骨骼之前，按深度优先排序。
    - `fn find(&self, name: &str) -> Option<u16>`，按不区分大小写的名字查找。
    - `fn bind_local(&self, bone: u16) -> Mat4`：父骨骼空间里的绑定变换 = T(pivot − parent_pivot) · R(rotation)。
    - `fn bind_global(&self) -> Vec<Mat4>`。
  - `pub struct MeshData { pub positions: Vec<[f32; 3]>, pub normals: Vec<[f32; 3]>, pub uvs: Vec<[f32; 2]>, pub joints: Vec<u16>, pub indices: Vec<u32> }`：顶点在模型空间的绑定姿态下，`joints[i]` 是顶点 i 所属的骨骼。
  - `pub struct Geometry { pub skeleton: Skeleton, pub mesh: MeshData, pub texture_size: UVec2 }`，由 `Geometry::parse(bytes: &[u8]) -> Result<Geometry, GeometryError>` 生成。
    - 读取 `minecraft:geometry[0]`。
    - 贴图尺寸缺省 64×64。

- [ ] **Step 1: 写失败的测试**（`tests/geometry.rs`，样例 JSON 以字符串写在测试里）

```rust
// One bone "body" pivot [0,0,0], one cube origin [0,0,0] size [2,3,4] uv [0,0], texture 64x64.
#[test] fn box_uv_faces_follow_the_bedrock_layout()
// north face UV rect = (4/64, 4/64)..((4+2)/64, (4+3)/64); up face = (4/64,0)..(6/64,4/64);
// east face = (0, 4/64)..(4/64, 7/64); south face starts at u = (2*4+2)/64.
#[test] fn mirror_swaps_east_and_west()
// the same cube with "mirror": true: the east face takes the west face's UV rect and vice versa.
#[test] fn cube_rotation_turns_about_its_pivot()
// cube rotation [0, 90, 0] about pivot [0,0,0]: corner (-(0+2), 0, 0)/16 moves to the expected
// position under the (-rx, -ry, +rz) rule; assert with abs_diff_eq 1e-5.
#[test] fn right_arm_is_on_plus_x_and_face_points_minus_z()
// fixture: RightArm pivot [-5, 22, 0]; a head cube whose north face carries the face UV:
// RightArm pivot.x > 0 and the face's normals are -Z.
#[test] fn missing_parent_is_an_error()
// a bone whose parent names no bone → Err(GeometryError::MissingParent { bone, parent }).
#[test] fn parent_cycle_is_an_error()
// a → b → a → Err(GeometryError::Cycle { bone }).
#[test] fn inflate_grows_the_cube()
// inflate 0.5 on a 2x3x4 cube: bounding box is 3x4x5 px (/16).
```

- [ ] **Step 2: 跑测试，确认失败**

Run: `cargo test -p voxel-ysm --test geometry`
Expected: 编译失败

- [ ] **Step 3: 实现**

按 spec“几何体”一节：

- cube 角点为 (−(origin.x + size.x), origin.y, origin.z)/16；cube 上的 `inflate` 覆盖骨骼的。
- cube 的旋转绕 (−px, py, pz)/16，符号和顺序与骨骼相同。
- box UV 各面用表里的起点和尺寸，尺寸先取整；逐面 UV 用 `uv`、`uv_size` 除以贴图尺寸。
- 骨骼或 cube 有 `mirror` 时交换东西两面；逐面 UV 模式下还交换上下两面的顶点；只有 cube 上的 `mirror` 才翻转 U 和法线 x。
- `size` 为 0 的面不生成。
- 骨骼和 cube 的 `rotation` 缺省为 0；数字数组允许整数。

- [ ] **Step 4: 跑测试，确认通过**

Run: `cargo test -p voxel-ysm --test geometry`
Expected: PASS

---

### Task 3: 动画

**Files:**
- Create: `crates/voxel-ysm/src/animation/mod.rs`（`Animation`、`LoopMode`、`BoneTrack`、`AnimationSet`）、`animation/file.rs`（serde）、`animation/channel.rs`（关键帧与采样）
- Test: `crates/voxel-ysm/tests/animation.rs`

**Interfaces:**
- Consumes: Task 1 的 `Program`、`Env`、`VariableLayout`；Task 2 的 `Skeleton::find`。
- Produces:
  - `pub enum LoopMode { Once, Loop, Hold }`。
  - `pub struct Channel`：关键帧列表，每帧有 `time`、`pre: [Scalar; 3]`、`post: [Scalar; 3]`、`catmull: bool`，其中 `enum Scalar { Const(f32), Expr(Arc<Program>) }`。
    - `Channel::sample(&self, t: f32, env: &mut Env<'_>) -> Vec3`。
  - `pub struct BoneTrack { pub bone: u16, pub rotation: Option<Channel>, pub position: Option<Channel>, pub scale: Option<Channel> }`。
    - 采样后的旋转单位是弧度，在内部空间里（X、Y 取反）。
    - 位置单位是格，x 取反。
    - 缩放是乘数。
  - `pub struct Animation { pub length: f32, pub mode: LoopMode, pub tracks: Vec<BoneTrack>, pub timeline: Vec<(f32, Arc<Program>)> }`：`length` 为 `f32::INFINITY` 表示无限长。
    - `Animation::local_time(&self, t: f32) -> f32`：循环时取 `t % length`，停末帧和单次播放时夹到 `length`。
    - `Animation::finished(&self, t: f32) -> bool`：只有单次播放且 `t >= length` 时为真。
  - `pub struct AnimationSet(HashMap<String, Arc<Animation>>)`。
    - `AnimationSet::parse(bytes, skeleton: &Skeleton, ctx: &mut CompileCtx<'_>) -> Result<AnimationSet, AnimationError>`。
    - `fn get(&self, name: &str) -> Option<&Arc<Animation>>`。
    - `fn extend(&mut self, other: AnimationSet)`：同名的后者覆盖前者。
  - `pub struct CompileCtx<'a>`（typed-builder）：`layout: &'a mut VariableLayout`、`unknown: &'a mut BTreeSet<String>`、`bad: &'a mut Vec<BadExpression>`、`merge_multiline: bool`、`file: &'a str`。
  - `pub struct BadExpression { pub location: String, pub error: MolangError }`：`location` 格式为 `"<file> <animation> <bone> <channel> <time>"`。

- [ ] **Step 1: 写失败的测试**

```rust
#[test] fn pre_and_post_differ_across_a_keyframe()
// rotation keys {"0.0": [0,0,0], "1.0": {"pre": [10,0,0], "post": [20,0,0]}, "2.0": [20,0,0]}:
// sample(0.999) x ≈ -10° in radians (X negated), sample(1.5) x ≈ -20°.
#[test] fn catmullrom_matches_the_reference_value()
// keys 0:[0], 1:[10], 2:[30], 3:[30] all "lerp_mode": "catmullrom": sample(1.5) on X equals
// -(catmull(p0=0,p1=10,p2=30,p3=30,t=0.5)) in radians, computed in the test with the uniform
// Catmull–Rom formula 0.5*((2p1)+(-p0+p2)t+(2p0-5p1+4p2-p3)t²+(-p0+3p1-3p2+p3)t³).
#[test] fn step_is_linear()
#[test] fn loop_modes_past_the_end()
// length 1: Loop → local_time(1.25) == 0.25; Hold → 1.0; Once → 1.0 and finished(1.25).
#[test] fn length_is_the_last_bone_key_when_absent()
// keys at 0.5 and 2.0 plus a timeline key at 3.0 → length 2.0; only a key at 0 → INFINITY.
#[test] fn single_value_channels_are_constant()
// "rotation": [5, 0, 0] and "scale": 2 → every t gives (-5° rad, 0, 0) and (2,2,2).
#[test] fn bad_expressions_degrade_to_zero()
// "rotation": ["1 +", 0, 0] parses; channel X samples 0; ctx.bad has one entry whose location
// contains the animation and bone names.
#[test] fn unknown_bones_are_skipped()
#[test] fn timeline_lines_merge()
// timeline {"0.0": ["v.a = 1;", "v.b = v.a + 1;"]} with merge_multiline → one program; running
// it leaves v.b == 2.
```

- [ ] **Step 2: 跑测试，确认失败**

Run: `cargo test -p voxel-ysm --test animation`

- [ ] **Step 3: 实现**

按 spec“动画”一节解析和采样：

- **时间与通道值**：时间键是秒，排序后存储。通道值可以是数字、数字或字符串组成的数组（长度 1 或 3），也可以是 `{pre, post, lerp_mode}` 或 `{vector}`。
- **段间插值**：第 i 段从 post(i−1) 插值到 pre(i)。
- **Molang 编译**：
  - 每个字符串编译时用 `Program::constant()` 折叠成常量。
  - 编译失败的记入 `bad`，退化成 `Scalar::Const(0.)`。
- **timeline**：`merge_multiline` 为真时，用 `\n` 把多行合并成一个程序；否则逐条编译。
- **未知字段**：`start_delay`、`loop_delay`、`anim_time_update`、`override_previous_animation`、`blend_weight` 和 `sound_effects` 解析时忽略。

- [ ] **Step 4: 跑测试，确认通过**

Run: `cargo test -p voxel-ysm --test animation`

---

### Task 4: 模型包与内置默认模型

**Files:**
- Create: `crates/voxel-ysm/src/pack/mod.rs`（`Manifest`、`Pack`、`PackError`、`Diagnostics`、`read_dir`）、`pack/file.rs`（`ysm.json` 的 serde 结构）
- Create: `assets/ysm/default/`，下列文件取自 `https://github.com/YesSteveModel/YesSteveModel` 分支 `dev/1.20` 的 `src/main/resources/assets/ysm/builtin/default/`：
  - `ysm.json`（改写，见 Step 4）
  - `models/main.json`、`models/arm.json`
  - `textures/default.png`、`textures/blue.png`
  - `animations/main.animation.json`、`animations/arm.animation.json`、`animations/fp.arm.animation.json`
- Create: `assets/ysm/default/animations/horizon.animation.json`
- Test: `crates/voxel-ysm/tests/pack.rs`

**Interfaces:**
- Consumes: Task 2 的 `Geometry`；Task 3 的 `AnimationSet`、`CompileCtx`、`BadExpression`。
- Produces:
  - `pub struct Manifest`：
    - `Manifest::parse(bytes: &[u8]) -> Result<Manifest, PackError>`，只接受 `spec == 2`；
    - `fn files(&self) -> Vec<String>`，返回 `files.player` 引用的模型、动画和贴图路径（相对模型包根目录）。
  - `pub struct Properties`（typed-builder）：
    - `width_scale: f32`、`height_scale: f32`（缺省 0.7）；
    - `default_texture: Option<String>`；
    - `merge_multiline: bool`；
    - `legacy: bool`（`origin_ver` 主版本 < 3）。
  - `pub struct Pack`（typed-builder）：
    - `properties: Properties`；
    - `main: Geometry`、`arm: Option<Geometry>`；
    - `animations: AnimationSet`：合并 `files.player.animation` 中除 `fp_arm` 外的所有项，作用于 `main` 骨骼；
    - `arm_animations: AnimationSet`：`fp_arm`，作用于 `arm` 骨骼；
    - `textures: Vec<String>`、`layout: VariableLayout`。
    - `Pack::build(manifest: Manifest, files: &HashMap<String, Vec<u8>>) -> Result<(Pack, Diagnostics), PackError>`。
    - `fn texture(&self) -> &str`：取 `default_texture` 对应的路径，没有就取第一张。`default_texture` 是不带扩展名的文件名，例如 `default`。
  - `pub struct Diagnostics { pub bad: Vec<BadExpression>, pub unknown: BTreeSet<String> }`：`fn summary(&self) -> Option<String>` 有问题时返回一句话，内容为数量、前 5 处位置和全部未知名字。
  - `pub fn read_dir(root: &Path) -> Result<(Pack, Diagnostics), PackError>`。
  - `PackError` 的变体：`Json { file, source }`、`MissingFile { file }`、`Spec { found }`、`Geometry { file, source }`、`Animation { file, source }`，每个变体都带文件路径。

- [ ] **Step 1: 写失败的测试**

```rust
#[test] fn shipped_default_loads_cleanly()
// read_dir("../../assets/ysm/default") (path from CARGO_MANIFEST_DIR): Ok; diagnostics.bad is
// empty and diagnostics.unknown is empty; main skeleton finds "Head", "AllHead",
// "RightHandLocator", "LeftHandLocator"; arm skeleton finds "RightArm" and "LeftArm";
// animations contain "idle", "walk", "run", "jump", "swim", "swim_stand", "swing_hand",
// "hold_mainhand:pickaxe", "swing:knap", "hold_mainhand:knap", "hold_offhand:knap";
// properties.legacy is true; texture() == "textures/default.png".
#[test] fn missing_file_names_the_file()
// a manifest whose main model is absent from the map → Err(PackError::MissingFile { file })
// with file == "models/main.json".
#[test] fn spec_other_than_two_is_rejected()
#[test] fn summary_lists_at_most_five_locations()
// Diagnostics with 7 bad entries → summary mentions "7" and exactly 5 locations.
```

- [ ] **Step 2: 跑测试，确认失败**

Run: `cargo test -p voxel-ysm --test pack`

- [ ] **Step 3: 实现 `Manifest`、`Pack::build`、`read_dir`**

- `read_dir` 先读 `ysm.json`，再按 `files()` 读取各文件，最后调用 `build`。
- 先编译 `animations`（使用 `main` 骨骼），再编译 `arm_animations`（使用 `arm` 骨骼）。两者共用一个 `VariableLayout`。

- [ ] **Step 4: 准备默认模型**

- **下载**：用 `gh api 'repos/YesSteveModel/YesSteveModel/contents/<path>?ref=dev/1.20' -H 'Accept: application/vnd.github.raw'` 下载上面列出的文件，原样保存。
- **改写 `ysm.json`**：
  - `files.player.animation` 只保留 `main`、`arm`、`fp_arm`，再加上 `"horizon": "animations/horizon.animation.json"`；
  - 删除 `projectiles`、`vehicles`、`properties.extra_animation`、`properties.extra_animation_buttons`、`properties.extra_animation_classify`、`properties.gui_foreground`、`properties.gui_background`；
  - 删除 `authors[].avatar`；
  - `metadata.tips` 改为 `"默认模型（Default Model），由 voxel-horizon 修改"`；
  - `license` 和作者名单保留。
- **编写 `horizon.animation.json`**（`format_version` `"1.8.0"`）：

| 动画 | loop | 长度 | 骨骼与关键帧 |
|---|---|---|---|
| `hold_mainhand:knap` | `true` | — | `RightArm` rotation `[-50, 15, 0]`；`RightForeArm` rotation `[-40, 0, 0]` |
| `hold_offhand:knap` | `true` | — | `LeftArm` rotation `[-45, -15, 0]`；`LeftForeArm` rotation `[-35, 0, 0]` |
| `swing:knap` | 不写（单次播放） | 0.3 | `RightArm` rotation：0 `[-50,15,0]`，0.1 `[-95,15,0]`，0.2 `[-35,15,0]`，0.3 `[-50,15,0]`；`RightForeArm` rotation 恒为 `[-40,0,0]` |

  表里的角度是初值，到 Task 8 对照截图调整。

- [ ] **Step 5: 跑测试，确认通过**

Run: `cargo test -p voxel-ysm --test pack`
Expected: PASS。如果默认模型出现 bad 或 unknown，修的是解析器，不是模型文件。

---

### Task 5: 控制器链与姿态

**Files:**
- Create: `crates/voxel-ysm/src/controller/mod.rs`（`Animator`、`FrameInput`、`HandInput`、`Category`）、`controller/layer.rs`（单个控制器的播放与过渡）、`controller/select.rs`（主状态与手部名称查找链）
- Create: `crates/voxel-ysm/src/pose.rs`（`Pose`、`BonePose`）
- Test: `crates/voxel-ysm/tests/controller.rs`

**Interfaces:**
- Consumes: Task 1–4 的全部类型。
- Produces:
  - `pub struct HandInput`（typed-builder）：
    - `item: Option<String>`：物品 id，例如 `horizon:stone_pickaxe`；
    - `category: Option<String>`：`"pickaxe"`、`"axe"`、`"shovel"`、`"knap"`；
    - `stroke: Option<f32>`：swing 相位，0..1，`None` 表示没在挥动；
    - `using: bool`。
  - `pub struct FrameInput<'a>`（typed-builder）：`state: &'a EntityState`、`main_hand: &'a HandInput`、`off_hand: &'a HandInput`、`dt: f32`。
  - `pub struct BonePose { pub rotation: Vec3, pub position: Vec3, pub scale: Vec3 }`：相对绑定姿态的偏移，旋转单位是弧度，位置单位是格，缩放是乘数。
  - `pub struct Pose(Vec<BonePose>)`：按骨骼编号索引。
    - `Pose::local(&self, skeleton: &Skeleton, bone: u16) -> (Vec3, Quat, Vec3)`：返回骨骼局部的平移、旋转和缩放。
    - 计算方式：平移 = pivot − parent_pivot + position，旋转 = R(bind_rotation + rotation)（按 Rz·Ry·Rx 组合），缩放 = scale。
  - `pub struct Animator`：
    - `Animator::new(pack: Arc<Pack>, seed: u64) -> Animator`：主模型一份，第一人称手臂一份；
    - `fn update(&mut self, input: &FrameInput<'_>) -> &Pose`：处理主模型和 Head 叠加；
    - `fn update_arm(&mut self, input: &FrameInput<'_>) -> Option<&Pose>`：只播放 `arm_animations` 里的 `parallel0–7`，没有 `arm` 模型时返回 `None`；
    - `fn main_state(&self) -> MainState`。
  - `pub fn select_main(state: &EntityState) -> MainState`：spec 表中的规则，“有移动”的阈值为 `ground_speed > 0.3`（沿用旧系统的 `STILL`）。

- [ ] **Step 1: 写失败的测试**

用一个小模型包测试，几何体只有 `Head`（带子骨骼 `Head2`）、`RightArm`、`Body` 三个骨骼，动画按各测试的需要提供。

```rust
#[test] fn main_state_priority()
// in_water && !on_ground && ground_speed 30 → Swim; in_water && !on_ground → SwimStand;
// !on_ground → Jump; on_ground && sprinting → Run; on_ground && ground_speed 30 → Walk; else Idle.
#[test] fn missing_main_animation_plays_idle()
#[test] fn hold_lookup_prefers_item_then_category()
// animations "hold_mainhand$horizon:a" and "hold_mainhand:pickaxe": item horizon:a → the first;
// item horizon:b with category pickaxe → the second; category axe → no hold; empty hand →
// "hold_mainhand:empty" when present.
#[test] fn swing_falls_back_to_swing_hand()
// category knap, no "swing:knap" → "swing_hand" drives RightArm.
#[test] fn hold_pauses_while_swinging()
#[test] fn a_new_stroke_restarts_the_swing()
// stroke 0.9 then 0.05 on the next frame → swing local time back near 0.
#[test] fn blend_in_reaches_the_first_key_after_a_tenth()
// idle keys RightArm rot [-30,0,0]; from bind pose, after 0.05 s rotation.x ≈ half, after 0.1 s
// equals the key (X negated) within 1e-4.
#[test] fn parallel_adds_rotation_but_overrides_position()
// main sets Body rot x 10°, pos 1; parallel0 sets Body rot x 5°, pos 2 → rot 15°, pos 2 (signs
// per the internal space).
#[test] fn head_takes_view_pitch_and_clamped_yaw()
// head_pitch 20, head_yaw 120 → Head and Head2 rotation gain the pitch and a yaw clamped to 85°.
#[test] fn zero_scale_stays_finite()
// a parallel layer setting scale "!1" (0) → Pose::local gives finite values and scale 0.
#[test] fn ended_layer_fades_to_bind_in_015s()
```

- [ ] **Step 2: 跑测试，确认失败**

Run: `cargo test -p voxel-ysm --test controller`

- [ ] **Step 3: 实现**

**控制器链**：按 spec“控制器与合成”一节实现，顺序为

`pre_parallel0–7` → main → `hold_offhand` → `hold_mainhand` → swing → use → `parallel0–7` → Head。

**每层的播放状态**：当前动画、本地时间、进入过渡的起始姿态、退出过渡的剩余时间。每帧依次：

1. 推进时间。
2. 执行到期的 timeline。循环回绕前，先执行完旧一轮剩下的指令。
3. 按骨骼合成：覆盖还是叠加按规则决定；进入过渡时位置 lerp、缩放直接跳变，旋转把两端欧拉角按 ZYX 转成四元数做 nlerp，再转回欧拉角。

**各层的动画名与触发**：

| 层 | 主手 | 副手 | 触发与播放 |
|---|---|---|---|
| hold | `hold_mainhand$<item>` → `hold_mainhand:<category>`；空手用 `hold_mainhand:empty` | `hold_offhand…` | 该手 `stroke.is_some()` 或 `using` 时暂停 |
| swing | `swing$<item>` → `swing:<category>` → `swing_hand` | `swing_offhand$…` → `swing_offhand:<category>` → `swing_offhand` | `stroke` 从 `None` 变成 `Some`，或比上一帧小，就从头播放；单次播放 |
| use | `use_mainhand$<item>` → `use_mainhand:<category>` → `use_mainhand` | `use_offhand…` | 循环播放 |

**Head**：Head 组在内部空间的旋转加上 (rad(head_pitch), rad(clamp(head_yaw, ±85)), 0)。`head_pitch` 抬头为正，`head_yaw` 是视线相对身体的偏航；最终符号由 Task 6 的两条朝向测试锁定。Head 组是名字去掉数字后缀后等于 `head`（不区分大小写）的骨骼。

**Molang 环境**：动画在 `Env` 里求值。`anim_time` 是这一层的本地时间，`main` 是本帧的主状态。

- [ ] **Step 4: 跑测试，确认通过**

Run: `cargo test -p voxel-ysm && cargo clippy -p voxel-ysm --all-targets -- -D warnings`

---

### Task 6: Bevy 角色（第三人称），删除旧系统

**Files:**
- Modify: `crates/voxel-player/Cargo.toml`（Internal crates 组加 `voxel-ysm = { workspace = true }`）
- Delete:
  - `crates/voxel-player/src/avatar/rig.rs`、`clip.rs`、`playback.rs`、`shape/`、`view.rs`
  - `assets/shapes/player.shape.json`、`assets/textures/player.png`
  - `tools/texgen/avatar.py`、`tools/texgen/poses.py`
- Modify: `tools/texgen/texgen.py`：删除 `import avatar`、`import poses` 和第 45–49 行生成 player 的代码
- Create:
  - `crates/voxel-player/src/avatar/assets.rs`：`YsmPackAsset`、`YsmLoader`、`AvatarAssets`
  - `avatar/rig.rs`（新）：骨骼实体、`SkinnedMesh`、`AvatarRoot`、`Bone`、`apply_pose`
  - `avatar/context.rs`：从 ECS 组装 `EntityState` 和 `HandInput`，以及 `BodyYaw`
- Modify:
  - `avatar/state.rs`：只保留 `HeldPose` 的类别判断，改为返回 `Option<&'static str>` 类别（`STROKES` 的值改成 `"pickaxe"`、`"axe"`、`"shovel"`），删除 `AvatarInputs`、`AvatarState`、`Locomotion`、`actions`；
  - `avatar/mod.rs`：插件注册；`ArmsOverride` 改为 `ArmsOverride(Option<KnapArms>)`；
  - `crates/voxel-player/src/knapping/mod.rs`：`pose()` 返回 `Option<KnapArms>`。
- Test: 写在 `avatar/rig.rs`、`avatar/context.rs` 的 `mod tests` 中

**Interfaces:**
- Consumes: `voxel_ysm::{Manifest, Pack, Animator, FrameInput, HandInput, EntityState, Pose, Skeleton, MeshData}`。
- Produces:
  - `#[derive(Asset, TypePath)] pub(super) struct YsmPackAsset { pub pack: Arc<Pack>, pub texture: Handle<Image> }`。`YsmLoader` 负责 `ysm.json` 扩展名，流程：
    1. `Manifest::parse`；
    2. 对 `files()` 中非 png 的文件，用 `load_context.read_asset_bytes(root.join(f))` 读取；
    3. `Pack::build`；
    4. `Diagnostics::summary()` 有内容就 `tracing::warn!`；
    5. 贴图用 `load_context.loader().with_settings(nearest)` 加载。
  - `AvatarAssets { pack: Handle<YsmPackAsset>, skin: Handle<StandardMaterial>, mesh: Option<Handle<Mesh>>, inverse_bindposes: Option<Handle<SkinnedMeshInverseBindposes>> }`：在 Startup 时加载 `ysm/default/ysm.json`。材质沿用旧的设置：`perceptual_roughness: 1.`、`AlphaMode::Mask(0.5)`。
  - `pub(super) struct Bone(pub u16)`：组件，挂在每个骨骼实体上。
  - `AvatarRoot { animator: Animator }`：组件，挂在模型根上；根是玩家的子实体，缩放为 (`width_scale`, `height_scale`, `width_scale`)，旋转为身体偏航。
  - `#[derive(Component, Default)] pub(super) struct BodyYaw(pub f32)`（弧度）：`BodyYaw::follow(&mut self, look_yaw: f32, velocity: Vec3, dt: f32)`。移动时转向移动方向；静止时只在头身夹角超过 50° 时跟上，跟到夹角恰好等于 50°。
  - `pub(crate) enum KnapArms { Ready, Blow { phase: f32 } }`：knapping 的 Strike 和 Bounce 都映射为 `Blow`，phase 取原先的相位。

- [ ] **Step 1: 写失败的测试**

```rust
// avatar/rig.rs mod tests — a headless app (MinimalPlugins, AssetPlugin, TransformPlugin, Mesh,
// StandardMaterial, Image assets) with the pack built synchronously from read_dir.
#[test] fn rig_spawns_one_entity_per_bone()            // count of Bone == main skeleton len
#[test] fn reentering_the_world_attaches_once()        // despawn + respawn player → one root each
#[test] fn locators_carry_hand_grips()                 // RightHandLocator has HandGrip(Hand::Main)
#[test] fn looking_up_raises_the_head()
// Look.pitch +0.5 → Head's global forward has positive y after one update.
#[test] fn turning_left_turns_the_head_left()
// body still, look yaw +0.5 rad (left) → Head's global forward turns toward -X.
// avatar/context.rs mod tests
#[test] fn body_follows_movement_and_lags_when_still()
// moving along +X → body yaw turns to face +X; still with look yaw 30° → body unchanged;
// look yaw 80° → body turns until the gap is 50°.
#[test] fn knapping_sets_the_knap_category()           // ArmsOverride(Some(Ready)) → both hands "knap"
#[test] fn tools_map_to_categories()                   // stone pickaxe → Some("pickaxe")
```

- [ ] **Step 2: 跑测试，确认失败**

Run: `cargo test -p voxel-player --lib avatar`

- [ ] **Step 3: 实现加载与网格**

- **建网格**：pack 加载完成后，从 `pack.main.mesh` 生成 `Mesh`，包含以下属性：
  - `ATTRIBUTE_POSITION`、`ATTRIBUTE_NORMAL`、`ATTRIBUTE_UV_0`；
  - `ATTRIBUTE_JOINT_INDEX`：`VertexAttributeValues::Uint16x4([joint,0,0,0])`；
  - `ATTRIBUTE_JOINT_WEIGHT`：`[1,0,0,0]`。
- **逆绑定矩阵**：`SkinnedMeshInverseBindposes` 取 `skeleton.bind_global()` 各矩阵的逆。

- [ ] **Step 4: 实现 `rig` 与每帧更新**

- **`attach`**：
  - 遵循 `HidePlayerAvatar` 和 `HasAvatar` 的现有约定。
  - 按深度优先顺序生成骨骼实体（`Bone`、`Name`、`Transform`）；`RightHandLocator` 和 `LeftHandLocator` 插入 `HandGrip`。模型没有挂点时，`HandGrip` 依次退到 `RightHand`/`LeftHand`、`RightArm`/`LeftArm` 骨骼。
  - 在根上挂 `Mesh3d`、`MeshMaterial3d`、`SkinnedMesh { inverse_bindposes, joints }` 和 `NoFrustumCulling`（Bevy 按绑定姿态算包围盒，动起来的部件会被误裁）。
  - 根上的 `Animator` 用 `Animator::new(Arc::clone(&asset.pack), seed)` 创建。
- **`AvatarRoot::animate`**（Update，在 `PlayerSet::Interact` 之后）：
  1. `context` 组装 `EntityState`：
     - `ground_speed` = 水平速度（格/秒）；
     - `head_pitch` = degrees(look.pitch)；
     - `life_time` 用 `Time<Virtual>`；
     - `head_yaw` = look_yaw − body_yaw 换算成度；
     - `jumping` = `MoveIntent::jump`；`swimming` = 在水中、未着地且有水平移动；
     - `time_of_day` = ((`DayTime::ticks` % 24000) / 24000 + 0.25) 取小数部分（Bedrock 约定：午夜 0，日出 0.25）；
     - `has_mainhand`/`has_offhand` 取 `Inventory::held`；`swinging`、`swing_time`、`attack_time` 取主手的 swing 相位。
  2. `context` 组装两只手的 `HandInput`：
     - swing 相位取 `HandSwing::phase`，或者该手 `HandGesture` 的相位；
     - 打制时类别为 `"knap"`；处于 `Blow` 时，`stroke` 取 Blow 的 phase。
  3. 调用 `update`。
  4. 用 `Pose::local` 写回各 `Bone` 的 `Transform`。
- **旧系统的移除**：删除 `AvatarRoot::look`、`PitchShare`、`SkinMesh::follow_view` 及其注册。
- **示例**：`crates/voxel-game/examples/avatar` 去掉对旧类型的引用，场景和截图流程不变。

- [ ] **Step 5: 跑测试**

Run: `cargo test -p voxel-player && cargo clippy --workspace --all-targets -- -D warnings && ruff check tools/texgen && python3 tools/texgen/texgen.py && git status --short assets/textures`
Expected: 全部通过；texgen 不再生成 `player.png`，其他贴图没有变化。

---

### Task 7: 第一人称手臂与手持物

**Files:**
- Create: `crates/voxel-player/src/avatar/first_person.rs`：`FirstPersonArms`、`ArmMotion`
- Modify: `avatar/rig.rs`：按视角切换主模型的可见性
- Modify: `avatar/held.rs`：挂点处的物品局部变换
- Test: `first_person.rs` 的 `mod tests`；`crates/voxel-player/tests/held.rs`（按需更新）

**Interfaces:**
- Consumes: Task 6 的 `AvatarAssets`、`Bone`、`AvatarRoot`、`KnapArms`。
- Produces:
  - `FirstPersonArms`：组件，挂在 `PlayerCamera` 的子实体上。`arm.json` 的全部骨骼生成为它的后代（带 `Bone`），`RightArm`、`LeftArm` 直接挂在它下面，不经过它们的祖先骨骼；挂点带 `HandGrip`。整个手臂模型只有**一个** `SkinnedMesh`（`pack.arm` 的网格，`joints` 为全部手臂骨骼），同样加 `NoFrustumCulling`。
  - `ArmMotion::transform(hand: Hand, swing: Option<f32>, equip: f32, knap: Option<KnapArms>) -> Mat4`：手臂子树根在相机空间里的变换。
  - `const LOCATOR_ITEM: Transform`：挂点到物品的固定变换 = 平移(0, −1/16, −0.1) · 绕 X 转 −90°。挂点自身的 pivot 平移已经包含在骨骼 Transform 里。

- [ ] **Step 1: 写失败的测试**

```rust
#[test] fn views_swap_the_visible_model()
// PlayerView::First + CameraMode::Player → AvatarRoot hidden (or shadow-only), FirstPersonArms
// visible; Rear → the opposite; toggling back and forth twice keeps both states right.
#[test] fn main_model_keeps_animating_in_first_person()  // Animator time advances while hidden
#[test] fn swing_arc_returns_home()
// ArmMotion::transform(Main, Some(0.0), 0, None) == ArmMotion::transform(Main, None, 0, None)
// within 1e-5; Some(0.5) differs.
#[test] fn off_hand_mirrors_the_main_hand()             // x of the translation flips sign
#[test] fn left_arm_shows_only_with_an_off_hand_item()  // empty off hand → LeftArm scale 0
#[test] fn held_item_sits_under_the_arm_locator()       // HeldModel's parent is the arm's grip
```

- [ ] **Step 2: 跑测试，确认失败**

Run: `cargo test -p voxel-player --lib first_person`

- [ ] **Step 3: 实现**

- **视角切换**：`PlayerView::through_eyes(CameraMode)` 为真时，隐藏主模型。
  - 先查 Bevy 0.20 是否能让实体只投影、不渲染（RenderLayers 加上光源的阴影图层）。能就用这种方式；不能就直接设为 `Visibility::Hidden`，并在代码注释和交付说明里写明。
- **手臂的相机空间变换**：移植原版的第一人称手臂公式。
  - 原版公式：`f = ±1`（主手为 +），`p` 为挥动相位，`s = sqrt(p)`。
  - 依次乘：
    - T(f·(−0.3·sin(sπ) + 0.64), 0.4·sin(2sπ) − 0.6 − 0.6·equip, −0.4·sin(pπ) − 0.72)
    - Ry(f·45°) · Ry(f·70°·sin(sπ)) · Rz(f·−20°·sin(p²π))
    - T(f·−1, 3.6, 3.5)/16 · Rz(f·120°) · Rx(200°) · Ry(f·−135°) · T(f·5.6, 0, 0)/16
  - 再乘 YSM 的适配：T(±0.25, 1.8, 0) · S(−1, −1, 1)。
  - 最后整体缩放 `height_scale`，转换到 Bevy 的相机空间（−Z 朝前）。
  - 偏移不对时，只能在 `ArmMotion` 的常量上调整，到 Task 8 对照截图确认。
- **equip**：换物品时 0.15 s 内从 1 降到 0。
- **打制**：
  - `Ready`：左手 T(−0.2, −0.45, −0.5)，右手 T(0.25, −0.35, −0.55)。
  - `Blow`：右手在 phase 0–0.4 内抬高 0.12，在 0.4–1 内下砸回原位。
- **第一人称手臂的 `parallel`**：用 `update_arm` 的姿态写到手臂骨骼上。`RightArm`/`LeftArm` 的 Transform = `ArmMotion::transform(…)` × `Pose::local(该骨骼)`，其余骨骼直接用 `Pose::local`。
- **左臂显隐**：右臂始终显示；左臂只在副手持物或打制时显示（左臂及其后代的骨骼缩放设为 0 即可隐藏，网格不用拆）。
- **手持物**：`HeldModel::follow` 照常在每个 `HandGrip` 下生成物品，物品 Transform = `LOCATOR_ITEM` × 原有的 `display.hand` 姿态（副手镜像）。第一人称和第三人称的挂点各有一份物品，显隐跟随各自的模型。

- [ ] **Step 4: 跑测试，确认通过**

Run: `cargo test -p voxel-player && cargo clippy --workspace --all-targets -- -D warnings`

---

### Task 8: 实机验证、调姿与性能

**Files:**
- Modify: `assets/ysm/default/animations/horizon.animation.json`（调角度）
- Modify: `avatar/first_person.rs` 的常量（调位置）
- Modify: `crates/voxel-game/examples/avatar/main.rs`（补充截图：后视角的 idle、walk、swim、挖掘，第一人称低头，打制）

- [ ] **Step 1: 跑示例并截图**

Run: `cargo run --release -p voxel-game --example avatar -- /tmp/ysm-shots`，在当前桌面运行。
Expected: 每个场景都生成一张 PNG。

- [ ] **Step 2: 逐张对照截图**

逐张检查，有问题就调参数后重跑示例：

- 后视角：动作自然，手持物在手心；
- 第一人称低头：看不到身体；手臂在右下角，挥动弧线合理；
- 打制：双手托石，右手下砸。

- [ ] **Step 3: 测性能**

Run: 按 `docs/superpowers/specs/2026-12-10-performance-design.md` 的方法，在最高画质下测帧时间；用 tracing span 或 `Instant` 统计 `AvatarRoot::animate` 的耗时。
Expected: 帧时间不高于改动前的 9.3 ms 加测量噪声；`animate` 每帧不超过 0.2 ms。

- [ ] **Step 4: 全量检查**

Run: `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo fmt --check && ruff check tools/texgen`
Expected: 全部通过。之后向用户展示截图和性能数据，由用户决定是否提交。
