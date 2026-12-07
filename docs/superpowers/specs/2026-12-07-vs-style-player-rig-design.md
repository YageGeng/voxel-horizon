# 复古物语式人物骨骼与关键帧动画

## 目标

- 第一人称和第三人称共用同一套骨骼和动画，看到的手臂、握姿和挥动完全一致。
- 人物比例、骨骼层级和动作节奏参照复古物语的 seraph：修长、有脖子、躯干两节、四肢各两节。
- 动作由数据驱动的关键帧动画实现，每个动作都有第三人称版本和 `-fp` 版本。
- 交付时附带第一、第三人称的预览渲染图。

## 版权边界

seraph.json 的几何、关键帧和贴图都是复古物语的版权资产，项目规则也要求只学风格、不复制资产。本设计只借用它的架构：单一骨骼、`-fp` 变体、关键帧格式，以及它的比例和节奏。所有盒子尺寸、关键帧数值和贴图都由 `tools/texgen` 重新制作，不读取 `/opt/vintagestory` 下的任何文件。

## 现状问题

- 第三人称是一套身体骨骼，第一人称是另外挂在相机上的 `ViewForearm`/`ViewHand`，两边由 `Stroke::shoulder/elbow` 和 `Stroke::view_arm` 两套无关的公式摆姿势，不可能一致。
- 现在的模型是 64 像素高的粗壮方块人：头直接坐在肩上，另有手、脚、鼻子、袖子等独立部件，比例和气质都不像复古物语。

## 形状与骨骼

单位是 1/16 方块，全身高 28.8 单位（1.8 m）。

```
root（脚底，跟随朝向）
└─ LowerTorso（髋，约 14.5 高）
   ├─ UpperTorso（腰）
   │  ├─ Neck ─ Head（眼睛约 26 高 ≈ 1.62 m = Player::EYE_HEIGHT）
   │  ├─ UpperArmR ─ LowerArmR ─ ItemAnchor（右手握点）
   │  └─ UpperArmL ─ LowerArmL ─ ItemAnchorL
   ├─ UpperLegR ─ LowerLegR
   └─ UpperLegL ─ LowerLegL
```

- 手臂和腿都只有两节。拳头画在前臂末端，脚画在小腿末端，不再有单独的手和脚关节，共 12 个关节。
- 比例修长偏瘦：
  - 上臂约 2.5×6.5×2，前臂约 2.2×7.5×2；
  - 大腿约 3.8×8×3，小腿约 3.5×9×3；
  - 躯干分上下两节，静止时略带倾斜；有脖子，头约 5×5×5。
- 衣物和头发是同一关节下略微放大的子盒子：衬衫、袖口、裤子、靴筒、两层头发。它们随关节一起动，不需要额外处理。
- 文件 `assets/shapes/player.shape.json`（与 `textures/player.png` 一样由 `AssetServer` 直接加载）：
  - `elements` 树，每个元素有 `name`、`from`、`to`、`rotationOrigin`、`rotationX/Y/Z`、`faces`（`texture`、`uv`）、`children`；
  - 顶层有 `textureWidth/Height` 和 `animations`。
- 贴图：
  - 重写 `tools/texgen/avatar.py`，按每单位 2 像素（等于每方块 32 像素）生成 `assets/textures/player.png`。
  - 装束沿用现在的原创设定：亚麻衫、皮带、羊毛裤、短靴、深棕短发。
  - 盒子的展开排布只在生成器里定义一处，`player.shape.json` 和 `player.png` 都从它产出。

## 动画数据

- 每个动作：
  - `code`、`quantityframes`（30 帧/秒）；
  - `onAnimationEnd`：`Repeat`、`Hold` 或 `Stop`；
  - `keyframes: [{ frame, elements: { 关节名: { rotationX/Y/Z, offsetX/Y/Z } } }]`，数值是相对静止姿态的增量，单位为度和 1/16 方块。
- 第一版动作。每个都有 `-fp` 版本：
  - 移动：`idle`、`walk`、`sprint`、`jump`、`fall`、`land`、`swim`、`swimidle`；
  - 工具：`pickaxe`、`axechop`、`shoveldig`、`breakhand`；
  - 手持待机：`helditemready`（工具）、`holdblock`（方块和其他物品）；
  - 放置和交互：`placeblock`、`interact`。
- 所有关键帧由 `tools/texgen` 中的 Python 表生成，不手改 JSON。

## 加载与播放

- 自定义 Bevy `AssetLoader` 把 `player.shape.json` 读成 `PlayerShape` 资产，包括：
  - 元素树；
  - 每个元素的网格，沿用现在 `skin.rs` 的盒子网格代码，改为读取每个面的 UV（`voxel-block` 的烘焙器绑定物品贴图数组，不适用）；
  - 每个动作的 `AnimationClip`。加载时把静止姿态合进关键帧：旋转转成四元数做球面插值，位移做线性插值。只在提到某个关节的关键帧之间为它插值。
- 关节实体带 `Name` 和由关节路径生成的 `AnimationTargetId`，网格直接挂在关节实体上，不需要中间节点。
- 用 `AnimationGraph` 和 `AnimationPlayer` 播放，分两层：
  - **移动层**（全身）：动作之间约 0.15 s 交叉淡入淡出；走路和疾跑的播放速度跟水平速度挂钩。
  - **动作层**（遮罩为上躯干和双臂）：动作层播放时，移动层对手臂这一组的遮罩被关掉，所以可以边走边挖。
- 程序化叠加在动画之后执行：
  - 第三人称：头和颈跟随视线俯仰，上躯干分担约 25%。
  - 第一人称：根节点绕眼睛高度应用全部俯仰，手臂始终固定在画面里。

## 状态选择

`AvatarState` 系统每帧读取 `OnGround`、水中状态、水平速度、`sprint`、`HandSwing`、手持物品的类别（镐、斧、铲、方块、其他）、放置/交互事件和 `PlayerView`，决定两层各播放哪个动作。`PlayerView::First` 时一律选 `-fp` 版本。

- 移动层：水中时选 `swim` 或 `swimidle`；离地时上升选 `jump`、下落选 `fall`；刚着地播放 `land`；在地上按速度选 `idle`、`walk` 或 `sprint`。
- 动作层：挥动时选当前物品对应的挥动动作；放置或交互时播放对应的短动作；否则播放手持待机姿态，空手时关闭动作层。
- 挥动动作的时长对齐 `HandSwing::PERIOD`，下砸的最低点落在击中的相位上。

## 第一人称渲染与手持物品

- 删掉挂在相机上的前臂，第一人称和第三人称都用身体骨骼。
- 第一人称时，头、颈、躯干、腿的网格设为隐藏，只显示双臂和手里的物品，全部用主相机渲染，光照和后处理与世界一致。
- 防穿墙：`-fp` 动作把手臂收在眼前约 0.35 m 以内。贴墙挥动时工具头可能短暂插进方块，这是已接受的代价。
- 只有一个握点：`ItemAnchor`，取代现在的两个 `RightHandGrip`。物品按当前视角选用 `firstperson_righthand` 或 `thirdperson_righthand`；切换视角时 `HeldModel::follow` 重新套用。工具、方块和平面物品的模板数值都要按新握点重新调整。
- 阴影：第一人称时隐藏的身体不投影，可见的手臂和物品也不投影；第三人称照常投影。

## 删除

- `avatar/pose.rs` 里的 `Stroke`、`Pose` 和手写的关节公式；
- `avatar/skin.rs` 的 `SkinPart` 表；
- `rig.rs` 里写死的 `Joint` 枚举和锚点，改为根据形状文件生成；
- `Joint::ViewForearm`、`Joint::ViewHand`、`RightHandGrip::FirstPerson` 及相关缩放常量。

## 测试

- 形状加载：解析生成的 `player.shape.json`，确认关节树完整、每个动作都有 `-fp` 版本，关键帧里的关节名都存在。
- 动画转换：在关键帧时刻采样 `AnimationClip`，结果等于静止姿态加上增量；两帧之间用球面插值。
- 状态选择：给定输入组合，输出预期的移动层和动作层动作；第一人称选中 `-fp` 版本。
- 挥动同步：镐的动画在击中相位处于下砸的最低点。
- `voxel-player/tests/held.rs`：物品挂在 `ItemAnchor` 下，切换视角后换用另一套显示变换。
- texgen 自检：每个面的 UV 都落在 `player.png` 已绘制的区域内。
- 预览：在隔离的 KWin 虚拟会话中运行 `avatar` 示例截图并交付：
  - 第三人称：静止、走路、疾跑、挥镐、挥斧、挥铲、游泳，以及正面、侧面、背面三个角度；
  - 第一人称：静止、走路、挥镐、挥斧、挥铲、放置方块；
  - 一张与旧模型的对比图。

## 修订（2026-12-07）：沉浸式第一人称

用户要求第一人称看到的就是第三人称模型本身，不能两个视角两套渲染。以下内容取代正文中关于 `-fp` 动作、第一人称根节点俯仰、单独第一人称握持和"只显示手臂"的描述：

- 两个视角播同一套动作，不再生成 `-fp` 版本；俯仰在两个视角都由胸 25%、颈 35%、头 40% 分担。
- 第一人称只隐藏颈、头和头发，身体其余部分照常显示并投影；低头能看到自己的身体。
- 相机固定在眼高（不随头部动画晃动）。模型整体后移 `EYE_FORWARD`（脸的正面，2.75/16 米），让模型的眼睛和相机、瞄准射线起点重合。
- 手持物品只用 `thirdperson_righthand` 一套变换；工具缩放 0.42。
- 比例调整：胸 6.5 宽 × 4.5 厚，手臂 2 宽 × 3 厚并一半嵌进躯干（肩宽约 9.5），头 5 × 5 × 5.5，腿前后厚、左右窄。
- 握持姿势要让工具头从眼睛看过去落在默认 45° 视野内（测试 `tool_heads_are_seen_from_the_eyes`）。
