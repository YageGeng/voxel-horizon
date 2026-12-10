# YSM 物理：`ysm.first_order` / `ysm.second_order`（子项目 2）

让 `ysm.second_order` 和 `ysm.first_order` 按 YSM 的语义产生有记忆的值，使默认模型的头发、胸部、眼睛等骨骼随移动、起跳和转身产生惯性摆动。子项目 1 里这两个函数原样返回输入。

## 目标

- `ysm.second_order(name, input, frequency, coefficient, response)` 和 `ysm.first_order(name, input, response)` 按下文算法逐帧推进，签名与 YSM 文档（2.3.0 引入）一致。
- 种类、名字和其余参数都相同的调用，在一个实体上共享一份状态；同一帧内无论调用多少次，只推进一次。同名但输入不同的调用（默认模型的左右长发用相反符号的转身速度）各自独立。
- 帧率很低或卡顿时不发散（对应 YSM 2.4.0“极低帧率下二阶动画也能正常播放”）。
- 验收：默认模型走、跑、跳、转身时，头发和胸部有可见的弹性摆动，停下后平稳回位。
- 每帧额外开销只有被调用系统的少量浮点运算：无字符串查找、无内存分配。

## 不做

- 原子项目 2 中的其余各项：`ysmGlow`、`Background`、自定义 Bedrock 动画控制器（`pre_main`、`post_swing` 等）、其余 `ysm.*` 函数。默认模型都没用到，等有模型需要时再做。
- 名字不是字符串字面量的调用：退回原样返回输入（第二个参数）。默认模型全部是字面量。

## 现状

- 默认模型在 `main.animation.json` 里调用 `ysm.second_order` 16 处，共 26 次调用；第一人称手臂动画没有用到。
- 名字是中文字面量，如 `'头发垂直'`、`'胸部水平'`；同一个名字会出现在多个表达式里（`'胸部垂直'` 出现 3 次）。
- 输入用到 `q.ground_speed`、`q.vertical_speed`、`q.yaw_speed`、`ysm.head_yaw`、`ysm.head_pitch` 和 `v.bv` 等变量，voxel-player 已经每帧提供。
- `voxel-ysm/src/molang/builtin.rs` 中 `Function::Passthrough` 实现了现在的原样返回。
- 每个实体的 `v.*` 值存在 `Variables`，名字到槽位的映射在 `VariableLayout`，整个模型共用一份，编译时分配。`Animator` 给身体和第一人称手臂各持有一份 `Variables`。

## 设计

### 编译期

- `VariableLayout` 增加一张“系统键 → 编号”的表和方法 `system(key) -> u16`。键由种类、名字和名字之后的参数（解析后的表达式）组成，按原样比较（`v.*` 才转小写）。不另起一个 layout，因此 `CompileCtx`、`Program::compile` 和 `Pack` 都不用多传参数。
- 解析器遇到 `ysm.second_order` / `ysm.first_order` 调用：第一个参数是字符串常量时，生成 `Expr::System(kind, slot, args)`，`kind` 是 `First` 或 `Second`，`args` 是名字之后的参数；否则生成现在的 `Expr::Call(Function::Passthrough, …)`。
- 缺少的参数读 0，和其他函数一致。

### 运行期

- `Variables` 同时承担每个实体的系统状态：新增 `systems: Vec<SystemState>`、当前帧号 `frame: u32` 和本帧时长 `dt: f32`。按 `system()` 的编号索引；遇到更大的编号时自动扩容，和变量槽位的做法一样。
- `SystemState` 记录当前值 `y`、速度 `yd`、上一帧输入 `x_prev`，以及最后推进的帧号 `stamp`（0 表示从未调用）。
- `Variables::begin(dt)`：帧号加 1，记下 `dt`，截到最多 0.25 秒。`Animator::update` 和 `Animator::update_arm` 在建 `Env` 之前各调用一次。
- 求值 `Expr::System` 时，先按顺序求出全部参数（保留副作用），再调用 `Variables::sample(slot, kind, input, params)`：
  - `stamp == 0`：初始化 `y = x_prev = input`、`yd = 0`，记下帧号，返回 `input`；
  - `stamp == frame`：本帧已推进过，直接返回 `y`；
  - 否则推进一步，记下帧号，返回新的 `y`。
- `Env` 不变：系统状态经由已有的 `env.vars` 访问。

### 二阶系统

参数：频率 f、阻尼系数 ζ、响应 r。

- k1 = ζ / (π f)，k2 = 1 / (2π f)²，k3 = r ζ / (2π f)。
- 推进一步（T 为本帧时长）：
  1. xd = (x − x_prev) / T；x_prev = x
  2. k2' = max(k2, T²/2 + T·k1/2, T·k1)
  3. y += T·yd
  4. yd += T·(x + k3·xd − y − k1·yd) / k2'

这是游戏开发中常用的二阶动态系统。YSM 没有公开实现，签名和 2.4.0 的低帧率修正与它吻合，按此推断。

### 一阶系统

参数：响应 r。推进一步：y += (x − y)·(1 − e^(−r·T))。r 越大追得越快，不同帧率下手感一致。这一条按参数名推断，默认模型没有用到。

### 边界情况

| 情况 | 处理 |
|---|---|
| 第一次调用 | 返回输入，与子项目 1 和 YSM 首帧一致 |
| T ≤ 0（暂停、同帧重复采样） | 不推进，返回当前值 |
| T 很大（卡顿、读档后第一帧） | 先截到 0.25 秒，再由 k2' 保证稳定 |
| 二阶 f ≤ 0 | 返回输入，避免除以 0 |
| 结果为 NaN 或无穷 | 状态重置为当前输入并返回输入 |
| 动画切走一段时间后又回来 | 状态保留，从原值继续追 |

## 测试

- **算法单元测试**（`voxel-ysm`）：
  - 阶跃输入收敛到目标；
  - ζ < 1 时超过目标再回落，ζ ≥ 1 时不超过；
  - T = 1 秒时不发散；
  - 同一帧多次 `sample` 只推进一次；
  - 首次调用原样返回输入；
  - f ≤ 0 返回输入；
  - 一阶系统收敛，且同样的总时长下 30 fps 与 120 fps 的结果相差很小。
- **编译测试**：参数完全相同的调用共用一份状态；同名但输入不同的调用互不影响；名字不是字面量时编译为原样返回；中文名可用。
- **集成测试**：用内置默认模型跑 `Animator`，先静止，再给持续的 `yaw_speed`，然后停下，检查头发骨骼的旋转先偏离静止值，停下后回到静止值附近。
- **实机**：用 `avatar_preview` 拍走路、起跳和转身过程中的几帧，确认头发和胸部有摆动、不抖动、不穿模加剧。
