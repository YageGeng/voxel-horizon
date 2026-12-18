# 光影设置与后处理

> 2026-12-18 部分现行。抗锯齿或 HDR 改变渲染管线时，设置仍即时写入，画面切换时机以[实时切换相机渲染格式](2026-12-18-live-camera-format-design.md)为准。

光影改进的第 0、1 步，观感参考 Complementary Unbound，管线和设置界面参考 Iris。整体路线：

| # | 子项目 | 内容 |
|---|---|---|
| 0 | 画质框架 | 档位扩为 低／中／高／极高／自定义，加"光影设置"子页，每个效果有开关、等级或强度 |
| 1 | 后处理 | 抗锯齿（MSAA／SMAA／TAA），泛光，色调映射与饱和度，锐化，随眼睛处光照的曝光适应；曝光一致的自定义光照与发光 |
| 2 | 大气与雾 | 太阳方向散射光晕，体积光束，随时间变化的晨雾和夜雾，洞穴雾，水下雾 |
| 3 | 水体 | 屏幕空间反射，折射，焦散，岸边泡沫 |
| 4 | 漫反射与环境光 | SSAO，软阴影，天光环境色，彩色方块光，手持光源 |
| 5 | 通用反射 | 冰、金属、湿润表面的反射和高光 |

本文只覆盖 0 和 1，2–5 各自另写 spec。后续子项目把系统放进本文建立的管线阶段，往 `ShaderOptions` 里加自己的分类，不改本文的结构。

## 现状

- 画质只有 `TerrainQuality { Performance, High }` 两档，`settings.toml` 里存为 `graphics = "Auto" | "Performance" | "High"`：
  - 性能档：无 MSAA，阴影图 1024，2 级联；
  - 高画质档：4×MSAA，阴影图 2048，4 级联。
- `CameraEnvironment::bundle()` 写死了 `Exposure { ev100: 13 }` 和 `Tonemapping::AcesFitted`。没有泛光、TAA、调色和锐化。
- 地形不进深度预通道（`VoxelExt::enable_prepass` 返回 false）。在核显上，这比把地形画两遍省约 1 ms。水面要用的深度，由 `WaterPlugin::copy_bed_depth` 在不透明通道之后拷进预通道深度纹理。
- 掉落物和手持物品同样用 `VoxelMaterial`（`drops/render.rs`），所以也不进预通道。
- **体素着色器里的自定义光照项不随曝光变化。** Bevy 的 PBR 输出已经乘了 `view.exposure`，但它后面加上的几项是绝对显示值：
  - 方块光 `albedo · 暖色 · lamp²`（`cell_light.wesl`）；
  - 不打阴影的面的日光份额（`voxel.wesl`）；
  - 水体散射（`water_optics.wesl`）；
  - 碎屑粒子的日光表项和方块光项（`particle_surface.wesl`、`particle_surface_vertex.wesl`）。
  所以改曝光时，洞穴里只靠方块光照亮的地形亮度不变。
- **没有超出显示范围的光源。** 火把最亮约为 albedo × 0.87，没有发光项。之前的"光影"一步因此没有采用泛光。

## 渲染路径

保持前向渲染加自定义体素材质，不改用延迟渲染。理由：

- Bevy 的 SSR 只支持延迟渲染，而且只作用于不透明表面。我们的水是前向混合的透明面，改成延迟渲染，水面反射也还得自己写。
- 改延迟渲染要把方块光、植物透光、打包顶点都塞进 G-buffer，改动最大；延迟渲染也不支持 MSAA。

TAA、泛光、调色、CAS 锐化、SMAA 直接用 Bevy 现成的。Bevy 没有的效果在我们自己的着色器和通道里实现。

## 管线阶段

Bevy 0.20 的渲染图是 `Core3d` 调度里的一串系统。新增 `ShaderStage` 系统集，按 Iris 的阶段命名，固定在 Bevy 的调度点上。后续子项目把系统放进对应阶段即可：

| Iris 阶段 | `ShaderStage` | Bevy 中的位置 | 本步内容 | 后续子项目 |
|---|---|---|---|---|
| `shadow` | — | Bevy 方向光级联阴影 | 阴影分辨率、级联数随档位 | 软阴影（4） |
| `gbuffers` | — | 预通道、`main_opaque_pass_3d` | 物品进预通道 | — |
| `deferred` | `Deferred`，然后 `DeferredDepth` | `main_opaque_pass_3d` 之后，`main_transparent_pass_3d` 之前 | `Deferred`：读预通道自身深度的通道，新增地形运动矢量（仅 TAA）；`DeferredDepth`：用完整场景深度覆盖预通道深度，已有的水床深度拷贝 | 场景颜色拷贝、SSR 输入（3） |
| `gbuffers_water` | — | `main_transparent_pass_3d` | 不变 | 水面 SSR、折射、焦散（3） |
| `composite` | — | `Core3dSystems::EarlyPostProcess`，TAA 之前 | 无 | 子项目 2 加 `ShaderStage::Composite`，放半分辨率体积光 |
| `final` | — | Bevy 的 TAA、泛光、色调映射、SMAA、CAS | 由选项开关 | — |

- `ShaderStage::Deferred` 指的是 Iris 的阶段名，和 Bevy 的延迟渲染无关，代码注释里写明。
- Iris 的 `prepare` 阶段，对应主世界里填写游戏状态的系统（见下）。
- Iris 里可编程的 `colortex` 缓冲和光影包加载都不做：每个阶段只放固定的效果，中间纹理用到时再单独建。

### TAA 的运动矢量

> 已更新（[性能优化](2026-12-10-performance-design.md)）：地形和物品现在都进预通道，共用 `VoxelMaterial`，`ItemMaterial` 已删除；全屏通道改名 `CameraMotion`，只补预通道没画到的像素（天空）。下文是当时的设计。

TAA 需要深度和运动矢量。`MaterialExtension::enable_prepass` 是静态函数，进不进预通道按材质类型固定，不能随档位切换。

**地形**在所有档位都不进预通道。TAA 档在 `Deferred` 阶段加一个全屏通道 `TerrainMotion`，在深度拷贝之前运行：

- 此时预通道深度里只有进了预通道的实体，主深度里是完整场景。
- 某个像素的预通道深度不为 0，且等于主深度，说明最前面是实体，保留预通道写下的运动矢量。
- 否则最前面是地形或天空。地形不会动，用齐次坐标按当前深度和上一帧的视图矩阵重投影；天空深度为 0，得到 w = 0 的方向，自然只按旋转重投影，不需要特殊处理。公式与 Bevy 的 `background_motion_vectors.wesl` 一致（去抖动矩阵，乘 `vec2(0.5, -0.5)`）。
- 然后照常把主深度拷进预通道深度，TAA 和水面读到的都是完整场景的深度。
- 这个通道会覆盖天空像素，所以 TAA 档同时加上 `NoBackgroundMotionVectors`，省掉 Bevy 自己的天空运动矢量通道。
- TAA 要求 `Msaa::Off`，这个通道只处理单采样纹理。
- 开销是一次全屏读写，比把地形再画一遍便宜，也不改现有地形材质。

**物品**会移动，掉落物会浮动，手持物品跟着相机走，不能当作静止地形处理。所以开 TAA 时，掉落物、手持物品和副手的燧石核改用单独的材质类型 `ItemMaterial`：

- 它和 `VoxelMaterial` 共用绑定和着色器，只是 `enable_prepass` 为 true。
- 预通道片元着色器（`voxel_prepass.wesl`）在定义了 `MOTION_VECTOR_PREPASS` 时输出运动矢量。
- 物品实体只带 `ItemSurface(Layer)`，由渲染侧按抗锯齿挂上材质：开 TAA 时用 `ItemMaterial`，否则用地形的 `VoxelMaterial`，不进预通道、只画一遍。新物品由观察者在生成时挂上；切换抗锯齿时统一替换。
- 两帧之间的重投影在 CPU 上按视图预先合成两个矩阵（当前裁剪→当前去抖动裁剪、当前裁剪→上一帧去抖动裁剪），着色器每个像素只做两次矩阵乘向量。

**接受的残留拖影：**
- Hanabi 碎屑粒子不写运动矢量，会被当作静止地形。它们寿命不到一秒，接受轻微拖影。
- 水面、玻璃等透明面也不写运动矢量，取的是背后物体的运动矢量。对缓慢起伏的波纹影响很小，接受。

**切换相机时重置历史**：玩家相机和旁观相机（F4）会共用同一组历史纹理。相机重新激活时，把 `TemporalAntiAliasing.reset` 置为 true。

### 游戏状态

参照 Iris 提供给光影包的那些变量，后续子项目会用到这些游戏状态：

| 字段 | 对应 Iris 变量 | 用途 |
|---|---|---|
| `eye_light`（眼睛处的天光和方块光，0–1） | `eyeBrightnessSmooth` | 曝光适应（1）、洞穴雾（2） |
| `underwater` | `isEyeInWater` | 水下雾（2）、水下光束（3） |
| `held_light` | `heldBlockLightValue` | 手持光源（4） |

- 本步只有 CPU 侧的曝光适应会用到。所以 `eye_light` 作为字段加到已经提取到渲染世界的 `CameraEnvironment` 上，和已有的 `underwater` 放在一起，由 `voxel-world` 每帧在眼睛所在的格子取光写入。
- 光场还没准备好时保留原值。初始值是 `(1, 0)`，即露天白天，所以进入世界时不会闪一下。
- 着色器侧的 `ViewState`，等第一个要读它的着色器（子项目 2 的洞穴雾）出现时再建。届时照 `WaterScene` 的做法放进一个共享 `ShaderBuffer`，挂到体素材质上。原因是材质的绑定组被所有视图共用，拿不到各视图自己的绑定。这个做法要求同一时刻只有一个活跃的世界相机。
- 帧序号、TAA 抖动、太阳方向和昼夜，都用 Bevy 和 `DayTime` 已有的数据，不重复提供。

## 曝光一致的自定义光照与发光

曝光适应和泛光都要求场景亮度按同一个尺度变化，所以先修正现状里的两个问题。

**自定义光照项随曝光缩放。** 在共享库 `cell_light.wesl` 里加一个函数：

```
relative_exposure(exposure) = exposure / exposure(EV 13) = exposure × 1.2 × 2¹³
```

现状里列出的四项都乘上它：

- 方块光项：`illuminate_cell` 增加一个参数。
- 不打阴影的面的日光份额：在 `voxel.wesl` 里乘。
- 水体散射：`water_scatter` 增加一个参数。水面片元和水下通道都从各自的 `view.exposure` 算出它再传进去。
- 碎屑粒子：`surface_skylight` 的日光表项和传给 `illuminate_cell` 的方块光项都乘，在 `particle_surface.wesl` 和 `particle_surface_vertex.wesl` 里改。

EV 13 时这个乘数是 1，所以现有画面和回读测试的结果不变。

**纹理发光。** 用 `.mcmeta` 给纹理声明发光：

```json
{ "emission": { "strength": 6.0, "threshold": 0.55 } }
```

- 纹理数组构建时生成一张"每层发光"表，作为体素材质的一个存储缓冲。它和动画表一样按数组层索引，每层存 `[strength, threshold]`，没有声明的层为 0。
- 片元着色器的计算：`mask = smoothstep(threshold, threshold + 0.15, max(texel.r, texel.g, texel.b))`，然后 `color += albedo × strength × mask × relative_exposure`。
- 只有足够亮的纹素发光：火把头的燃烧部分发光，木棍不发光。Complementary 的集成 PBR 也是这样按纹素颜色启发式地给原版纹理加发光。
- 本步给 `torch`、`furnace_front_on`、`lamp` 三张纹理加上发光。`.mcmeta` 是元数据，不是 PNG，按美术规则可以直接手写。`strength` 和 `threshold` 在实机截图里校准，目标是火把在泛光 50% 时有明显溢光，而纹理细节不糊。

## 档位与选项

### 选项目录（`voxel-render`）

- 本步共有三个子结构：`shadows`、`lighting`（纹理发光）、`post`。

- `ShaderOptions` 是当前生效的参数，**替代 `TerrainQuality`**。它按设置页的分类组织成子结构，每个后续子项目只加自己那个子结构：

  ```rust
  pub struct ShaderOptions {
      pub shadows: ShadowOptions,
      pub post: PostOptions,
      // 2–5 依次加 atmosphere、water、lighting、reflections
  }
  ```

- `ShaderOption` 是一个枚举，每个选项一个变体，构成选项的**值目录**，和 `ShaderOptions` 放在同一个 crate。它负责：
  - `ALL`：全部选项；
  - `domain()`：取值域，是 `Choices(数量)`、`Range { 范围, 步长 }` 或 `Flag` 之一；
  - 在 `ShaderOptions` 上读写这个值的 `get` 和 `set`。`set` 会夹到范围内并吸附到步长，选择项取模。值统一用 `OptionValue`（`Index`、`Number`、`Flag`）传递。
- 目录之上的公共操作：
  - `ShaderOptions::repair` 对 `ALL` 逐项 `set(get)`，NaN 换成默认值。有修正时记一条 `warn`。
  - `ShaderOptions::differs(&self, other, option)` 判断某一项是否不同，用于改动标记。
- `ShaderProfile { Low, Medium, High, Ultra }` 的 `options()` 给出整套参数。`From<DeviceType>`：核显和 CPU 对应 `Low`，其余对应 `High`。
- `AutoProfile` 资源记录"自动"实际选中的档位。`VoxelRenderPlugin` 先以 `High` 初始化它，游戏启动时按显卡类型覆盖。

### 设置存储（`voxel-player`）

`ShaderSettings` 存进 `settings.toml` 的 `shaders` 子表：

- `preset: ShaderPreset`，取值为 `Auto | Low | Medium | High | Ultra`，表示玩家选的档位，也就是来源档；
- `custom: bool`；
- `options: ShaderOptions`。

规则：
- 不是自定义时，生效的选项 = 来源档的选项（自动档按 `AutoProfile` 解析）。
- 在子页里改任一项后，`custom` = 改后的选项是否和来源档不同。**只和来源档比较**：在"自动"下改一项再改回去，仍然是"自动"；在"高"上把阴影调到 4096，显示"自定义"，不会跳成"极高"。
- "重置为此档"把 `custom` 设为 false。循环档位按钮时也把 `custom` 设为 false。
- 非自定义时，`options` 始终写成生效值（包括"自动"解析出的档位，由游戏在应用选项时回写），所以文件里看到的就是实际参数。手改文件要同时设 `custom = true`。

TOML 示例：

```toml
[game.shaders]
preset = "High"
custom = true
[game.shaders.options.post]
bloom = 0.75
```

- **`shaders` 子表里的字段名一旦发布就不得重命名或删除。** `bevy_settings` 会整体反序列化这张子表，遇到未知键会把整组光影设置静默重置成默认值。后续子项目只能新增字段。缺省的键取**低档**的值：手调过的自定义设置升级后，新加的效果默认是关闭或最省的，不会在核显上突然多出开销。
- 旧版本顶层的 `graphics` 键会被加载器忽略，等同于"自动"。不做迁移：迁移需要一直保留一个只为兼容存在的类型。

### 本步的选项与四档默认值

| 分类 | 选项 | 取值 | 低 | 中 | 高 | 极高 |
|---|---|---|---|---|---|---|
| 光照与阴影 | 阴影分辨率 | 1024 / 2048 / 4096 | 1024 | 2048 | 2048 | 2048 |
| 光照与阴影 | 阴影级联 | 2 / 4 | 2 | 4 | 4 | 4 |
| 光照与阴影 | 纹理发光 | 开 / 关 | 关 | 开 | 开 | 开 |
| 后处理 | 抗锯齿 | 关 / SMAA / MSAA×4 / TAA | 关 | SMAA | TAA | TAA |
| 后处理 | 锐化（CAS） | 0–100%，步长 5% | 0 | 0 | 30% | 30% |
| 后处理 | 泛光 | 0–100%，步长 5%，0 即关闭 | 0 | 50% | 50% | 50% |
| 后处理 | 曝光适应 | 开 / 关 | 关 | 开 | 开 | 开 |
| 后处理 | 曝光补偿 | −2 … +2 EV，步长 0.25 | 0 | 0 | 0 | 0 |
| 后处理 | 色调映射 | ACES / AgX / TonyMcMapface | ACES | ACES | ACES | ACES |
| 后处理 | 饱和度 | 0.5–1.5，步长 0.05 | 1.0 | 1.0 | 1.0 | 1.0 |

- 低档与原"性能"档完全相同：阴影、抗锯齿一致，并且关闭纹理发光和曝光适应。这两项各自让体素片元着色多出几条指令，在树叶过度绘制很重的视角下，核显要多花约 9 ms（见"开销"）。中档与原"高画质"档相同，另外加上泛光、纹理发光和曝光适应。
- 纹理发光和随曝光缩放的自定义光照都编进体素材质的管线特化（`VoxelFeatures`，着色器定义 `VOXEL_EMISSION`、`VOXEL_EXPOSURE`）。关闭时着色器里没有对应的计算。曝光缩放在曝光适应开启或曝光补偿不为 0 时打开；否则 EV 恒为 13，缩放系数恰好为 1，省略它不改变画面。没有选项资源的独立场景两项都开。
- 色调映射默认仍是 ACES：夜间环境光 `NIGHT_AMBIENT` 是对着 ACES 调的。
- 泛光强度 `intensity = 0.30 × 泛光`，其余参数取 `Bloom::NATURAL`。所以 50% 恰好等于 `NATURAL`（0.15）。泛光为 0 时移除 `Bloom` 组件。
- 饱和度写入 `ColorGrading.global.post_saturation`，在色调映射之后生效。
- 不提供对比度：Bevy 的对比度在线性 HDR 空间里围绕 0.5 拉伸，而这里大部分像素都低于 0.5，调高会把暗部截成纯黑。需要时等以后有了自己的色调映射后通道再加。

### 曝光适应

不用 Bevy 基于屏幕直方图的 `AutoExposure`：它需要计算着色器，画面里出现亮天空时整体会跳动。改用 Iris 的 `eyeBrightnessSmooth` 思路，只看眼睛所在格子的光照：

- `light = max(eye_light.x, eye_light.y)`。
- 适应偏移的目标值 `offset = ADAPT × (1 − light)²`，`ADAPT = 2.5` EV。
  - 天光 15 时偏移为 0；在全黑的洞穴里最多提亮 2.5 EV。
  - 平方让中等亮度的树荫下几乎不变。
- **只平滑偏移量**，采用指数逼近：
  - 偏移增大时（进入暗处，画面逐渐变亮）为暗适应，时间常数 `DARK_ADAPTATION = 3 s`；
  - 偏移减小时（进入亮处，从过曝逐渐恢复）为明适应，时间常数 `LIGHT_ADAPTATION = 0.8 s`。
  - 这与人眼暗适应慢、明适应快的特点一致。
- `ev100 = 13 + 曝光补偿 − 平滑后的偏移`。曝光补偿立即生效；关闭曝光适应时偏移立即归零。
- 平滑在 `voxel-world` 写入 `eye_light` 之后进行，用系统集排序，不会多出一帧延迟。
- 常量放在 `EyeAdaptation` 上，实机校准后写回本文。
- 有了上一节的曝光一致光照，洞穴里的方块光、草、水都会跟着变亮。

## 光影设置界面

主设置页"视频"分组里，原来的"画质"一行拆成两行：

- **光影**：循环按钮，在 自动 / 低 / 中 / 高 / 极高 之间切换。"自动"显示为"自动（高）"，括号里是实际选中的档位；改过分项后显示"自定义"。
- **光影设置…**：按钮，打开子页。

子页布局：

```
┌ 光影设置 ──────────────────────────────────────────┐
│ 档位  [ 高 ◀▶ ]                       [重置为此档] │
├────────────┬───────────────────────────────────────┤
│ ▸ 光照与阴影│  抗锯齿        [ TAA     ◀▶ ]          │
│   后处理    │  泛光强度      ━━━━●━━━━  50%          │
│            │  曝光补偿      ━━━━●━━━━  +0.5 EV  •    │
│            │  …                                      │
├────────────┴───────────────────────────────────────┤
│ 说明：时间性抗锯齿，画面最稳定，体积光和反射靠它去噪。│
│                                          [ 完成 ]   │
└────────────────────────────────────────────────────┘
```

- 左侧分类相当于 Iris 的嵌套子屏幕，放在同一屏里。本步有"光照与阴影"和"后处理"两类，后续子项目再往里加。
- **控件**：枚举用循环按钮，左键切到下一个、右键切回上一个；数值用滑条；布尔用开关。
  - 循环按钮不用 `ui_widgets::Button`，因为它不区分鼠标按键，右键也会触发前进。改为直接监听 `PointerClick`，按按键分派。
  - 滑条和开关复用 `controls.rs` 和 `skin.rs` 的样式。这两处现在只认识普通设置项，例如开关的状态固定读 `vsync`，所以要改成以数据源（普通设置项或光影选项）为参数。
- **改动标记**：与来源档不同的项，数值用强调色显示，后面加 `•`。"重置为此档"把所有项恢复为来源档的值。
- **说明栏**：鼠标悬停在某项上时，底部显示它的作用和大致开销。文案在 `zh_cn.json` 和 `en_us.json` 里，键名为 `settings.shader.<选项>` 和 `settings.shader.<选项>.desc`。
- **改动立即生效**，和现有设置一致，没有"应用"按钮。Iris 需要"应用"，是因为每次都要重新编译整个光影包；这里切换 TAA 只是增删组件，引起一次管线重新特化。
- 菜单状态机新增 `Screen::ShaderSettings`。在子页里按 Esc 或点"完成"，回到主设置页。
- 设置页只在游戏内存在，标题界面没有设置页。

## 代码组织

遵守 `AGENTS.md` 的组织规则：
- 操作是持有所需上下文的结构体上的方法；
- 超过 3 个字段的结构体用 `typed-builder`；
- 模块有子文件时用 `name/mod.rs`；
- 生产代码里不放只为测试存在的代码；
- `Arc` 用 `Arc::clone`；
- 日志只记在生命周期边界和错误路径上。拖动滑条不记日志，只在抗锯齿或档位切换时记。

### 一个选项只登记一处

新增一个选项要改的地方是固定、可数的：
1. 子结构里加一个字段；
2. 四档里各加一个取值；
3. 值目录 `ShaderOption` 里加一个变体（`get`、`set`、`domain`）；
4. 在 `voxel-player` 的展示表里加一行（分类、文案键、数值格式）；
5. 补两条文案。

界面、改动标记、重置、`repair` 都由目录驱动，不为单个选项写界面代码。

**职责按 crate 划分：**
- `voxel-render` 拥有数据和语义：取值、范围、步长、读写、修正、比较。
- `voxel-player` 只拥有展示：分类、文案键、控件种类、数值格式（百分比、EV、倍率）。展示部分用 `voxel-player` 自己定义的 trait 实现在 `ShaderOption` 上，不新增自由函数。

### 每个子结构自己落到渲染上

- `ShadowOptions::apply` 修改阴影图资源和太阳的级联配置。
- `PostOptions::apply` 修改相机上的组件：`Msaa`、TAA 组件组、`Smaa`、`Bloom`、`Tonemapping`、`ColorGrading`、`ContrastAdaptiveSharpening`。
  - TAA 组件组是 `(TemporalAntiAliasing, MotionVectorPrepass, TemporalJitter, MipBias, NoBackgroundMotionVectors)`，切换抗锯齿时整组插入或移除，不留残余。
  - `DepthPrepass` 始终保留，`CameraEnvironment` 依赖它。

**触发时机：**
- 选项变化和新生成的相机、太阳由同一个 `PostUpdate` 系统处理：它在玩法生成相机之后、渲染提取之前运行，新相机第一帧就用正确的组件渲染，不会多特化一次管线。
- 因此生成相机和太阳的代码不再关心画质：玩家相机不再自己选 `Msaa`，`spawn_sky` 不再自己设级联。

**写入方式：**
- 组件值相同时不写，以免触发变更检测和管线重新特化。
- `Bloom`、`Exposure` 等没有实现 `PartialEq` 的类型，逐字段比较后再写。

**没有 `ShaderOptions` 资源时什么都不做**（不 panic）。水体回读测试、粒子测试，以及 `bay`、`shoreline` 等独立示例不经过游戏启动流程，继续使用 `bundle()` 给出的基线：EV 13、ACES，`Msaa` 由场景自己决定。

### 文件

```
crates/voxel-render/src/
  options/
    mod.rs          ShaderOptions，repair，differs，apply 分发与观察者
    catalog.rs      ShaderOption、OptionValue、OptionDomain
    profile.rs      ShaderProfile、AutoProfile，四档取值，From<DeviceType>
    shadows.rs      ShadowOptions 及其 apply
    post.rs         PostOptions、AntiAliasing、ToneMapper 及其 apply
  pipeline/
    mod.rs          ShaderStage 系统集及其在 Core3d 中的排序，ShaderPipelinePlugin
    motion.rs       TerrainMotion 通道：管线、绑定、渲染系统
  environment/
    exposure.rs     EyeAdaptation：平滑后的适应偏移，写相机 Exposure
    quality.rs      删除
  material.rs       VoxelExt 加 PREPASS 常量泛型参数，新增 ItemMaterial 和发光表绑定
  cell_light.wesl   relative_exposure；illuminate_cell 增加曝光参数
crates/voxel-assets/src/texture_array/
                    解析 .mcmeta 的 emission，生成每层发光表
crates/voxel-world/src/
  eye.rs            原 underwater.rs 改名：VoxelReader::update_eye 写 underwater 和 eye_light
  lighting.rs       LightReader：按格子取光，掉落物和眼睛共用
crates/voxel-player/src/settings/
  shaders/
    mod.rs          ShaderSettings、ShaderPreset
    present.rs      ShaderOption 的展示 trait：分类、文案键、控件、格式
    panel.rs        子页：分类栏、选项行、说明栏、重置
crates/voxel-game/src/settings.rs
                    apply_quality 改为 ShaderSettings → ShaderOptions
assets/shaders/
  terrain_motion.wesl   TerrainMotion 的全屏入口着色器
```

- `copy_bed_depth` 原地保留在 `water/mod.rs`，只改为 `.in_set(ShaderStage::DeferredDepth)`。等子项目 3 加场景颜色拷贝时，再一起移到 `pipeline/deferred.rs`。
- 雾参数放在一个共享的 `FogBuffer` 里，所有体素和物品材质都绑定它；视距变化时只改写这个缓冲，不再逐个修改材质、重建绑定组。

## 验收

### 自动测试

测试只放在 `tests/` 或 `#[cfg(test)] mod tests` 里。

- **选项与档位：**
  - 四档的取值符合上表。
  - 每个 `ShaderOption` 都能 `set` 后 `get` 回同一个值，越界会被夹回，并吸附到步长。
  - `repair` 修正越界值和 NaN。
  - 在"自动"下改一项再改回去，仍是"自动"；在"高"上把阴影调到 4096，显示自定义，不跳到"极高"。
  - 用子进程加临时 `XDG_CONFIG_HOME` 加载 `settings.toml`：带旧 `graphics` 键的文件能正常加载，其他设置不受影响；自定义值能读回；NaN 被修正。
- **`apply`：**
  - 抗锯齿依次切换 关 → SMAA → MSAA×4 → TAA → 关 → TAA，每一步相机上的组件集合恰好是该取值需要的那些；切回 TAA 时 `reset` 为 true。
  - 阴影分辨率和级联数正确。
  - 选项不变时，组件没有被标记为已变化。
  - 先设好选项再生成的相机和太阳，当帧就带上正确的组件。
  - 没有 `ShaderOptions` 资源时不 panic，不改动相机。
  - 相机重新激活时 TAA 的 `reset` 被置为 true。
- **曝光：**
  - 偏移从 0 走向 2.5，3 s 后差距不超过初始差距的 1/e，并且单调；反方向按 0.8 s。
  - 曝光补偿立即生效；关闭曝光适应时偏移立即归零。
  - 光场没准备好时 `eye_light` 保持原值；在封闭石室里放一个火把，`eye_light` 读出天光为 0、方块光为对应等级。
- **界面**（手动构造 `PointerClick`、`Hovered` 等事件）：
  - 右键的 `PointerPress` 加 `PointerClick` 净效果是后退一档；
  - 滑条、改动标记、重置按钮、悬停说明都正常；
  - Esc 从子页回到主设置页。
- **GPU 离屏回读**（`--ignored`）：
  - 现有的全部通过，包括水下通道在 MSAA 关闭和开启时的两种情况。
  - `custom_light_follows_exposure`：EV 降低 1，只受方块光照亮的面和不打阴影的面亮度都翻倍。
  - `emissive_texels_exceed_display_white`：声明了发光的纹素输出大于 1，阈值以下的纹素不变。
  - `terrain_motion_matches_reprojection`：相机平移一帧后，静止地形像素的运动矢量等于按两帧视图矩阵解析算出的值；跟随相机的真实手持物品，运动矢量约为 0。

### 实机

- **截图**：`scenery` 示例的平原、林缘、林下、海面、水下、地平线机位，加一个新的洞穴口机位（旁边放一个火把），以及火把夜景，四档各拍一张，写进"效果"一节。另外检查 TAA 下近处纹素是否清晰，30% 的锐化能否补回来。
- **帧时间**：用 `spawn` 示例里现有的 `RenderDiagnosticsPlugin` 测量方法（按机位取最后 120 帧的中位数），写进"开销"一节：
  - 本机 RTX 4060 Laptop，原生 3200×2000：极高档每个机位 ≤ 16.7 ms；
  - 本机核显：低档不慢于改动前的"性能"档，允许 ±2 ms 的波动。
  - 另外检查快速移动时，眼睛取光会不会引起额外的光场请求和重新网格化。

## 效果

截图：`scenery` 示例，参考种子，`DayTime::TUNED`，2560×1440，RTX 4060 Laptop。四档各 13 个机位（新增 `cave`：出生点附近地表下 14 格挖出的 7×7 石室，正中放一个火把），另有高档在 `ticks = 18000` 的夜景。

| 机位 | 观察 |
|---|---|
| cave | 停留 6 秒后曝光已经适应，石室被火把照亮的部分清晰可见；火把头发光并有泛光，木棍不发光。中档及以上一致；低档关闭了纹理发光和曝光适应，石室更暗，与原"性能"档相同。 |
| plains-desert | 白沙没有过曝，远处的雾和天空过渡正常。 |
| canopy、sea、underwater | 四档之间只在抗锯齿和泛光上有区别；水面、水下的亮度与改动前一致（EV 13 下相对曝光为 1）。 |
| 夜景 | 地形按 `NIGHT_AMBIENT` 变暗，石室内不受昼夜影响。**流动的水在夜里明显发亮**：水体散射只按格子的天光等级计算，夜里等级仍为 15。这是改动前就存在的问题，留给子项目 3（水体）。 |

## 开销

`spawn` 示例，出生点视角（面向树林），取 180 帧的中位数和 P95，单位毫秒。

独显 RTX 4060 Laptop，无边框全屏 3200×2000（`spawn <档位> fullscreen`），两次运行：

| 档位 | 中位数 | P95 |
|---|---|---|
| 低 | 9.02 | 12.14 |
| 高 | 12.65 | 15.17 |
| 极高 | 14.73 / 14.86 | 17.20 / 16.53 |

极高档中位数在 16.7 ms 以内，达标。

核显 Intel Graphics (RPL-S)，`WGPU_POWER_PREF=low`，默认窗口 2560×1440，与改动前的基线提交 54d5a89 交替运行三轮：

| 版本 | 中位数（三轮） |
|---|---|
| 基线 `performance` | 102.14、102.28、102.27 |
| 本步 `low` | 111.65、111.41、111.59 |

最初的实现里，低档比基线慢约 9.4 ms（111.6 ms，+9%）。逐项排除（运行时修改着色器）：

| 实验 | 中位数 |
|---|---|
| 去掉纹理发光的片元计算 | 104.83 |
| 再把自定义光照的相对曝光固定为 1 | 102.22（与基线一致） |
| 发光改为无分支计算 | 114.52 |
| 发光参数改在顶点阶段读取（保留） | 111.03 |

差距全部来自两项新增的逐片元计算：纹理发光约 6.8 ms，曝光缩放约 2.6 ms。出生点对着树林，镂空树叶的过度绘制很重，片元着色每多几条指令都会被放大。

因此这两项改为管线特化，低档关闭（见"本步的选项与四档默认值"）。改后交替三轮：

| 版本 | 中位数（三轮） |
|---|---|
| 基线 `performance` | 102.35、102.12、102.18 |
| 本步 `low` | 102.07、102.06、102.06 |

达标。独显极高档复测 14.79 ms，不受影响。

## 不做

- 体积光、雾的改动、SSR、SSAO、软阴影、手持光源：分别属于子项目 2–5。
- 着色器侧的 `ViewState` 缓冲：子项目 2 建；`held_light`：子项目 4 加。
- 对比度、Bevy 的直方图 `AutoExposure`、DLSS、FXAA（会把像素风纹理抹糊）、景深、运动模糊。
- 碎屑粒子和透明面的运动矢量。
- 可加载外部光影包和可编程缓冲。
