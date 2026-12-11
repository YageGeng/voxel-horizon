# YSM 社区模型兼容（子项目 4）

用 25 个公开许可的社区模型（官方仓库内置的酒狐包 22 个，CC BY-NC-SA 4.0；linxiting890 的 Reme、Mamehinata、Mili，CC BY 4.0）检查运行时，补上它们实际用到、而现在解析失败或读成 0 的 Molang 写法和查询。原路线图的子项目 4（声音、lang、GUI 预览）顺延为子项目 5。

## 目标

- 函数返回的向量可以取分量：`ysm.bone_rot('X').x`、`ysm.bone_pos('X').y`、`ysm.bone_scale('X').z`，语义与官方 `ModelBuiltins` 一致。
- 游戏里没有的生存状态给出合理的固定值，不再读 0 误触发饥饿、濒死一类动作。
- 可以算出来的查询按官方语义实现：位置、位移、世界时间、移动输入、视线朝向、眨眼、当前贴图名。
- 验收：
  - `ysm_report` 跑这 25 个模型，除下面“不做”里的两类外，没有解析失败的表达式，“不认识的名字”列表为空。
  - 实机截图（站立、行走）中，站立时不再出现抬手到脸边的饥饿动作，K螺诺亚和纸板头顶不再有悬空的细棍；若仍有，查明原因再定。
- 每帧不新增内存分配和字符串查找：骨骼名在编译期解析成编号。

## 不做

- 作者写坏的表达式，如 `ysm.food_level<=6?1 5:0`、多出一个 `)`：官方 3.0 解析器同样拒绝，继续整条读 0。
- 别的模组的变量：`ctrl.has_sophisticated_backpack`、`tlm.is_sitting` 等，继续读 0 并留在报告里。
- `q.is_item_name_any`：这个游戏没有原版物品，模型里比较的都是 `minecraft:` 物品名，结果恒为假。作为已知函数返回 0，不进报告。
- 数组、`->` 指向其他实体：单机且模型没有用到，维持现状。
- 生命、饥饿、盔甲等真实系统：游戏有了这些系统后再把固定值换成真实值。

## 现状

- 检查工具 `voxel-ysm/examples/ysm_report.rs` 已经写好：按游戏的方式加载模型文件夹里的每个模型，打印骨骼数、动画数和诊断。
- 25 个模型都能加载。失败的表达式绝大多数是 `ysm.bone_rot('…').x`：词法分析器不认 `)` 后面的 `.`，整条表达式读 0。K螺诺亚 74 处、纸板 68 处、汉服 34 处，宇航员 5 处，都是头发和胸部的摆动。
- 读成 0 的查询（出现次数从多到少）：`q.is_sneaking`、`ysm.food_level`、`q.position_delta`、`q.time_stamp`、`ysm.input_vertical`、`q.position`、`ysm.input_horizontal`、`ysm.has_helmet`、`q.health`、`q.max_health`、`ysm.is_close_eyes`、`q.eye_target_y_rotation`、`ysm.armor_value`、`ysm.has_*` 其余盔甲位、`ysm.texture_name`、`q.is_item_name_any`。
- `ysm.bone_rot`、`bone_pos`、`bone_scale` 现在是 `Function::Inert`，返回 0。
- `Value` 只有 `Unset`、`Number`、`Text` 三种；`Env` 带变量、状态、主状态、动画时间、随机数和除法规则；`EntityState` 是每帧由 voxel-player 填的 `Copy` 结构。
- `Animator` 持有上一帧提交的身体姿态 `committed` 和手臂姿态；`Pose` 存每根骨骼相对静止姿态的偏移（YSM 坐标系，弧度、方块）。

## 设计

### 向量与取分量

- `Value` 增加 `Vector(Vec3)`。当数字读时为 0，当条件读时为真（与 `Text` 一致）；`==` 按三个分量比较。
- 词法：`)` 之后（可隔空白）出现的 `.` 产生符号 `.`；其他位置的点仍属于名字或数字，`v.a.b` 这类变量名不受影响。
- 语法：`.` 是后缀运算，优先级与调用相同，后面必须是名字。`x`、`y`、`z` 取对应分量；其他名字、或左边不是向量时读 `Unset`。编译成 `Expr::Member(Box<Expr>, Axis)`。

### 骨骼查询

- `ysm.bone_rot(name)`、`ysm.bone_pos(name)`、`ysm.bone_scale(name)`：参数是字符串字面量时，在编译期按动画文件找骨骼的同一规则换成骨骼编号，生成 `Expr::Bone(kind, Option<u16>)`；找不到的骨骼、非字面量参数都记为 `None`。
- 新增 `Program::compile_for(src, layout, unknown, skeleton)`；动画编译时传入所属模型（身体或第一人称手臂）的骨架。轮盘单选语句仍用 `Program::compile`，骨骼查询一律当作找不到。
- 求值读**上一帧提交的姿态**（身体程序读身体姿态，手臂程序读手臂姿态），换回作者书写的单位和方向，即采样时换算的逆运算：
  - `bone_rot`：静止旋转加偏移，转成度，X、Y 取反（官方：`-deg(rx), -deg(ry), deg(rz)`）。
  - `bone_pos`：位置偏移转回像素，X 取反。
  - `bone_scale`：缩放原样。
- 找不到骨骼：`bone_rot` 返回零向量（官方如此），`bone_pos`、`bone_scale` 返回 `Unset`。
- 读上一帧而不是本帧半成品：结果稳定、与求值顺序无关。头发物理都是用相邻两帧的差值，一帧延迟看不出来。
- `Env` 增加可选的 `bones: Option<BoneView>`（骨架和上一帧姿态的引用）和 `texture: Option<&Arc<str>>`，`Animator` 建 `Env` 时传入；不复制姿态，读贴图名不分配。

### 固定值

| 名字 | 值 | 理由 |
|---|---|---|
| `ysm.food_level` | 20 | 饱食度满 |
| `q.health`、`q.max_health` | 20 | 满血 |
| `ysm.armor_value` | 0 | 没有盔甲 |
| `ysm.has_helmet`、`has_chest_plate`、`has_leggings`、`has_boots`、`has_elytra` | 0 | 没有盔甲和鞘翅 |
| `q.is_sneaking` | 0 | 游戏没有潜行 |

### 计算的查询

`EntityState` 增加以下字段，由 voxel-player 每帧填写；查询直接读字段。

| 名字 | 字段与含义 | 官方来源 |
|---|---|---|
| `q.position(axis)` | `position: Vec3`，玩家脚下的世界坐标，axis 0/1/2 取 x/y/z，其他值读 `Unset` | `PositionComponent.position` |
| `q.position_delta(axis)` | `position_delta: Vec3`，本帧位移（方块）：速度 × 本帧时长 | `PositionComponent.positionValue(delta)` |
| `q.time_stamp` | `time_stamp: f32`，世界的 `DayTime.ticks`（首个日出起的刻数），没有世界时为 0 | `WorldBuiltins.timeStamp`（`getDayTime`） |
| `ysm.input_vertical`、`ysm.input_horizontal` | `input: Vec2`（x 左右、y 前后），本帧水平位移相对视线方向的单位分量：向前为正的前后分量、向右为正的左右分量；水平位移小于 1e-4 方块时都为 0 | `PositionComponent.relativeMoveInput` |
| `q.eye_target_y_rotation`、`q.eye_target_x_rotation` | 视线的世界偏航与俯仰（度），与 `q.body_y_rotation`、`ysm.head_pitch` 同一约定 | `EntityBuiltins.captureOrientation` 的 `getViewYRot`/`getViewXRot` |
| `ysm.is_close_eyes` | `life_time` 折成刻（×20）后对 90 取余，落在 (85, 90) 时为真：约每 4.5 秒眨眼 0.25 秒 | `EntityBuiltins.captureOrientation` |

- `q.position` 和 `q.position_delta` 是带一个参数的函数，按 `Function` 解析；其余是无参查询。
- `ysm.texture_name`：读 `Env::texture`，得到 `Value::Text`（克隆 `Arc`）。`Animator` 保存当前贴图名（`set_texture(name)`），voxel-player 在挂上模型和切换贴图时调用。

### 报告工具

- `ysm_report` 随本子项目提交，用作验收。

## 边界情况

| 情况 | 结果 |
|---|---|
| `bone_rot` 的骨骼不存在 | 零向量，取分量为 0 |
| 对数字或 `Unset` 取 `.x` | `Unset`，读 0 |
| 第一帧（还没有提交过的姿态） | 静止姿态 |
| 模型切换后 | 新的 `Animator` 从静止姿态开始 |
| 暂停或 `delta_time` 为 0 | `position_delta` 为 0，输入为 0 |

## 测试

- voxel-ysm：
  - 词法和语法：`ysm.bone_rot('a').x` 能编译；`(v.a).x` 读 0（不是向量）；`v.a.x` 仍是一个变量名。
  - 骨骼查询：给定上一帧姿态，`bone_rot`、`bone_pos`、`bone_scale` 的分量与关键帧书写值一致；骨骼不存在时的返回。
  - 固定值和新查询读出 `EntityState` 的字段。
  - `ysm.texture_name == 'x'` 随 `set_texture` 变化。
- voxel-player：`EntityState` 的位置、位移、输入、视线朝向和眨眼由玩家状态正确填写（向前、向右走时输入的符号）。
- 验收：`ysm_report` 跑 25 个模型；实机截图 4 个模型的站立和行走。

## 实现顺序

1. 向量、取分量、骨骼查询（解析失败的主因）。
2. 固定值和计算的查询。
3. 跑报告、实机截图，处理剩下的问题（悬空细棍）。
