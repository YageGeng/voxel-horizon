# YSM 物理（first_order / second_order）Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让 `ysm.second_order` / `ysm.first_order` 逐帧推进有记忆的物理值，默认模型的头发、胸部等骨骼产生惯性摆动。

**Architecture:** 编译期把字面量系统名映射成 `VariableLayout` 里的编号，生成 `Expr::System`。运行期由 `Variables` 内的 `Systems` 按编号保存状态，每帧推进一次。`Animator` 每帧开头调用 `Variables::begin(dt)`。

**Tech Stack:** Rust（edition 2024），`voxel-ysm` crate；Bevy 只在 voxel-player 侧，不涉及。

**Spec:** `docs/superpowers/specs/2026-12-10-ysm-physics-design.md`

## Global Constraints

- 二阶：k1 = ζ/(π f)，k2 = 1/(2π f)²，k3 = r ζ/(2π f)；推进时 xd = (x − x_prev)/T，k2' = max(k2, T²/2 + T·k1/2, T·k1)，y += T·yd，yd += T·(x + k3·xd − y − k1·yd)/k2'。
- 一阶：y += (x − y)·(1 − e^(−r·T))。
- 帧时长先截到最多 0.25 秒；T ≤ 0 不推进；二阶 f ≤ 0 返回输入；结果非有限时状态重置为输入并返回输入；首次调用返回输入。
- 系统名区分大小写、按原样比较；名字不是字符串字面量时原样返回第二个参数。
- 不新增依赖。
- AGENTS.md 规则：
  - 超过 3 个字段的结构体用 typed-builder；
  - 所有函数都要有英文文档注释；
  - 测试只能放在 `tests/` 或 `#[cfg(test)] mod tests`；
  - tracing 宏写全路径；
  - 优先写成方法，不写只接收一个本项目类型参数的自由函数。
- 提交前运行 pre-commit，提交信息遵循 `.gitmessage`；只有用户要求时才提交。

## Review Focus

- 动画切走很久后再调用同一系统：只按本帧 T 推进一步，不累积离开期间的时间（Task 1 测试 `absence_does_not_accumulate`）。
- 暂停（dt = 0）的帧：值不变，速度不变（Task 1 测试 `zero_dt_holds`）。
- 同一名字被 first_order 和 second_order 混用：共用一份状态，本帧第一个调用的种类决定怎么推进，后面的调用读缓存，不报错不崩溃（Task 2 测试 `mixed_kinds_share_one_state`）。
- 身体和第一人称手臂各自推进，互不加速（Task 3 测试 `arm_and_body_advance_separately`）。
- 重新加载模型包后状态清零：`Variables::new` 构造的新实例里没有旧状态（由构造方式保证，无需单测）。

---

### Task 1: 系统状态与算法

**Files:**
- Create: `crates/voxel-ysm/src/molang/system.rs`
- Modify: `crates/voxel-ysm/src/molang/mod.rs`（`mod system;`、`VariableLayout`、`Variables`）

**Interfaces:**
- Produces:
  - `pub(crate) enum SystemKind { First, Second }`（`Clone, Copy, Debug, Eq, PartialEq`）
  - `pub(crate) struct Systems`：三个字段，状态数组 `Vec<SystemState>`、帧号 `u32`、本帧时长 `f32`；`Default`。
  - `impl Systems`：
    - `fn begin(&mut self, dt: f32)`：帧号加 1，记下截到 0.25 的 dt；
    - `fn sample(&mut self, slot: u16, kind: SystemKind, input: f32, params: [f32; 3]) -> f32`：二阶的 `params` 是 [f, ζ, r]，一阶的是 [r, _, _]；编号超出时扩容。
  - `SystemState`：私有，字段为 value、velocity、上一帧输入、stamp。超过 3 个字段，按规则用 `TypedBuilder`。推进逻辑写成 `SystemState` 的方法。
  - `VariableLayout::system(&mut self, name: &str) -> u16`（`pub`）：系统名单独一张表，不转小写，首次出现时分配编号。
  - `Variables` 改成具名字段 `{ values: Vec<Value>, systems: Systems }`，新增 `pub fn begin(&mut self, dt: f32)`，转调 `Systems::begin`。

- [ ] **Step 1: Write the failing tests** in `system.rs` 的 `#[cfg(test)] mod tests`。用辅助闭包 `run(kind, params, input, dt, frames) -> Vec<f32>` 逐帧调用 `begin` + `sample(0, …)`：
  - `first_call_returns_input`：首帧 `sample(0, Second, 5., [1., 0.8, 0.])` == 5。
  - `step_converges`：从 0 起，输入一直为 1，二阶 [2, 1, 0]、dt 0.01、500 帧，最后一帧与 1 的差 < 1e-3；一阶 [5, 0, 0] 同样收敛。
  - `underdamped_overshoots`：二阶 [2, 0.3, 0] 的阶跃响应最大值 > 1.05；[2, 1, 0] 的最大值 ≤ 1.0 + 1e-4。
  - `huge_dt_stays_stable`：dt 1.0，二阶 [3, 0.3, 0]，100 帧内所有值有限，且绝对值 < 10。
  - `once_per_frame`：同一帧里对同一编号调用 3 次，结果相同；只调 1 次的另一编号，后续帧值与之逐帧相等。
  - `zero_dt_holds`：先推进到中途，再 `begin(0.)` 后 `sample` 两帧，值不变。
  - `absence_does_not_accumulate`：推进 10 帧后，空跑 100 次 `begin(0.01)` 不调用 `sample`，再调用一次；结果与“连续 11 帧”的第 11 帧相等。
  - `nonpositive_frequency_passes_input`：二阶 [0, 0.8, 0] 每帧返回输入。
  - `first_order_is_frame_rate_independent`：一阶 [3, 0, 0]，dt 1/30 跑 15 帧与 dt 1/120 跑 60 帧（都是 0.5 秒），终值相差 < 1e-3。

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p voxel-ysm --lib system`
Expected: FAIL（编译错误：`Systems` 未定义）

- [ ] **Step 3: Implement** `SystemKind`、`SystemState`、`Systems`，以及 `VariableLayout::system` 和 `Variables` 的改动。算法和边界见 Global Constraints。`Variables::get/set` 改为访问 `values`；`Variables::new` 用 `Systems::default()`。

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p voxel-ysm`
Expected: 全部通过（原有测试不受影响）

- [ ] **Step 5: Commit**（需用户同意）

```bash
git add crates/voxel-ysm/src/molang/system.rs crates/voxel-ysm/src/molang/mod.rs
git commit -m "feat(ysm): add first- and second-order system state"
```

### Task 2: 编译与求值 `Expr::System`

**Files:**
- Modify: `crates/voxel-ysm/src/molang/parser.rs`（`Expr` 增加变体；`ysm.first_order`/`second_order` 的调用解析）
- Modify: `crates/voxel-ysm/src/molang/eval.rs`（求值新变体）
- Modify: `crates/voxel-ysm/src/molang/builtin.rs`（`Passthrough` 的注释改为“名字不是字面量时”）
- Test: `crates/voxel-ysm/tests/molang.rs`

**Interfaces:**
- Consumes: Task 1 的 `SystemKind`、`Systems::sample`、`VariableLayout::system`、`Variables::begin`。
- Produces: `Expr::System(SystemKind, u16, Vec<Expr>)`，参数列表不含名字。

- [ ] **Step 1: Write the failing tests** in `tests/molang.rs`。辅助函数复用文件里现有的 `Env::builder()` 写法；每帧先调用 `vars.begin(dt)` 再求值：
  - `second_order_lags_its_input`：程序 `ysm.second_order('hair', q.ground_speed, 2, 0.5, 0)`；先以 ground_speed 0 求值一帧，再把 ground_speed 设为 10，dt 0.05 求值一帧，结果在 0 与 10 之间、不含两端；之后再跑 200 帧，与 10 的差 < 0.01。
  - `same_name_shares_state`：两个程序 `ysm.second_order('胸部', q.ground_speed, 2, 0.5, 0)` 和 `2 * ysm.second_order('胸部', q.ground_speed, 2, 0.5, 0)` 共用一个 layout。同一帧里先后求值，第二个结果正好是第一个的 2 倍。还要断言 `layout.system("胸部")` 返回的编号在编译后不变，`layout.system("Hair")` 与 `layout.system("hair")` 不同。
  - `non_literal_name_passes_input`：程序 `ysm.second_order(v.n, 7, 2, 0.5, 0)` 每帧返回 7。
  - `mixed_kinds_share_one_state`：同一帧先求值 `ysm.second_order('x', 1, 2, 0.5, 0)`，再求值 `ysm.first_order('x', 1, 3)`，两者结果相等且有限。

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p voxel-ysm --test molang`
Expected: FAIL（second_order 目前原样返回，滞后断言失败）

- [ ] **Step 3: Implement**
  - 解析器在 `Function::resolve` 之前判断：名字是 `ysm.first_order`/`ysm.second_order`、有参数、首个参数是 `Expr::Const(Value::Text(name))` 时，生成 `Expr::System(kind, layout.system(&name), 其余参数)`；其他情况保持原路径。
  - 求值：按顺序求出全部参数并转为数值，缺少的读 0；input 是第 1 个，params 是第 2–4 个；调用 `env.vars.systems.sample(...)`。

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p voxel-ysm`
Expected: 全部通过

- [ ] **Step 5: Commit**（需用户同意）

```bash
git add crates/voxel-ysm/src/molang crates/voxel-ysm/tests/molang.rs
git commit -m "feat(ysm): evaluate ysm.first_order and ysm.second_order"
```

### Task 3: Animator 每帧推进

**Files:**
- Modify: `crates/voxel-ysm/src/controller/mod.rs`（`Animator::update`、`Animator::update_arm`）
- Test: `crates/voxel-ysm/tests/controller.rs`

**Interfaces:**
- Consumes: `Variables::begin(dt: f32)`。

- [ ] **Step 1: Write the failing tests** in `tests/controller.rs`，用现有的 `Rig`、`pack()`、`near()`：
  - `second_order_sways_and_settles`：idle 动画 `{"idle":{"loop":true,"bones":{"Head2":{"rotation":["ysm.second_order('hair', q.yaw_speed, 2, 0.3, 0)",0,0]}}}}`。
    - 先 `run(0.5)` 静止，`pitch("Head2")` 约为 0。
    - 再设 `state.yaw_speed = 20`：跑 0.05 秒时，`|pitch| < 20`（滞后）；继续跑 1 秒的过程中，记录到的最大 `|pitch|` > 20.5（回弹）。
    - 最后设为 0，`run(4.)` 后 `near(pitch, 0.)`。
    - 符号按 `pitch()` 的约定，断言用绝对值。
  - `arm_and_body_advance_separately`：只有身体动画时，调用 `update_arm` 不影响身体系统的推进。先连续跑 N 帧身体，再在同样帧数里交替调用 `update` 和 `update_arm`，身体骨骼的结果相同。若测试用的 pack 没有手臂模型，`update_arm` 返回 `None`，用来确认这种情况下照常运行。

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p voxel-ysm --test controller second_order`
Expected: FAIL（没有 begin，帧号不变，值不推进）

- [ ] **Step 3: Implement**：`Animator::update` 在建 `Env` 之前调用 `self.vars.begin(input.dt)`；`update_arm` 同样调用 `self.arm_vars.begin(input.dt)`。

- [ ] **Step 4: Run full verification**

Run: `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo fmt --all --check`
Expected: 全部通过、无警告

- [ ] **Step 5: Commit**（需用户同意）

```bash
git add crates/voxel-ysm/src/controller/mod.rs crates/voxel-ysm/tests/controller.rs
git commit -m "feat(ysm): advance model physics once per frame"
```

### Task 4: 实机验证

**Files:** 无代码改动（截图用的临时改动不提交）。

- [ ] **Step 1:** `cargo run -p voxel-game --example avatar_preview -- /tmp/physics tp-walk tp-sprint tp-idle-side tp-idle-back`，确认程序正常退出、4 张截图都生成。
- [ ] **Step 2:** 对比修改前后（`git stash` 切回旧版本再拍一次）同一镜头里头发、胸部的姿态：走、跑时头发应向后摆。需要转身或起跳的画面时，临时给示例加一个让 `yaw_speed` 突变的镜头，拍完撤销。
- [ ] **Step 3:** 把对比截图发给用户，说明哪些部位在动、有没有抖动或穿模。
