# YSM 自定义动画控制器（子项目 5）

> 部分现行。声音事件仍按原顺序派发，脚步与落地在播放层按[材质动作声](2026-12-15-material-sounds-design.md)的同玩家、同类规则去重。

让模型自带的动画控制器按 YSM 2.6.5 的语义生效：`ysm.json` 的 `animation_controllers` 列出的 Bedrock 控制器文件，以及 `functions/…@player_ctrl_<槽位>.molang` 代码式控制器。25 个公开许可的社区模型中有 11 个用到它们：10 个用 Bedrock 文件，3 个用代码式（花嫁、圣女、K螺诺亚）。K螺诺亚和战术酒狐的 `walk` 是空动画，走路完全靠控制器，所以现在走路时腿不动。原路线图的子项目 5（声音、语言文件、预览）顺延为子项目 6。

语义来源：官方仓库 `YesSteveModel/YesSteveModel` 的 3.0 源码（`PlayerControllerCollection`、`MultiControllerDiscovery`、`ParallelControllerDiscovery`、`HybridAnimationController`、`BedrockAnimationController`、`CodedAnimationController`、`ControllerActionBuiltins`、`ControllerPredicateBuiltins`、`AnimationPlayer`），以及 YSM 维基的 2.6.3 控制器更新说明和“自定义函数 · 动画控制”。动态槽位、`ysm-builtin`、空状态连续跳转、子控制器在 2.6.3 引入，2.6.5 都有。

子项目 6 已接入模型语言文件。模型选择界面和动画轮盘按当前语言、`en_us`、`ysm.json` 原文的顺序逐项取词。模型声音从默认的 `sounds/` 或 `files.sound_path` 加载，支持 Ogg Vorbis 和 Opus。动画、控制器和 Molang 可触发随角色定位的音效。GUI 预览暂缓。

玩家模型也支持 `@player_init` 和 `@player_update`。恢复穿戴设置后，首帧先运行所有初始化脚本。每帧接着运行更新脚本、身体动画和可见的第一人称手臂动画。同一事件的脚本按文件名顺序执行。切换视角沿用当前模型的初始化状态。

身体、手臂和控制器共享同一角色的 `v.roaming.*`。身体和手臂分别保存普通变量。同一帧的声音按事件、手臂、身体的顺序送入播放层。`ysm.fps` 使用实际渲染帧间隔，动画和物理使用游戏时间。

## 目标

- `Animator` 改成按 YSM 顺序执行的槽位流水线。每个槽位有一个选择器：内置（现有逻辑）、Bedrock 状态机或 Molang 代码式。
- 实现 Bedrock 状态机和代码式控制器的语义，以及它们读的查询和调用的动作。
- 动画的 `blend_weight` 生效。
- 检查工具报告每个模型生效的控制器，以及被忽略的控制器和原因。
- 验收：
  - `ysm_report` 跑 25 个模型：控制器全部识别；被忽略的只剩作者注释掉或不合命名规则的（如 `#player.post_main2`、`controller.animation.player.parallel_0`）。
  - 实机截图 25 个模型行走，腿都在动，重点看战术酒狐和 K螺诺亚。
  - 抽查控制器模型：花嫁酒狐倒着走，圣女酒狐拉弓。
  - 现有测试全部保持通过：内置逻辑搬进选择器后行为不变。
- 每帧不查字符串、不分配内存：状态、转换和动画名在加载时解析成编号。没有声明控制器的槽位，开销和现在一样。

## 不做

- 声音归入子项目 6。粒子（`particle_effects`）仍待粒子系统支持。
- `fn.*` 用户函数：不带 `@` 的函数文件，以及 `<前缀>@` 中的前缀，都不作为可调用函数。所有模型里只有一处调用（K螺诺亚车辆里的 `fn.motorSyhth`），继续读 0，并列入报告。
- 其他模组和平台的槽位：vehicle、parcool、fire、passenger、carry_on、cap、gui_*、armor_*。
- 其他模组和盔甲的判断：`ctrl.armor`、`ctrl.tac_hold_gun`、`ctrl.parcool_state`、`ctrl.carryon_is_princess`、`ctrl.slashblade_animation`、`ctrl.bcombat_attack_animation` 读 0。
- 物品标签过滤 `#tag`：恒为假。
- 第一人称手臂的控制器：控制器只作用于身体；手臂仍只播 `fp_arm` 的 parallel 动画。
- `blend_via_shortest_path`：YSM 也不用。

## 现状

- `Animator`（`voxel-ysm/src/controller/mod.rs`）写死了几层，依次为：pre_parallel 列表、main、extra、两手 hold、swing、use、parallel 列表，每层是一个 `Layer`。`Layer` 只能播一段动画：负责淡入、淡出（0.15 秒）、单次播完后不重播，以及 parallel 旋转叠加。
- 主状态的 `ctrl.<状态>` 已经支持，一帧只有一个为真。
- `Pack::build` 读取 `animation` 下各角色的文件；`animation_controllers` 和 `functions/` 目录都被忽略。
- Molang 已支持块、`return`、条件块；`fn.*` 读 0。

## 设计

### 槽位与装载

**槽位顺序**

| 顺序 | 槽位 |
|---|---|
| 1 | `pre_parallel_*`：动画 `pre_parallel0~7` 自动各成一个槽位 |
| 2 | `pre_main_*` → **main** → `post_main_*` |
| 3 | `pre_hold_*` → **hold_offhand** → **hold_mainhand** → `post_hold_*` |
| 4 | `pre_swing_*` → **swing** → `post_swing_*` |
| 5 | `pre_use_*` → **use** → `post_use_*` |
| 6 | `parallel_*`：动画 `parallel0~7` 自动各成一个槽位 |

- 粗体是固定槽位，内置选择器就是现有逻辑：
  - main：按主状态选动画；roulette 的 extra 动画在这里临时替代。
  - hold：按手中物品选动画。
  - swing、use：现有逻辑。
- 带 `*` 的组槽位，只在有控制器或自动 parallel 动画时才有。同组内按名字的字符串顺序排列。

**控制器名的匹配**

- 规则按 YSM 精确匹配，不做任何规范化：
  - 组槽位：`player.<组>` 或 `player.<组>_<任意>`，组为 pre_main、post_main、pre_hold、post_hold、pre_swing、post_swing、pre_use、post_use。
  - parallel：`player.parallel_<任意>`、`player.pre_parallel_<任意>`。
  - 固定槽位用原名：`player.main`、`player.hold_mainhand`、`player.hold_offhand`、`player.swing`、`player.use`。
- 匹配不上的名字不挂到任何槽位，只能作为子控制器被引用；从未被引用的记入诊断。

**优先级**

- 同一槽位上，Bedrock 控制器替换代码式控制器，代码式控制器替换内置逻辑。
- Bedrock 处于 `ysm-builtin` 状态时，这一帧交给下一级。

**加载**

- `Pack::build` 读取 `animation_controllers` 列出的文件；不同文件里有同名控制器时，后列出的生效。
- 同时读取 `files.function_path` 指定目录直接包含的 `.molang` 文件，默认目录为 `functions/`。
- 编译出一张槽位表，表里的 Molang 和动画共用同一个 `VariableLayout`。

**混合**

- 槽位按顺序执行，后执行的覆盖前面同一骨骼通道的结果，沿用 `Layer` 的写入方式。
- 内置 parallel 的旋转叠加在下层之上；Bedrock 或代码式控制器接管的 parallel 槽位改为覆盖，和 YSM 一致。

### Bedrock 状态机

**起始状态**

- 从 `initial_state` 开始，缺省为 `"default"`。
- 起始状态不存在时，控制器不输出任何东西，但仍占据槽位（内置逻辑不运行）。

**每帧的流程**

1. **检查转换。**
   - 按声明顺序求值 `transitions`，第一个为真的生效。
   - 进入的状态没有动画时，立刻再检查它的转换。
   - 连续跳转回到已经过的状态时，停在它的前一个状态。
2. **切换状态。** 依次执行：旧状态的 `on_exit`，新状态的 `on_entry`，然后新状态的各段动画从头播放。新动画从当前姿态开始，按新状态的 `blend_transition` 过渡进来。
3. **播放当前状态的动画。**
   - `animations` 的元素可以是字符串，也可以是 `{名字: 条件}`。
   - 条件每帧求值；为假时，这段动画本帧不输出，但时间照走。
   - 同一状态的多段动画：旋转、位移相加，缩放相乘。

**`blend_transition`**

- 数字：按秒线性过渡。
- 对象（时间 → 旧姿态权重，从 1 降到 0）：分段线性插值，在最后一个时间点结束。
- 缺省，或对象少于 2 个点：立即切换。

**特殊状态**

- `ysm-builtin`：交给下一级，该状态的 `blend_transition` 作为下一级的起始过渡。
- `ysm-entry-<子名>`：运行子控制器 `<父名>.<子名>`。子控制器与父控制器共用时间线、变量和槽位，最多嵌套 5 层，超过的不运行并记入诊断。

**查询与动画查找**

- `q.all_animations_finished`、`q.any_animation_finished` 读上一帧当前状态里条件为真的动画：
  - 全部播完、任一播完时，分别为真。
  - 没有任何适用的动画时，两者都为真。
- “播完”的含义：循环动画跑完第一轮后；`hold_on_last_frame` 动画到达末帧后；单次动画结束后。
- 动画名先在模型自己的动画里找，找不到再用默认补全来的同名动画；都找不到就跳过，并记入诊断。

**编译**

- 条件、转换、`on_entry`、`on_exit` 在加载时编译。编译失败的计入诊断：条件读 0，脚本不执行。

### 代码式控制器

**文件与槽位**

- 文件名形如 `functions/<前缀>@<事件名>.molang`。
- 事件名取第一个 `@` 之后、去掉扩展名的部分，转为小写，必须匹配 `[a-z0-9_]+_ctrl_[a-z0-9_]+`。
- 把 `_ctrl_` 换成 `.` 就是控制器名，按上面的规则挂到槽位上，例如 `player_ctrl_pre_main` 对应 pre_main 槽位。
- 事件名也可以新建组槽位或 parallel 槽位，例如 `@player_ctrl_parallel_6`。
- 同一事件有多个文件时，按文件名排序取第一个。YSM 2.x 维基说调用顺序随机，这里取确定的顺序。

**每帧执行**

- 轮到槽位时运行程序，返回值取整后：
  - 2（`ctrl.state_continue`）：播放选定的动画。
  - 3（`ctrl.state_stop`）：淡出。
  - 4（`ctrl.state_pause`）：时间照走，但不输出。
  - 其他值，包括 5（`ctrl.state_bypass`）、没有返回值、求值出错：本帧回退到内置逻辑，已经执行的动作保留。组槽位没有内置逻辑，回退就等于停止。

**动作**

动作只在本槽位的程序运行期间生效，通过 `Env` 上可选的“控制器动作接收者”实现：

| 动作 | 效果 |
|---|---|
| `ctrl.set_animation(名字[, 循环方式])` | 循环方式取 `ctrl.loop`=10、`ctrl.play_once`=11、`ctrl.hold_on_last_frame`=12，缺省用动画文件自己的设置。名字和循环方式都没变时不重新开始。 |
| `ctrl.indicate_reload()` | 下一次 `set_animation` 即使名字相同也重新开始。 |
| `ctrl.reset()` | 立即复位，不淡出。 |
| `ctrl.set_beginning_transition_length(秒)` | 设置下一段动画的线性淡入时长；小于 0 时不生效。 |

### 查询

| 名字 | 值 |
|---|---|
| `ctrl.idle/walk/run/jump/swim/…` | 已支持，同一帧只有一个为真 |
| `ctrl.playing_extra_animation` | roulette 的 extra 动画正在播放 |
| `q.all_animations_finished`、`q.any_animation_finished` | 见上文；代码式控制器读本槽位那一段动画是否播完 |
| `ctrl.hold(手, 过滤)`、`ctrl.use(…)`、`ctrl.swing(…)` | 手为 `'mainhand'`/`'offhand'`，不区分大小写。过滤：`$id` 匹配物品 id，`:类别` 匹配动画类别，`empty` 匹配空手，`#tag` 恒为假。`use`、`swing` 只在该手正在使用或挥动时才可能为真。 |
| `ctrl.state_continue/stop/pause/bypass`、`ctrl.loop/play_once/hold_on_last_frame` | 常量 2/3/4/5、10/11/12 |

### 动画的 `blend_weight`

- 动画上的 `blend_weight` 表达式每帧求值一次，作为该动画的权重：旋转、位移乘以权重，缩放从 1 向目标插值。
- 所有选择器播放的动画都按这个权重处理。

### 与现有功能的关系

- roulette 的 extra 动画仍临时替代 main 槽位，main 槽位是哪种选择器都一样。后续槽位照常运行，可以读 `ctrl.playing_extra_animation`。
- 默认补全不变：控制器引用的动画也能找到补全进来的动画。

## 出错处理

| 情况 | 结果 |
|---|---|
| 控制器文件不是有效 JSON | 跳过该文件，记入诊断 |
| 控制器名不挂任何槽位、也没有被引用为子控制器 | 不生效，记入诊断 |
| 引用的动画不存在 | 这段动画跳过，记入诊断 |
| 起始状态或转换目标状态不存在 | 控制器不输出 / 该转换忽略，记入诊断 |
| 表达式编译失败 | 条件读 0，脚本不执行，记入诊断 |
| 函数文件名不合规则 | 忽略，记入诊断 |

以上情况都不会让模型加载失败。

## 测试

**voxel-ysm**

- 槽位：顺序；名字匹配，包括 `#…`、`controller.animation…`、带后缀的组名、同组排序；三种选择器的优先级。
- Bedrock 状态机：
  - 转换按声明顺序，第一个成立的生效；
  - 没有动画的状态连续跳转，遇到回环时停住；
  - 两种 `blend_transition` 写法；
  - `on_entry`、`on_exit` 的执行顺序；
  - 条件为假时动画不输出但时间照走；
  - 多段动画的叠加方式；
  - `ysm-builtin`、子控制器及嵌套上限；
  - `all/any_animation_finished`。
- 代码式控制器：四种返回值；`set_animation` 不重复开始；`indicate_reload`；`reset`；淡入时长；在槽位之外调用动作无效。
- 查询：`ctrl.hold/use/swing` 的各种过滤写法。
- `blend_weight`。
- 现有的控制器测试全部保持通过。

**voxel-player**

- 现有测试全部保持通过。

**验收**

- 用 `ysm_report` 跑 25 个模型。
- 实机截图：25 个模型行走，另加花嫁酒狐倒着走、圣女酒狐拉弓。

## 实现顺序

1. 把 `Animator` 重构为槽位流水线，现有行为全部保留，现有测试不改仍要通过。
2. 加载控制器文件，实现 Bedrock 状态机，并把控制器信息加进检查报告。
3. 代码式控制器，以及 `ctrl.*` 动作和查询。
4. `blend_weight`。
5. 验收。
