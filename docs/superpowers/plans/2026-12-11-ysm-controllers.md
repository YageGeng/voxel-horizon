# YSM 自定义动画控制器 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让模型的 Bedrock 控制器文件和 `@player_ctrl_<槽位>.molang` 代码式控制器按 YSM 2.6.5 语义驱动身体动画。

**Architecture:** `Animator` 的写死层改为按 YSM 顺序的槽位表 `Vec<Slot>`，每个槽位的选择器是内置逻辑、Bedrock 状态机或 Molang 程序，播放仍由 `Layer` 完成（`Layer` 扩展为可配置过渡、可在同一状态内叠加）。控制器在 `Pack::build` 时解析成定义（名字、状态、动画都解析成编号），运行状态放在每个 `Animator` 的槽位里。

**Tech Stack:** Rust，serde_json，现有的 voxel-ysm Molang 与 `Layer`。

**Spec:** `docs/superpowers/specs/2026-12-11-ysm-controllers-design.md`

## Global Constraints

- 槽位顺序：`pre_parallel_*` → `pre_main_*` → main → `post_main_*` → `pre_hold_*` → hold_offhand → hold_mainhand → `post_hold_*` → `pre_swing_*` → swing → `post_swing_*` → `pre_use_*` → use → `post_use_*` → `parallel_*`；组内按名字字符串排序。
- 名字匹配不做规范化：组 `^player\.<组>(_.+)?$`；parallel `^player\.(pre_)?parallel_.+$`；固定槽位 `player.main`、`player.hold_mainhand`、`player.hold_offhand`、`player.swing`、`player.use`。
- 优先级：Bedrock > 代码式 > 内置；Bedrock 在 `ysm-builtin` 状态时本帧交给下一级。
- 代码式返回值取整：2 继续、3 停止、4 暂停、其他回退内置（组槽位回退即停止）；`ctrl.loop/play_once/hold_on_last_frame` = 10/11/12；`ctrl.state_continue/stop/pause/bypass` = 2/3/4/5。
- `initial_state` 缺省 `"default"`；子控制器最多嵌套 5 层；`blend_transition` 数字为线性秒数，对象为“时间 → 旧姿态权重”分段线性，缺省或少于 2 点为立即。
- 不做：声音、粒子、`fn.*`、模组槽位与判断（读 0）、`#tag`（恒假）、手臂控制器、`blend_via_shortest_path`。
- 每帧不分配内存；状态、转换、Bedrock 动画名在加载时解析成编号；代码式 `set_animation` 只在名字变化时查找。
- AGENTS.md：超过 3 个字段的结构体用 typed-builder（`Option` 字段 `#[builder(default)]`）；每个新函数英文文档注释；测试只在 `tests/` 或 `#[cfg(test)] mod tests`；tracing 宏写全路径；`Arc::clone(&x)`；同一上下文用结构体持有而不是层层传参。
- 社区模型只在本机 `~/.local/share/voxel-horizon/models`，不进仓库；测试用内联 JSON 构造的小模型。

## Review Focus

- 控制器引用的动画只存在于默认补全里（模型缺、默认模型有）：应能播放——Task 3 测试 `bedrock_plays_completed_animations`。
- 一帧内状态连续跳转形成回环（A 空 → B 空 → A）：停在回环前一个状态，不死循环——Task 3 测试 `empty_state_cycle_stops`。
- 代码式控制器每帧调用 `set_animation` 同一名字：动画不重新开始——Task 4 测试 `coded_same_animation_keeps_playing`。
- 控制器替换了 main 槽位时 roulette 的 extra 动画仍能播放：extra 仍替代 main 槽位输出——Task 3 测试 `extra_plays_over_a_main_controller`。
- 槽位之外（普通动画关键帧里）调用 `ctrl.set_animation`：无效果、不出错——Task 4 测试 `actions_outside_a_slot_do_nothing`。

---

### Task 1: 槽位表重构（行为不变）

**Files:**
- Create: `crates/voxel-ysm/src/controller/slot.rs`（`SlotKey`、`Group`、`Slot`、内置选择器）
- Modify: `crates/voxel-ysm/src/controller/mod.rs`（`Animator` 改用 `slots: Vec<Slot>`；删掉 `pre_parallel`、`main`、`extra`、`holds`、`swing`、`use_main`、`parallel` 字段）
- Modify: `crates/voxel-ysm/src/controller/layer.rs`（`Transition`、`Layer::done`）
- Test: `crates/voxel-ysm/tests/controller.rs`

**Interfaces:**
- Produces（`voxel_ysm::controller::slot`，`pub`）：
  - `pub enum Group { PreParallel, PreMain, Main, PostMain, PreHold, HoldOffhand, HoldMainhand, PostHold, PreSwing, Swing, PostSwing, PreUse, Use, PostUse, Parallel }`，`derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)`，变体顺序即执行顺序。
  - `pub struct SlotKey { pub group: Group, pub name: String }`，`derive(Ord…)` 按 `(group, name)` 排序；`name` 是去掉 `player.` 的完整槽位名（如 `post_main_car_hood`、`parallel_5`、`main`）。
  - `impl SlotKey { pub fn parse(controller: &str) -> Option<Self> }`：按 Global Constraints 的正则规则；`pub fn of_event(event: &str) -> Option<Self>`：把 `_ctrl_` 换成 `.` 后调用 `parse`。
  - 自动 parallel：动画 `parallelN`/`pre_parallelN`（N=0..7）的槽位键为 `parallel_N`/`pre_parallel_N`，因此控制器 `player.parallel_N` 会替换它。
  - `layer.rs`：`pub(super) enum Transition { Instant, Linear(f32), Curve(Arc<[(f32, f32)]>) }`，方法 `fn progress(&self, elapsed: f32) -> Option<f32>`（`None` 表示过渡已结束；Curve 返回 `1 - 旧权重`）；`Layer::new(transition: Transition, additive: bool, force_loop: bool)`；`Layer::start` 接受可选的覆盖过渡 `Option<&Transition>`；`pub(super) fn done(&self) -> bool`（循环跑完第一轮、hold 到末帧、单次结束或什么都没播）。
- 内置选择器 `enum Builtin { Main, Hold(Side), Swing, Use, Parallel(Found), Empty }`；`Slot { key: SlotKey, builtin: Builtin, layer: Layer }`，main 槽位另有 `extra: Layer`。

- [x] **Step 1: 写失败的测试**

```rust
/// Controller names map to slots exactly as YSM matches them, and slots sort in run order.
#[test]
fn slot_names_and_order() {
    use voxel_ysm::controller::slot::{Group, SlotKey};
    let key = |name: &str| SlotKey::parse(name).map(|k| (k.group, k.name));
    assert_eq!(key("player.post_main"), Some((Group::PostMain, "post_main".into())));
    assert_eq!(key("player.post_main_car_hood"), Some((Group::PostMain, "post_main_car_hood".into())));
    assert_eq!(key("player.parallel_5"), Some((Group::Parallel, "parallel_5".into())));
    assert_eq!(key("player.main"), Some((Group::Main, "main".into())));
    for ignored in ["#player.post_main2", "player.post_main2", "controller.animation.player.parallel_0", "player.walk"] {
        assert_eq!(key(ignored), None, "{ignored}");
    }
    assert_eq!(SlotKey::of_event("player_ctrl_pre_main").map(|k| k.group), Some(Group::PreMain));
    let mut keys: Vec<_> = ["player.parallel_1", "player.post_main_b", "player.main", "player.post_main_a", "player.pre_parallel_0"]
        .into_iter().filter_map(SlotKey::parse).collect();
    keys.sort();
    let names: Vec<_> = keys.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["pre_parallel_0", "main", "post_main_a", "post_main_b", "parallel_1"]);
}
```

- [x] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-ysm --test controller slot_names_and_order`
Expected: 编译失败（没有 `controller::slot`）。

- [x] **Step 3: 实现 `SlotKey`，并把 `Animator` 改为槽位表**

- `Animator::new` 按 `Group` 顺序建好内置槽位：自动 pre_parallel、main（`Transition::Linear(BLEND_IN)`，force_loop）、hold_offhand、hold_mainhand、swing（`Transition::Instant`）、use（Linear，force_loop）、自动 parallel（additive）。
- `update` 按槽位顺序逐个 tick；每个内置选择器的请求与暂停条件与现在的代码逐一相同（main 在 extra 播放时暂停；hold 在该手挥动或使用时暂停；副手 hold 在主手 hold 之前；swing 由本帧新开始挥动的手决定；use 仅主手）。
- `play_extra`、`stop_extra`、`extra_playing` 改为操作 main 槽位的 `extra` 层。

- [x] **Step 4: 运行全部测试**

Run: `cargo test -p voxel-ysm && cargo test -p voxel-player`
Expected: 全部通过（现有测试一个不改）。

### Task 2: 加载控制器

**Files:**
- Create: `crates/voxel-ysm/src/controller/bedrock.rs`（定义：`BedrockController`、`State`、`StateAnimation`、`Next`）
- Modify: `crates/voxel-ysm/src/pack/file.rs`（`PlayerFile.animation_controllers: Vec<String>`）
- Modify: `crates/voxel-ysm/src/pack/mod.rs`（`Manifest::files` 含控制器文件；`Manifest::read_json` 也读 `.molang`；`Pack.controllers`；`Diagnostics.controllers`，进入 `summary()`）
- Modify: `crates/voxel-ysm/src/library/source.rs`（`Source::list`）
- Modify: `crates/voxel-player/src/avatar/library.rs`、`crates/voxel-ysm/examples/ysm_report.rs`（读文件时带上 `functions/`）
- Test: `crates/voxel-ysm/tests/pack.rs`、`crates/voxel-ysm/tests/library.rs`

**Interfaces:**
- Produces：
  - `Source::list(&self, dir: &str) -> Result<Vec<String>, LibraryError>`：`dir` 下（不递归）文件的模型内相对路径，排好序；目录不存在为空。
  - `Manifest::files_in(&self, source: &Source) -> Result<Vec<String>, LibraryError>`：`files()` 加上 `source.list("functions")` 中的 `.molang`；`LoadedPack::read`、`ysm_report`、`Manifest::read_json` 都改用它。
  - `pub struct Controllers { pub slots: Vec<ControllerSlot>, pub named: HashMap<String, Arc<BedrockController>> }`（`named` 供子控制器按全名查找）；`pub struct ControllerSlot { pub key: SlotKey, pub bedrock: Option<Arc<BedrockController>>, pub coded: Option<Arc<Program>> }`，按 `key` 排序；`Pack.controllers: Controllers`。
  - `BedrockController { initial: Option<usize>, states: Vec<State> }`；`State { animations: Vec<StateAnimation>, transitions: Vec<(Arc<Program>, Next)>, on_entry: Option<Arc<Program>>, on_exit: Option<Arc<Program>>, blend: Transition, kind: StateKind }`；`StateAnimation { found: Option<Found>, condition: Option<Arc<Program>> }`；`enum StateKind { Plain, Builtin, Entry(String) }`；`Next = usize`（目标状态编号）。
  - `Diagnostics.controllers: Vec<String>`：每条一句英文原因。

- [x] **Step 1: 写失败的测试**（`tests/pack.rs`，用现有的内联小模型构造方式，`ysm.json` 带 `animation_controllers: ["c.json"]`，`functions/` 用文件表模拟）

新增测试辅助 `fn with_controllers(controllers: &str, functions: &[(&str, &str)]) -> (Pack, Diagnostics)`：沿用本文件的 `manifest`/`geometry`/`turns` 写法，模型有 `Head` 骨骼与 `idle`、`walking` 两段动画，`ysm.json` 的 `files.player` 带 `"animation_controllers": ["c.json"]`，`c.json` 内容为 `controllers`，`functions` 中每项是（模型内路径，源码）。

```rust
/// Controllers attach to slots by name; unmatched ones and broken references are reported.
#[test]
fn controllers_attach_to_slots() {
    let controllers = r#"{"format_version":"1.10.0","animation_controllers":{
        "player.post_main":{"states":{
            "default":{"animations":["idle"],"transitions":[{"walking":"q.ground_speed > 1"}]},
            "walking":{"animations":["walking","nope"]},
            "child":{"animations":[]},
            "via":{"transitions":[{"ysm-entry-sub":"1"}]},
            "ysm-entry-sub":{}}},
        "player.post_main.sub":{"states":{"default":{"animations":["idle"]}}},
        "#player.post_main2":{"states":{"default":{}}},
        "player.parallel_5":{}}}"#;
    let functions = [("functions/x@player_ctrl_pre_main.molang", "return ctrl.state_continue;")];
    let (pack, diagnostics) = with_controllers(controllers, &functions);
    let names: Vec<_> = pack.controllers.slots.iter().map(|s| s.key.name.as_str()).collect();
    assert_eq!(names, ["pre_main", "post_main", "parallel_5"]);
    let post = pack.controllers.slots[1].bedrock.as_ref().expect("bedrock post_main");
    assert_eq!(post.initial, Some(0));
    assert!(pack.controllers.slots[0].coded.is_some());
    assert!(pack.controllers.slots[2].bedrock.as_ref().is_some_and(|c| c.initial.is_none()));
    let report = diagnostics.controllers.join("\n");
    assert!(report.contains("#player.post_main2"), "{report}");
    assert!(report.contains("nope"), "the missing animation is named: {report}");
    assert!(!report.contains("player.post_main.sub"), "a referenced child is not unmatched: {report}");
}
```

另在 `tests/library.rs` 加 `listing_reads_folders_and_zips`：文件夹与 zip 各有 `functions/a@player_ctrl_main.molang`、`functions/b.molang`，`Source::list("functions")` 返回两者（排序），不存在的目录返回空。

- [x] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-ysm --test pack controllers_attach_to_slots --test library listing_reads`
Expected: 编译失败。

- [x] **Step 3: 实现解析与装载**

- 动画名查找在 `Pack::build` 里、默认补全之后进行（`self.animations.get_key_value`），找不到记诊断、`found = None`。
- 转换目标不存在：该转换丢弃并记诊断。`blend_transition` 数字 → `Linear`，对象 → 按时间排序的 `Curve`，其余 → `Instant`。
- 组槽位来源：Bedrock 控制器名（`SlotKey::parse`）与函数文件事件名（`SlotKey::of_event`），合并到同一 `ControllerSlot`；同事件多个文件取文件名排序第一个，其余记诊断。
- 未挂槽位、且没有被任何 `ysm-entry-<子名>` 引用为 `<父名>.<子名>` 的控制器记诊断。

- [x] **Step 4: 运行**

Run: `cargo test -p voxel-ysm && cargo test -p voxel-player`
Expected: 全部通过。

### Task 3: Bedrock 状态机运行

**Files:**
- Modify: `crates/voxel-ysm/src/controller/bedrock.rs`（运行状态 `BedrockRun`）
- Modify: `crates/voxel-ysm/src/controller/slot.rs`（槽位选择器先 Bedrock）
- Modify: `crates/voxel-ysm/src/controller/layer.rs`（同一状态内叠加）
- Modify: `crates/voxel-ysm/src/molang/builtin.rs`、`mod.rs`（`q.all_animations_finished`、`q.any_animation_finished`、`ctrl.playing_extra_animation` 读 `Env::ctrl`）
- Test: `crates/voxel-ysm/tests/controller.rs`

**Interfaces:**
- Consumes: Task 2 的 `Controllers`、`BedrockController`、`State`；Task 1 的 `Slot`、`Transition`、`Layer::done`。
- Produces：
  - `molang::CtrlView { pub all_finished: bool, pub any_finished: bool, pub extra_playing: bool }`（`Clone, Copy, Default`）；`Env` 新字段 `#[builder(default)] pub ctrl: CtrlView`，槽位在求值它的程序前写入。
  - `BedrockRun { state: Option<usize>, layers: Vec<Layer>, child: Option<Box<BedrockRun>> }`，`fn tick(&mut self, def: &BedrockController, named: &HashMap<String, Arc<BedrockController>>, depth: u8, frame: &mut Frame, work: &mut Pose) -> Outcome`；`enum Outcome { Played, Builtin(Option<Transition>) }`。
- 同一状态多段动画：第一段写到某骨骼通道时覆盖下层，同状态里后续动画再写同一通道时旋转、位移相加，缩放相乘。实现为 `Layer::tick` 接受一个本状态共享的 `&mut Vec<u8>`（每骨骼已写通道的位标记），每帧开始清零。

- [x] **Step 1: 写失败的测试**（`Rig` 扩展为可传入控制器文件与函数文件的版本 `Rig::with_controllers(animations, controllers_json, functions: &[(&str, &str)])`）

```rust
/// A post_main controller walks between states in declared order and plays each state's
/// animations, overriding what main wrote.
#[test]
fn bedrock_states_follow_transitions() { /* default→moving when q.ground_speed>1; moving plays
    hold("Head",30) and back to default when q.ground_speed<1; idle main holds Head at 10.
    Standing: Head 10. Walk 3: after run(0.5) Head 30. Stop: after run(0.5) Head 10. */ }

/// on_exit of the old state runs before on_entry of the new one.
#[test]
fn bedrock_entry_and_exit_order() { /* on_exit "v.log = v.log * 10 + 1;", on_entry
    "v.log = v.log * 10 + 2;" → after one transition v.log == 12. */ }

/// Chained empty states that loop back stop before repeating instead of spinning.
#[test]
fn empty_state_cycle_stops() { /* a→b→a all empty with true transitions; update returns
    and the controller rests on b. */ }

/// A false condition mutes its animation without stopping its clock.
#[test]
fn false_condition_mutes() { /* state plays {"turn": "v.on"} where turn ramps Head 0→90 over
    1 s; with v.on=0 for 0.5 s then v.on=1, Head ≈ 45 at once. */ }

/// Animations of one state add their rotation where they overlap.
#[test]
fn state_animations_add() { /* hold("Head",10) and hold("Head",20) in one state → Head 30;
    a bone only the second writes replaces main's value. */ }

/// Keyframed blend_transition follows the old-pose weight curve; a number is linear.
#[test]
fn blend_transition_curves() { /* {"0.0":1,"0.1":0.5,"0.2":0} from Head 0 to 40: at 0.1 s
    Head ≈ 20; number 0.2 at 0.1 s also ≈ 20; missing → 40 at once. */ }

/// ysm-builtin hands the slot to the built-in main for the frame; ysm-entry runs a child.
#[test]
fn builtin_and_entry_states() { /* player.main controller in ysm-builtin → main's idle plays;
    switching to a state "ysm-entry-sub" plays player.main.sub's animation. */ }

/// all/any_animation_finished see the state's applicable animations.
#[test]
fn animations_finished_queries() { /* state with a 0.2 s play_once animation transitions on
    q.all_animations_finished; after run(0.3) it has moved on. */ }

/// The built-in model's completed animations are playable from a controller.
#[test]
fn bedrock_plays_completed_animations() { /* pack built with a Fallback holding "walk_slow";
    the model's controller references walk_slow and plays it. */ }

/// Roulette extra animations still stand in for a main slot taken by a controller.
#[test]
fn extra_plays_over_a_main_controller() { /* player.main controller playing hold("Head",10);
    play_extra("extra1") holding Head 50 → Head 50. */ }
```

每个测试按注释写全：断言用现有的 `near(rig.pitch(...), …)` 和 `rig.animator.variable(...)`。

- [x] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-ysm --test controller`
Expected: 新测试失败（控制器不运行）。

- [x] **Step 3: 实现**

- 每帧：先按声明顺序检查转换（目标状态无动画时继续检查，遇到已访问状态停在其前一个）；切换时依次 `on_exit`、`on_entry`、新状态各层 `start`（过渡用新状态的 `blend`）；再逐段动画 tick，条件为假的层 `paused`。
- `ysm-builtin`：返回 `Outcome::Builtin(Some(state.blend))`，槽位改用代码式或内置并把该过渡作为其起始过渡。
- `ysm-entry-<子名>`：查 `named["<父名>.<子名>"]`，`depth` 达到 5 时不运行。
- `CtrlView`：`all_finished`/`any_finished` 由上一帧当前状态里条件为真的层的 `done()` 计算（无适用动画时都为真）；`extra_playing` 由 main 槽位的 extra 层给出。

- [x] **Step 4: 运行**

Run: `cargo test -p voxel-ysm && cargo test -p voxel-player`
Expected: 全部通过。

### Task 4: 代码式控制器与 `ctrl.*` 动作和判断

**Files:**
- Create: `crates/voxel-ysm/src/controller/coded.rs`（`CodedRun`）
- Modify: `crates/voxel-ysm/src/molang/parser.rs`、`eval.rs`、`builtin.rs`、`mod.rs`（`Expr::Action`、`Expr::HandTest`、常量、`Env::actions`、`Env::hands`）
- Modify: `crates/voxel-ysm/src/controller/slot.rs`（槽位选择器第二级）
- Test: `crates/voxel-ysm/tests/controller.rs`、`crates/voxel-ysm/tests/molang.rs`

**Interfaces:**
- Produces：
  - `pub struct Actions { pub animation: Option<(Arc<str>, Option<LoopMode>)>, pub reload: bool, pub reset: bool, pub transition: Option<f32> }`（typed-builder）；`Env` 新字段 `#[builder(default, setter(strip_option))] pub actions: Option<&'a mut Actions>`。
  - `Env` 新字段 `#[builder(default, setter(strip_option))] pub hands: Option<[&'a HandInput; 2]>`（主手、副手）。
  - 解析：`ctrl.set_animation(<字符串字面量>[, 表达式])`、`ctrl.indicate_reload()`、`ctrl.reset()`、`ctrl.set_beginning_transition_length(表达式)` → `Expr::Action(Action, Vec<Expr>)`；名字参数不是字面量时该调用不做任何事并记 unknown。`ctrl.hold|use|swing(<字面量手>, <字面量过滤>)` → `Expr::HandTest(HandTest)`；`HandTest { verb: Verb, hand: Side, filter: Filter }`，`Filter { Item(String), Category(String), Empty, Tag }`。
  - 常量：`ctrl.state_continue/stop/pause/bypass` 2/3/4/5，`ctrl.loop/play_once/hold_on_last_frame` 10/11/12。读 0 且不报 unknown：`ctrl.armor`、`ctrl.tac_hold_gun`、`ctrl.parcool_state`、`ctrl.carryon_is_princess`、`ctrl.slashblade_animation`、`ctrl.bcombat_attack_animation`。
  - `CodedRun { layer: Layer, wanted: Option<(Arc<str>, Option<LoopMode>)>, reload: bool }`，`fn tick(...) -> Outcome`（同 Task 3 的 `Outcome`）。

- [x] **Step 1: 写失败的测试**

```rust
/// A pre_main function picks the walk animation and keeps it; stop, pause and bypass behave
/// as YSM's return codes.
#[test]
fn coded_controller_returns() { /* functions/w@player_ctrl_pre_main.molang:
    "ctrl.set_animation('lean'); return v.code;" with lean holding Head 40.
    v.code = 2 → Head 40; 4 → Head keeps main's 10 (muted); 3 → fades to 10;
    5 → slot falls back (pre_main has no built-in) → 10. */ }

/// Asking for the same animation every frame does not restart it; indicate_reload does.
#[test]
fn coded_same_animation_keeps_playing() { /* ramp animation 0→90 over 1 s, requested every
    frame; after run(0.5) Head ≈ 45; with ctrl.indicate_reload() each frame Head stays ≈ 0. */ }

/// The beginning transition length applies to the next animation.
#[test]
fn coded_transition_length() { /* set_beginning_transition_length(0.2) then set_animation of
    Head 40 from 0: at 0.1 s Head ≈ 20. */ }

/// Actions outside a controller's program change nothing.
#[test]
fn actions_outside_a_slot_do_nothing() { /* an idle timeline key "ctrl.set_animation('x');"
    compiles, runs and Head stays at idle's value. */ }

/// The walking model with an empty walk moves its legs through its pre_main function.
#[test]
fn coded_walk_replaces_empty_walk() { /* walk is {"loop":true}; pre_main function:
    "ctrl.walk ? { ctrl.set_animation('real_walk'); return ctrl.state_continue; };"
    real_walk holds RightArm (stand-in for a leg) at 25 → walking: 25; idle: 0. */ }
```

`tests/molang.rs`：`hand_tests_match_items_and_categories`：主手 `item=horizon:flint_pickaxe, category=pickaxe`，副手空：`ctrl.hold('mainhand', '$horizon:flint_pickaxe')` 1、`ctrl.hold('MainHand', ':pickaxe')` 1、`ctrl.hold('offhand', 'empty')` 1、`ctrl.hold('mainhand', '#minecraft:tools')` 0、`ctrl.swing('mainhand', ':pickaxe')` 0（未挥动）、`ctrl.armor('chest', 'x')` 0 且 unknown 为空。

- [x] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-ysm --test controller --test molang`
Expected: 新测试失败。

- [x] **Step 3: 实现**

- 槽位顺序：Bedrock（非 `ysm-builtin`）→ 代码式 → 内置；代码式求值时 `Env.actions = Some(&mut actions)`、`Env.hands` 为两手输入，结束后按返回码处理：2 播放 `actions.animation`（名字变化或 `reload` 时才在 `pack.animations` 查找并 `start`，`transition` 作为本次起始过渡），3 `stop`，4 `paused`，其他回退内置（组槽位为停止）；`reset` 立即清空层、不淡出。
- `Env.hands` 在 `Animator::update` 中由 `FrameInput` 的两手提供，所有 body 程序可读 `ctrl.hold/use/swing`；`use` 要求该手 `using`，`swing` 要求该手 `stroke.is_some()`。

- [x] **Step 4: 运行**

Run: `cargo test -p voxel-ysm && cargo test -p voxel-player && cargo clippy --workspace --all-targets -- -D warnings`
Expected: 全部通过，无警告。

### Task 5: 动画的 `blend_weight`

**Files:**
- Modify: `crates/voxel-ysm/src/animation/mod.rs`（`Animation.blend_weight: Option<Arc<Program>>`）、`parse.rs`（编译 `blend_weight`：数字或字符串表达式）
- Modify: `crates/voxel-ysm/src/controller/layer.rs`（采样乘权重）
- Test: `crates/voxel-ysm/tests/controller.rs`

**Interfaces:**
- Consumes: `Layer::sample`。
- Produces: 每帧求值一次权重 `w`；旋转、位移乘 `w`，缩放为 `1 + (s - 1) * w`。

- [x] **Step 1: 写失败的测试**

```rust
/// blend_weight scales an animation's output toward zero.
#[test]
fn blend_weight_scales_output() { /* idle with "blend_weight": "v.w" holding Head 40; v.w=0.5 →
    Head 20; v.w=0 → Head 0. A parallel with "blend_weight": 0.25 adds 10 for a 40° hold. */ }
```

- [x] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-ysm --test controller blend_weight_scales_output`
Expected: FAIL（Head 40）。

- [x] **Step 3: 实现**，**Step 4: 运行** `cargo test -p voxel-ysm`，Expected: 通过。

### Task 6: 检查报告与验收

**Files:**
- Modify: `crates/voxel-ysm/examples/ysm_report.rs`（每个模型列出生效的槽位：`controllers: post_main(bedrock), pre_main(coded) …`）

- [x] **Step 1: 跑报告**

Run: `cargo run -q --release -p voxel-ysm --example ysm_report -- ~/.local/share/voxel-horizon/models > /tmp/ysm-report-ctrl.txt`
Expected: 11 个用控制器的模型都列出生效槽位；控制器诊断只剩不合命名规则的名字（如 `#player.post_main2`、`controller.animation.player.parallel_0`）与缺失动画（逐条核对是否作者问题）。

- [x] **Step 2: 实机截图**

Run：对 25 个模型逐个 `cargo run -q --release -p voxel-game --example avatar_preview -- /tmp/vh-ctrl/<id> --models=$HOME/.local/share/voxel-horizon/models --wear=<id> tp-walk tp-idle-front`，拼成总览图。
Expected：25 个模型行走时腿都在动（重点 `wine_fox/15_kluonoa`、`wine_fox/16_tactics`）；不出现新的异常姿态。
结果：25 个模型行走时腿都在动；花嫁酒狐 `tp-walk-back` 播放 `walkBack`。圣女酒狐拉弓需要弓和物品使用，游戏尚无，留待后续验证。

- [x] **Step 3: 全量检查**

Run: `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && pre-commit run --all-files`
Expected: 全部通过。提交等用户说。
