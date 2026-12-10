# 玩家模型改用 Yes Steve Model 格式（子项目 1：核心）

用 Yes Steve Model（YSM）的模型包格式完全替换现有的玩家角色。第一人称只渲染手臂，低头不再被身体挡住；角色换成官方 CC0 默认模型的二创版；以后能加载社区模型包。

## 目标

- 兼容 **YSM 最新稳定版 2.6.5** 的模型包：`ysm.json`（`spec: 2`）的文件夹（zip 在子项目 3 加入），Bedrock geometry 1.12.0，Bedrock animation 1.8.0，`origin_ver` 低于 3 时用 2.x 语义。
- 内置默认模型是官方 CC0 默认模型（`YesSteveModel/YesSteveModel` 的 `src/main/resources/assets/ysm/builtin/default`，`origin_ver` 2.6.5）的简化版，能正确显示并按游戏状态播放动画。
- 第一人称不渲染主模型，只渲染 `arm.json` 的手臂和手持物。
- 删除旧的角色系统（shape、clip、rig）。
- 最高画质帧时间不回退（现在约 9.3 ms），角色更新的 CPU 开销不超过 0.2 ms。

## 不做

- 3.0 快照的 `.mxc` 容器（格式未冻结），加密的 `.ysm`。
- 弹射物、载具、乘客、carry_on、枪械、盔甲、鞘翅、GUI 和轮盘控制器。
- 以下放到后续子项目：

| 子项目 | 内容 |
|---|---|
| 2 | `ysm.second_order`/`first_order` 物理，其余 `ysm.*` 函数，自定义 Bedrock 动画控制器（`pre_main`、`post_swing` 等），`ysmGlow`，`Background` |
| 3 | 玩家模型目录和选择界面，zip 模型包，默认补全（模型缺少的动画用内置默认模型的同名动画），额外动画轮盘（`extra`），`config_forms`，roaming 变量同步 |
| 4 | 声音、lang、GUI 预览 |

## 现状

- 角色在 `crates/voxel-player/src/avatar/`：`rig.rs`、`clip.rs`、`shape/`、`playback.rs`、`state.rs`、`view.rs`、`motion.rs`、`held.rs`，约 3300 行。
- 模型和 22 段动画来自 `assets/shapes/player.shape.json`，皮肤是 `assets/textures/player.png`，两者都由 `tools/texgen/avatar.py` 和 `poses.py` 生成。
- 每个元素一个网格实体，材质是共享的 `StandardMaterial`。
- 第一人称渲染去掉头、脖子和头发的身体，低头时视线被身体挡住。
- 游戏是单人的。玩家状态有：着地（`OnGround`）、在水中（`InWater`）、冲刺（`MoveIntent::sprint`）、速度、朝向（`Look`）、视角（`PlayerView::First`/`Rear`）、自由相机（`CameraMode::Spectator`）。没有生命值、潜行、睡觉、梯子和飞行。
- 对外接口：`HandSwing`、`HandGesture`、`Gesture`、`Hand`、`HandGrip`、`HeldModel`、`HidePlayerAvatar`、`ArmsOverride`（打制）、`OffHandTaken`。

## 架构

### `crates/voxel-ysm`（新 crate）

只依赖 `glam`、`serde`/`serde_json`、`fastrand` 等基础库，不碰 ECS 和渲染，可以单独测试。

| 模块 | 职责 |
|---|---|
| `pack` | `Manifest::parse` 解析 `ysm.json`，列出引用的文件；`Pack::build(manifest, files)` 用“路径 → 字节”的映射组装模型包。合并 `files.player` 下的模型、动画和贴图，按 `origin_ver` 确定兼容模式。另提供文件夹的同步读取。 |
| `geometry` | 解析 Bedrock 骨骼和 cube，按 YSM 约定转成骨骼表加网格数据，每个顶点只绑一个骨骼。 |
| `molang` | 词法分析、Pratt 语法分析、编译成 `Expr` 树、解释执行。 |
| `animation` | 关键帧解析和采样。 |
| `controller` | YSM 内建的控制器链：动作选择、按骨骼合成、过渡。 |
| `pose` | 输出每个骨骼的局部 TRS，加上 Head 转头。 |

### `voxel-player/src/avatar`（重写为 Bevy 胶水）

| 模块 | 职责 |
|---|---|
| `assets` | 用 Bevy `AssetLoader` 加载 `ysm.json`，通过 `read_asset_bytes` 读取它引用的文件；生成 `SkinnedMesh`、贴图和材质。 |
| `context` | 每帧把游戏状态写进 Molang 上下文。 |
| `rig` | 生成骨骼实体层级，把 `pose` 的结果写进骨骼 `Transform`。 |
| `first_person` | `arm.json` 手臂和程序化的手臂动作。 |
| `held` | 手持物挂到挂点上。 |

`HandSwing`、`HandGesture`、`ArmsOverride`、`OffHandTaken`、`HidePlayerAvatar` 和 `HeldModel` 保留，只换掉背后的实现。

### 每帧数据流

1. 游戏状态写进 Molang 上下文。
2. 控制器链选择动作、推进时间。
3. 采样各层并合成。
4. 写入骨骼 `Transform`，Bevy 在 GPU 上蒙皮。
5. 挂点的全局变换带动手持物。

## 几何体

约定来自官方 `GeoBuilder.java`：

- 16 像素等于 1 格。
- 骨骼 pivot 存成 (−x, y, z)；旋转是 (−rx, −ry, +rz)，单位是度，按 Rz·Ry·Rx 组合（先转 X）。
- cube 烘焙进骨骼空间：角点为 (−(origin.x + size.x), origin.y, origin.z)/16，`inflate` 向外扩，cube 自身的旋转绕 (−px, py, pz)/16，符号和顺序同上。cube 的 `inflate` 覆盖骨骼的 `inflate`。
- `mirror`（骨骼或 cube 上）交换东西两面；逐面 UV 模式下还交换上下两面的顶点。只有 cube 上的 `mirror` 翻转 U 和法线的 x 分量。
- box UV 用取整后的尺寸：

| 面 | UV 起点 | 尺寸 |
|---|---|---|
| east | (u, v+z) | z×y |
| north | (u+z, v+z) | x×y |
| west | (u+z+x, v+z) | z×y |
| south | (u+2z+x, v+z) | x×y |
| up | (u+z, v) | x×z |
| down | (u+z+x, v+z) | x×(−z) |

- 逐面 UV 用 `uv` 和 `uv_size`（像素）除以贴图尺寸，贴图尺寸缺省为 64。
- 整个模型按 (`width_scale`, `height_scale`, `width_scale`) 缩放，缺省 0.7，脚底在 y=0。这个缩放只影响渲染，碰撞体和眼高不变。
- 父骨骼缺失或骨骼成环时，整个模型包加载失败。

## Molang

- **流水线**：源码经词法分析和 Pratt 语法分析，在加载时编译成 `Expr` 树（标识符解析成槽位或内建函数编号），每帧解释执行。纯数字的关键帧直接存成 `f32`。
- **语法**：标识符不区分大小写；字符串只用单引号；没有 `%`。优先级从高到低：调用、`.`、`[]` → `->` → 一元 `! - +` → `* /` → `+ -` → `< <= > >=` → `== !=` → `&&` → `||` → `?:` → `??` → `=` → `return`。
  - `a ? b` 没有 `:` 时为未设值。
  - 支持 `;`、`{}`、`return`、`break`、`continue`、`loop(n, …)`（四舍五入后的次数，上限 1024）、`for_each`（没有数组，循环体不执行）。
  - 程序的值：执行到 `return` 时取它的值，否则取最后一条表达式语句的值。默认模型有 118 条形如 `(v.qh==2?(15)) + …;` 的关键帧依赖这一点。
  - `->` 能解析，求值为 0。
- **值类型**：数值（f32）、字符串、未设值。`v.a.b` 当成一个扁平的键，不实现结构体和数组。
- **作用域**：

| 前缀 | 实现 |
|---|---|
| `v.`/`variable.` | 每个实体一组槽位，加载时扫描全部表达式分配。主模型和第一人称手臂各一套。 |
| `v.roaming.*`/`r.*` | 普通 `v.` 槽位，初值为未设值。 |
| `t.`/`temp.` | 单次求值的临时槽位。 |
| `q.`/`query.`、`ysm.`、`ctrl.` | 内建变量，每帧由上下文提供。不认识的名字编译成常量 0，加载时汇总 `warn`。 |
| `math.` | abs、clamp、cos、sin（单位为度）、exp、floor、ceil、round、trunc、lerp、lerprotate、min、max、min_angle、mod、pow、sqrt、ln、acos、asin、atan、atan2、hermite_blend、random、random_integer、die_roll、die_roll_integer，常量 pi 和 e。随机数用每个实体自己的随机源。 |
| `c.`/`context.`、`fn.*` | 求值为 0。 |

- **2.x 语义**：
  - 未设值读成 0。
  - `??` 只在左边未设值时取右边。
  - NaN 变成 0。
  - `origin_ver` 主版本低于 3 时，`x/0 = 0`。
  - `timeline` 遵守 `merge_multiline_expr`：为真时用 `\n` 合并多行。
  - 解析失败的表达式整条变成常量 0。
- **子项目 1 提供的内建变量**：
  - 查询：`q.anim_time`、`q.life_time`、`q.delta_time`、`q.ground_speed`（20 × 水平速度）、`q.vertical_speed`（格/秒）、`q.yaw_speed`、`q.is_on_ground`、`q.is_in_water`、`q.is_sprinting`、`q.is_swimming`、`q.is_jumping`、`q.is_first_person`、`q.time_of_day`、`q.head_x_rotation`（偏航）、`q.head_y_rotation`（俯仰）、`q.body_y_rotation`。
  - YSM：`ysm.head_pitch`、`ysm.head_yaw`、`ysm.has_mainhand`、`ysm.has_offhand`、`ysm.swinging`、`ysm.swing_time`、`ysm.attack_time`、`ysm.is_player`（1）、`ysm.elytra_rot_x/y/z`（0）、`ysm.time_delta`。
  - 控制器：官方全部主状态谓词 `ctrl.idle`、`walk`、`run`、`jump`、`sneak`、`sneaking`、`swim`、`swim_stand`、`fly`、`elytra_fly`、`sit`、`ride`、`ride_pig`、`boat`、`climb`、`climbing`、`ladder_up`、`ladder_stillness`、`ladder_down`、`attacked`、`death`、`sleep`、`riptide`。当前主状态为 1，其余为 0（默认模型的手部动画用到了 `ctrl.elytra_fly`）。
  - `ysm.second_order` 和 `ysm.first_order` 原样返回输入，与官方首帧行为一致。`ysm.particle`、`ysm.play_sound` 和 `ysm.bone_*` 等有副作用的函数返回 0，不执行。

## 动画

- 时间用连续秒，不按 tick 取整。
- 通道值可以是数字、Molang 字符串，或者一元数组（三个轴共用）。只有一个值的通道是 t=0 处的单个关键帧。
- **pre/post**：只写 `post` 时 pre 等于 post，反之亦然。也接受 `{"vector": …}` 写法。第 i 段从 post(i−1) 插值到 pre(i)；第一帧之前保持 pre(0)，最后一帧之后保持 post(last)。
- **插值**：一段的任一端声明了 `catmullrom` 就用 Catmull–Rom，控制点为 post(i−2)、post(i−1)、pre(i)、pre(i+1)，越界时夹到端点。`step` 和其他值都按线性处理。
- **单位**：旋转是度，X 和 Y 取反、Z 不变（与几何体一致）。位置是像素偏移，缩放是乘数。
- **循环**：`true` 或 `"loop"` 为循环，`"hold_on_last_frame"` 为停在末帧，其他值为单次播放。循环时 `t % length`，回绕前先执行完剩余的 `timeline` 指令。
- **长度**：没写 `animation_length` 时，取所有骨骼通道的最后一个关键帧时间（不含 `timeline` 和声音）；如果是 0 就视为无限长。
- 动画里引用了模型中没有的骨骼时，忽略这条，不报错。

## 控制器与合成

**控制器顺序**：`pre_parallel0–7` → main → `hold_offhand` → `hold_mainhand` → swing → use → `parallel0–7` → Head 转头。只为模型里存在且非空的 `pre_parallelN`/`parallelN` 动画创建并行控制器。

**合成规则**：

- 同一骨骼的同一通道，后执行的控制器覆盖先执行的。
- 旋转是相对绑定姿态的偏移，位置是偏移，缩放是乘数。
- `parallelN` 播放中时，它的旋转叠加到前面的结果上，位置和缩放仍然覆盖。

**过渡**：

- **进入**：main、hold、use 用 0.1 s，从骨骼当前姿态线性过渡到首帧；过渡期间动画时间停在 0；旋转按 ZYX 顺序做四元数 nlerp；缩放直接跳变。swing 和并行层不过渡。
- **替换**：旧动画立即切掉，新动画从当前姿态开始进入过渡。
- **退出**：0.15 s 内过渡到前面各层的结果。动画有缩放关键帧时，缩放直接跳变。
- 没有任何控制器驱动的骨骼，在 0.15 s 内回到绑定姿态。

**主动画选择**：按顺序取第一个成立的条件。

| 动画 | 条件 |
|---|---|
| `swim` | 在水中、未着地、水平速度高于阈值 |
| `swim_stand` | 在水中、未着地 |
| `jump` | 未着地、不在水中 |
| `run` | 着地且冲刺 |
| `walk` | 着地且水平速度高于阈值 |
| `idle` | 其余情况 |

- 主动画全部强制循环。
- 模型缺少选中的动画时退回 `idle`。官方的“默认补全”放到子项目 3：子项目 1 只加载默认模型本身，补全不会触发。
- 选择逻辑写成一个按优先级排列的条件表，以后游戏加了受伤、死亡、潜行等状态，加一行即可。

**手部动画**（主手和副手分开，副手名字里的 `mainhand` 换成 `offhand`，`swing` 换成 `swing_offhand`）：

- **hold**：
  - 该手正在挥动或使用时暂停：时间照走，不输出骨骼。
  - 空手用 `hold_mainhand:empty`。
  - 持物时依次尝试 `hold_mainhand$<物品 id>`、`hold_mainhand:<类别>`，都没有就不播放。
  - 循环方式用动画文件自己的设置。
- **swing**：
  - 由 `HandSwing`（挖掘、攻击）和 `HandGesture`（放置、交互）触发，单次播放，每次挥动重新开始。
  - 依次尝试 `swing$<id>`、`swing:<类别>`、`swing_hand`。空手直接用 `swing_hand`。
- **use**：依次尝试 `use_mainhand$<id>`、`use_mainhand:<类别>`、`use_mainhand`，循环播放。子项目 1 中没有触发 use 的动作，控制器照常实现，留给以后的吃喝等动作。
- **类别**：沿用现有的挖掘标签判断，`horizon:mineable/pickaxe` 对应 `pickaxe`，`axe` 对应 `axe`，`shovel` 对应 `shovel`。其他物品没有类别。

**打制扩展**：打制期间双手的类别都是 `knap`。

| 阶段 | 动画 | 缺失时 |
|---|---|---|
| 准备 | `hold_mainhand:knap`、`hold_offhand:knap` | 不播放 |
| 敲击和回弹 | `swing:knap` | `swing_hand` |

`ArmsOverride` 改为向控制器提供打制状态和敲击相位，不再直接指定动画名。

**Head 转头**：所有层合成完之后，Head 组（`Head` 以及去掉数字后缀后等于 `Head` 的骨骼）的旋转 X 加上俯仰角，Y 加上头相对身体的偏航角（限制在 ±85°），角度空间与 YSM 内部一致。`ysm.head_pitch` 和 `ysm.head_yaw` 返回同一组值。

**身体朝向**：移动时转向移动方向；静止时头先转，和身体的夹角超过 50° 身体才跟上。`q.yaw_speed` 取身体朝向的变化率。

## 渲染、第一人称与手持物

- 每个模型一个 `SkinnedMesh`：每个顶点权重为 1，绑一个关节；关节是骨骼实体。材质是 `StandardMaterial`（alpha mask，最近邻采样），光照与 `LightFrom` 的用法和现在一样，经典模式照常工作。
- 贴图取 `properties.default_texture`，没有就取列表第一张。
- **后视角和自由相机**：渲染完整主模型。
- **第一人称**：
  - 不渲染主模型，但继续更新它的动画状态，切到后视角时不会跳变。主模型用 RenderLayers 做成只投影、不可见；如果 Bevy 0.20 的阴影不支持按图层区分，第一人称就没有自己的影子。
  - 渲染 `arm.json` 里 `RightArm` 和 `LeftArm` 的子树，挂在相机下，不继承祖先骨骼的变换，pivot 不重置。
  - 手臂动作是程序化的，参照原版：静止时在画面右下；左臂只在副手持物或打制时出现在左下；换手持物时下沉再升起；按 `HandSwing` 相位画挥动弧线；`HandGesture` 是一次短挥；走路时轻微晃动。
  - 打制用程序化的双手姿态：左手托石，右手按敲击相位下砸。
  - 模型的 `fp_arm` 动画中，`parallel0–7` 照常播放。
  - 手臂和世界物体在同一空间渲染，贴墙时可能穿进墙里（现在的身体渲染也一样）。
- **手持物**：
  - 挂在 `RightHandLocator`/`LeftHandLocator` 下：第一人称用 `arm.json` 的挂点，其余视角用主模型的挂点。
  - 局部变换为：平移(pivot/16) × 平移(0, −1/16, −0.1) × 绕 X 轴转 −90° × 物品的 `display.hand` 姿态；副手镜像。
  - 官方把副手物品放在右手挂点，我们不照搬。
  - 模型缺少挂点时，手持物挂在手臂骨骼的末端。

## 默认模型

`assets/ysm/default/`，文件夹格式：

- **保留**：`ysm.json`、`models/main.json`、`models/arm.json`、`textures/default.png`、`textures/blue.png`、`animations/main.animation.json`、`animations/arm.animation.json`、`animations/fp.arm.animation.json`。
- **删除**：模组联动动画（tac、carryon、parcool、swem、slashblade、tlm、immersive_melodies、irons_spell_books）、`extra` 动画、作者头像。`ysm.json` 去掉对应的条目和 `extra_animation*`，`authors` 里去掉 `avatar` 字段。
- **新增** `animations/horizon.animation.json`，在 `ysm.json` 的 `files.player.animation` 中登记为 `horizon`。内容是 `hold_mainhand:knap`、`hold_offhand:knap` 和 `swing:knap`，按现有 knapready、knapstrike、knapbounce 的姿态手写关键帧。
- **授权**：作者和 CC0 声明保留，`tips` 加一句“由 voxel-horizon 修改”。

## 加载与错误处理

- 子项目 1 中，游戏只在启动时加载内置默认模型。文件夹读取用于测试，以后的玩家模型目录也会用到。
- 模型包的贴图由 Bevy 加载；网格在模型包加载完成后生成。

| 情况 | 处理 |
|---|---|
| Molang 解析失败 | 该表达式变成常量 0。加载结束时 `warn` 一次，写明数量和前 5 处位置（文件、动画、骨骼、通道、时间）。 |
| 不认识的内建变量 | 常量 0，在同一条 `warn` 里列出名字。 |
| 动画引用了不存在的骨骼 | 忽略。 |
| JSON 格式错误、缺少必需文件、父骨骼缺失、骨骼成环 | 整个模型包加载失败，错误信息带文件路径。 |
| 内置默认模型加载失败 | `error` 日志，不显示角色，游戏继续运行。 |

## 删除

- `avatar/` 下的 `rig.rs`、`clip.rs`、`shape/`、`playback.rs` 和 `state.rs` 中的旧动画选择。
- `assets/shapes/player.shape.json`、`assets/textures/player.png`。
- `tools/texgen/avatar.py`、`tools/texgen/poses.py`，以及 `texgen.py` 中调用它们的代码。
- `crates/voxel-game/examples/avatar` 改用新系统。

## 测试

`crates/voxel-ysm/tests/`：

- **Molang**：
  - 优先级：`1 + 2 * 3 == 7`；
  - `v.a ?? 5`：v.a 未设值时得 5，设为 0 时得 0；
  - `0 ? 1` 得 0；
  - 2.x 下 `1/0` 得 0；
  - `Math.Abs(-1)` 得 1；
  - `'a' == 'a'` 得 1；
  - `loop(2000, …)` 只执行 1024 次；
  - 多行 `timeline` 合并后，各行按顺序执行。
- **几何体**：用一个 2×3×4 的 cube 样例，检查 box UV 各面的 UV 矩形、`mirror` 后东西两面互换，以及绕 Y 轴转 90° 后的顶点坐标。
- **动画**：pre/post 在关键帧两侧取不同值；一段已知的 Catmull–Rom 取值；循环、停末帧和单次三种模式在超过长度时的值；省略 `animation_length` 时的推算长度。
- **控制器**：
  - 主动画优先级：水中且移动选 `swim`，空中选 `jump`，冲刺选 `run`；
  - 主动画缺失时回到 `idle`；
  - 名称查找链：`swing:knap` 缺失时回退到 `swing_hand`；
  - 进入过渡 0.1 s 后到达首帧；
  - `parallel` 叠加旋转，但覆盖位置。
- **语料**：内置默认模型完整加载，解析失败 0 条，没有不认识的内建变量。

`voxel-player` 测试：

- 第一人称下主模型不可见，手臂可见；后视角相反。
- 手持物的父实体是挂点骨骼。
- 游戏状态到主动画名的映射，以及打制期间的 hold 和 swing 动画名。

**实机验证**：在当前桌面运行 avatar 示例，截图包括：后视角的 idle、walk、swim、挖掘，第一人称低头，以及打制。

**性能**：最高画质帧时间与改动前相比不回退；角色更新（上下文、控制器、写骨骼）的 CPU 时间不超过 0.2 ms。
