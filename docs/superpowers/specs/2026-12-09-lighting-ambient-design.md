# 漫反射与环境光：环境光模型、手持光、软阴影、SSAO、彩色方块光

光影改进路线的第 4 步（路线见 [光影设置与后处理](2026-12-08-shader-settings-postprocess-design.md)）。本步包括：

- 按 Complementary 重写环境光模型；
- 手持光源；
- 软阴影；
- SSAO；
- 彩色方块光。

全部效果都能在光影设置的"光照"分类里配置。观感参考 Complementary Reimagined/Unbound，管线参考 Iris。

## 目标

- 洞顶缝隙照进来的阳光和露天一样亮；洞穴深处不再全黑，留一层可调的蓝灰微光；白天露天时火把光变弱。
- 手里拿着火把能照亮周围约 11 格，主手、副手都算。
- 太阳阴影在接触处锐利，离遮挡物越远越软。
- 墙角、方块缝隙、树下有屏幕空间的遮蔽。
- 火把、灯、熔炉的光带各自的颜色，在玩家周围 128 或 256 格内生效，更远处淡回现在的暖色。
- 性能（3200 × 2000）：
  - 低档在核显上与基线相差在 ±2 ms 内；
  - 高档、极高档 ≤ 16.7 ms；
  - 单项预算（4060 Laptop，极高档设置）：SSAO ≤ 1.0 ms，彩色光扩散 ≤ 1.5 ms，PCSS 比 Gaussian 多 ≤ 1.2 ms（实测后用户同意放宽，原为 0.7 ms）。

## 不做

- 改世界的光照引擎：方块光仍是每格一个 0–15 的等级，存档和网格格式不变，彩色光只在渲染侧。
- 手持光投阴影。
- 点光源、聚光灯：游戏里没有。
- 彩色光雾：Complementary 有，本步不做。
- 天气对环境光的影响：游戏没有天气。
- 下界、末地的环境色：游戏只有主世界。

## 参考调研（Complementary Reimagined 源码，`main` @ `81f5a909`）

Unbound 没有公开仓库；Reimagined 用 `SHADER_STYLE` 编出两种风格，下面这些光照代码都不区分风格。

- **SSAO**（`program/deferred1.glsl`）：
  - 全屏 pass，只读深度。
  - 低质量 4 轮、尺度 0.4；高质量 12 轮、尺度 0.6。每轮在 `±offset` 各取一次深度，所以实际是 8 次或 24 次。
  - 偏移：`n = fract(x × 1.414) × π`，`offset = (cos n, sin n) × x/s` 再平方，偶数轮翻转 y。
  - 屏幕半径换算成世界尺寸：`scale = (尺度/宽高比, 尺度) × 投影[1][1] / max(视图深度, 3)`。
  - 深度是线性视图深度（格）。每轮的两次采样各算 `d = (中心深度 − 采样深度) × 2`，两者的 `saturate(0.5 − d)` 与 `saturate(0.5d − 1)` 全部相加后再 `saturate`，累加进 `ao`；平面上一近一远正好凑成 1。除以轮数后 `pow(ao, 0.4)`（`SSAO_I` 默认 100 × 0.004）。
  - 乘在最终颜色上；手、实体、粒子不做。不模糊，噪声随帧旋转，靠 TAA。
- **原版 AO**：保留，和光照相乘，不影响发光。
- **软阴影**：没有 PCSS，是固定半径的旋转圆盘 PCF，每像素 2/4/8/16 轮，靠 TAA。
- **环境光**（`lib/colors/lightAndAmbientColors.glsl`、`lib/lighting/mainLighting.glsl`）：
  - `ambientMult = smoothstep(天光)`，只乘环境光：`sceneLighting = 阳光 × 阴影 + 环境色 × ambientMult`。
  - 阴影距离最后 16 m 内，阴影淡成 `天光⁸`。
  - 洞穴最低亮度：`(0.005625 + 0.043 × 亮度滑条) × (0.45, 0.475, 0.6) × (1 − ambientMult)`，有 `CAVE_LIGHTING` 选项。
  - 白天露天按天光和太阳压弱方块光。
- **彩色方块光（ACT）**：
  - Iris 自定义图像。以摄像机为中心建 N × N/2 × N 的体积，档位 128–1024，很高 192、极高 256。
  - 每帧从阴影 pass 的顶点体素化：0 空气、1 实心、2–199 光源编号、200+ 染色。
  - 计算着色器每帧扩散一步：实心为 0，透光格取 6 邻之和 / 6.42，光源格取颜色表里的颜色。颜色的大小决定传多远，不决定多亮。
  - 着色时在 `体素坐标 + 法线 × 0.55` 处三线性采样；亮度仍取原版的方块光等级，体积只提供颜色；离体积边缘越近越淡回暖色。
  - 关闭时就是暖色 `(0.1775, 0.104, 0.077)`。
- **手持光**（`lib/lighting/heldLighting.glsl`）：
  - 物品映射到方块的颜色表。
  - `d = |玩家位置 + (0, 0.7, 0)| × 1.33`，亮度 = `曲线(max(等级 − d, 0) × 0.065)`。
  - 主手、副手平方和，再与方块光平方和开方；不投阴影，约照 11 m。

## 现状

- **环境光**：
  - 白天来自大气环境贴图（`AtmosphereEnvironmentMapLight`）的漫反射，随天空和时间变化；
  - 夜里由 `GlobalAmbientLight` 补一层蓝（`DayTime::light`，`NIGHT_AMBIENT × night()`），白天约为 0。
- **天光**：`cell_light.wesl` 的 `illuminate_cell` 把整个 PBR 结果（阳光加环境光）乘天光²，洞穴全黑，洞顶照进来的阳光也被压暗。
- **不受 PBR 光照的面**（植物、贴纸类）：`daylight × 曝光 + 0.45 × GlobalAmbientLight`（`voxel.wesl:166`），不看阴影；树荫只靠天光²变暗。
- **方块光**：每格 4 位等级，颜色写死为 `LAMP_COLOR (1.0, 0.73, 0.40)`。网格顶点的光照字是 10 位：天光缺损 4 位、方块光 4 位、AO 2 位。
- **发光方块**：火把（14）、灯（15）、点燃的熔炉，等级写在方块 JSON 的 `light_emission`。
- **阴影**：Bevy 级联阴影，默认 Gaussian 滤波；体积光、焦散、水面高光经 `voxel_sun::sun_visible` 调用 Bevy 的 `fetch_directional_shadow`。粒子着色器另有一份带法线、深度偏移和级联混合的阴影查询（`particle_surface.wesl` 的 `particle_shadow`）。
- **`SkyLight`**：16 字节缓冲区（光色加水面环境光），只在 `DayTime` 变化时重写；没有 `DayTime` 的场景保持正午。
- **粒子**：在 Hanabi 的顶点阶段算光照，天空数据来自 `voxel-world` 的 `SurfaceTable`（夜间环境色、日光份额），拿不到 `SkyLight`。
- **SSAO**：没有。Bevy 自带的 SSAO 要求深度和法线预通道（`#[require(DepthPrepass, NormalPrepass)]`），地形不进预通道，对地形无效。
- **预通道深度**：`WaterPlugin::copy_bed_depth`（`ShaderStage::DeferredDepth`）在不透明 pass 之后把完整的不透明深度拷进预通道深度纹理。
- **手的渲染**：第一人称的手和手持物品画在世界摄像机里，没有单独的渲染层。
- **区块数据**：边长 32（`Chunk::SIZE`），存储下标 `x + 32z + 1024y`，即 x 最快、其次 z、最后 y。世界纵向区块 `ChunkPos::MIN_Y = -4` 到 `MAX_Y = 8`（不含）。

## 架构

| 部分 | 做法 | 位置 | 档位 |
|---|---|---|---|
| 环境光模型 | 天光只压环境光，阳光只看阴影；洞穴最低亮度；白天压弱方块光 | 体素、粒子着色器 | 中、高、极高（低档用旧模型，见"性能验收"） |
| 手持光源 | CPU 每帧写小缓冲区，片元着色器径向衰减 | 体素材质 | 中、高、极高（低档默认关） |
| 软阴影 | Bevy PCSS，只在 TAA 下打开；内部采样走自写的便宜路径 | 引擎开关、`voxel_sun` | 高、极高 |
| SSAO | 自写两个全屏 pass：算 AO，再乘到颜色上 | 新阶段 `ShaderStage::Occlusion` | 中、高、极高 |
| 彩色方块光 | CPU 上传占据数据，GPU 计算着色器扩散，片元着色器取颜色 | 渲染世界的计算 pass、体素材质 | 高、极高 |

### 渲染顺序

| 顺序 | 内容 | 变化 |
|---|---|---|
| 1 | 彩色光上传与扩散（计算着色器） | 新增；每帧一次，在 `RenderGraph` 调度的 `RenderGraphSystems::Begin`，早于所有摄像机 |
| 2 | 不透明 pass | 片元着色器用新的环境光模型、手持光、彩色光 |
| 3 | `ShaderStage::Deferred`、`DeferredDepth`（湖床深度拷贝） | — |
| 4 | `ShaderStage::Occlusion`：SSAO 计算，再乘到颜色上 | 新增阶段，排在 `DeferredDepth` 之后、水下焦散和透射 pass 之前 |
| 5 | 水下焦散、水下衰减、透射、透明 | — |

SSAO 排在水面、玻璃、半透明粒子之前，所以它们不受影响；水面的场景副本里已经带有 AO。不透明 pass 里的东西（不透明和镂空粒子、掉落物、玩家模型）照常受 AO。

### 模块与文件

`voxel-render`：

| 路径 | 内容 |
|---|---|
| `options/lighting.rs` | `LightingOptions` 新增字段（改用 typed-builder），枚举 `Occlusion`、`SoftShadows`、`ColoredLight` |
| `options/shadows.rs` | 软阴影尺寸写到太阳上，阴影滤波写到摄像机上 |
| `lighting/mod.rs` | 插件接线 |
| `lighting/held.rs` | `HeldLight` 资源和它的 GPU 缓冲区 |
| `lighting/occlusion.rs` | SSAO 的两个 pass |
| `lighting/colored/mod.rs` | `ColoredLightVolume` 资源：编码表、颜色表、窗口、待传区块 |
| `lighting/colored/volume.rs` | 3D 纹理与上传 |
| `lighting/colored/flood.rs` | 扩散的计算管线 |
| `material/mod.rs` | 新绑定 114–117；宏 `VOXEL_COLORED_LIGHT`、`VOXEL_HELD_LIGHT` |
| `cell_light.wesl` | `illuminate_cell` 按新模型重写；彩色光采样；手持光 |
| `environment/daylight.rs` | `SkyLight` 扩到 32 字节 |
| `pipeline/mod.rs` | `ShaderStage::Occlusion` |

着色器（`assets/shaders/`）：

| 文件 | 内容 |
|---|---|
| `ssao.wesl` | AO 计算 |
| `ssao_apply.wesl` | 无 TAA 时的深度感知模糊，乘到颜色上 |
| `colored_light_flood.wesl` | 扩散一步 |
| `voxel.wesl`、`voxel_sun.wesl` | 环境光模型；`sun_visible` 改走自写的硬件采样 |
| `particle_surface*.wesl` | 跟随新的环境光模型 |

其他 crate：

| crate | 内容 |
|---|---|
| `voxel-block` | 方块 JSON 新增可选 `light_color: [r, g, b]`（线性），注册表提供光源列表和颜色 |
| `voxel-world` | 区块生成、加载、编辑后，把占据数据写进 `ColoredLightVolume`；粒子的 `SurfaceTable` 加入洞穴微光 |
| `voxel-player` | 每帧把手持物品的光写进 `HeldLight` |
| 根 `Cargo.toml` | bevy 加 `experimental_pbr_pcss` 功能 |

## 环境光模型

`sky` 是面的天光等级（0–1）。两个份额：

- `ambient = smoothstep(0, 1, sky)`：环境光份额。
- `direct`：阳光份额，`saturate(sky × 4) × beyond`。
  - `saturate(sky × 4)` 是漏光保险：天光不到 4 级的格子（深洞）不接受阳光，即使阴影图有缺口（上方区块未加载、阴影关闭、黄昏时太阳圆面还在地平线上而 `DayTime::light` 已关阴影）。洞顶缝隙下被阳光照到的格子天光都在 4 级以上，不受影响。
  - `beyond`：Bevy 在最后一级级联以外不算阴影。在级联远界（`directional_lights[0].cascades[num_cascades − 1].far_bound`）之前最后 16 格内，从 1 渐变到 `sky⁸`。阴影关闭或没有级联时（`num_cascades == 0`，或阴影标志位未设），直接取 `sky⁸`，不下标访问级联。

规则：

- **PBR 面**：
  - `pbr_input.diffuse_occlusion *= ambient`，`specular_occlusion` 同样处理。Bevy 里这两个量只乘环境贴图、辐照体积和 `GlobalAmbientLight`，不乘直射光。
  - `apply_pbr_lighting` 的结果整体乘 `direct`。环境光在 `direct < 1` 的地方会被多压一点，但那里 `ambient` 本来就很小。
  - 原来整体乘 `sky²` 的那一步去掉。
- **不受 PBR 光照的面**（植物、贴纸类）：
  - `日光 × (0.45 × ambient + 0.55 × sun_visible × direct) + 0.45 × 夜间环境 × ambient`。
  - 0.45 / 0.55 与粒子的 `shade` 相同。树荫下的草在白天保留 0.45 份天空光，和旁边阴影里的 PBR 地面（环境贴图漫反射）亮度相近；阳光下为全亮。
- **洞穴最低亮度**：`albedo × CAVE_LIGHT × (1 − ambient) × 洞穴亮度选项`。
  - `CAVE_LIGHT = (0.45, 0.475, 0.6) × 0.027`，取自 Complementary 在中间亮度时的值。
  - 随 `relative_exposure` 变化。
- **白天压弱方块光**：方块光项（含手持光）× `(1 − LAMP_DAYLIGHT_DIM × sky² × 白天份额)`。`LAMP_DAYLIGHT_DIM` 初始 0.5；白天份额为 `1 − DayTime::night()`。
- **水面**：`water_scatter` 保持现在的公式不变（散射 × 天光²），不接入新模型。
- **粒子**：用同一套 `ambient`、`direct` 和白天压弱规则。洞穴微光按选项 100% 写进 `SurfaceTable`，不跟随洞穴亮度选项；白天份额取粒子已有的夜间系数。

`SkyLight` 扩成 32 字节：`{ light: vec3, water_ambient: f32, cave_brightness: f32, daylight: f32, _pad: vec2 }`。`new()` 就分配 32 字节，默认洞穴亮度 1、白天份额 1（GPU 测试没有 `DayTime`）。`DayTime` 或 `ShaderOptions` 变化时都重写，长度不变，绑定组不用重建。

初始数值按截图调校，调校结果写回本文。

## 手持光源

**数据**（`HeldLight`，`voxel-render` 定义，`voxel-player` 的系统每帧写入）：
- `origin`：玩家脚下加 `EYE_HEIGHT − 0.7`。第一人称和第三人称相同，取玩家实体位置，不取摄像机位置。
- 主手、副手各一组 `(level, color)`：
  - 物品能放置成方块时，取该方块默认状态的 `light_emission` 和 `light_color`；
  - 其他物品等级为 0。
- 写进材质绑定 114 的小存储缓冲区；只在内容变化时重写。
- 帧序：`voxel-player` 的写入系统在 `PostUpdate` 的变换传播之后运行；`voxel-render` 的缓冲区系统排在它之后，同一帧生效。

**着色**（`VOXEL_HELD_LIGHT`，所有档位）：
- `d = |世界坐标 − origin| × 1.33`，每只手的等级 = `max(level − d, 0)`，套用方块光相同的平方曲线。
- 与方块光叠加：亮度取 `sqrt(方块光² + 主手² + 副手²)`，颜色按各自亮度的平方加权；结果同样受白天压弱。
- 两只手都不发光时 `level` 为 0，跳过计算。
- 不投阴影；对手持物品本身同样生效。

## 软阴影

- 根 `Cargo.toml` 的 bevy 打开 `experimental_pbr_pcss`；网格管线会自动带上 PCSS 采样器。
- `ShadowOptions` 新增 `soft_shadows: SoftShadows`（关 / 小 / 中 / 大）。
- **PCSS 按光源选，不按摄像机选**：Bevy 在 `shadows.wesl` 里只看 `soft_shadow_size > 0`，与摄像机的 `ShadowFilteringMethod` 无关。所以：
  - 只有抗锯齿是 TAA 且软阴影不是"关"时，`apply_sun` 才设置 `soft_shadow_size`，同时每台世界摄像机取 `Temporal`；
  - 其他情况 `soft_shadow_size = None`，摄像机保持 `Gaussian`。TAA 开但软阴影关时也是 `Gaussian`，现有高、极高档的阴影不变。
  - 抗锯齿是全局选项，所有世界摄像机一致，所以这条规则成立。设置说明写明软阴影需要 TAA。
- **尺寸**：`soft_shadow_size` 不是方块单位。Bevy 的模糊半径是 `max(Δz_ndc / z_ndc × size, 0.5)`，随每级级联的深度范围变化，级联交界处半影宽度会跳。初始值小 5、中 10、大 20（实测 3 以下全落在 0.5 下限；10 约为离地 10 格的遮挡物投出 0.3 格宽的半影），按截图调校。
- **内部采样走便宜路径**：开 PCSS 后，所有调用 `fetch_directional_shadow` 的地方都会走 PCSS，所以 `voxel_sun::sun_visible` 必须改成自写：
  - 选级联、法线和深度偏移、相邻级联混合，都照 `particle_surface.wesl` 的 `particle_shadow`（与 Bevy 的 `sample_directional_cascade` 一致）；
  - 每级只做一次硬件 2×2 比较采样。
  - 体积光、焦散、水面高光、不受 PBR 光照的面都走它。

## SSAO

**AO pass**（`ssao.wesl`，0 号组是网格视图绑定组，写法同体积光）：
- 读预通道深度（`DeferredDepth` 拷贝后的完整不透明深度），MSAA 下读第 0 个采样；先换成线性视图深度（格）。
- 采样按 Complementary：低档 4 轮、尺度 0.4；高档 12 轮、尺度 0.6；偏移和半径换算照搬"参考调研"一节。
- **遮蔽量公式在 CPU 上验证过**（`occlusion.rs` 的 `mod tests`，眼高 1.62 格、平地 10 格处；直角墙角）：平地 1.0，墙角低档 0.92、高档 0.93。Complementary 的默认强度本来就淡，墙角约暗 8%，叠在顶点 AO 之上；强度在截图校准时再定。
- **噪声**：
  - 开 TAA 时为交错梯度噪声加 `黄金比例 × 帧号`；
  - 不开 TAA 时为 4×4 平铺的固定旋转图案，合成 pass 的 4×4 模糊正好把它抹平。
- **半分辨率**：每个纹素代表两倍坐标处的画面像素，深度读取减到四分之一。全分辨率时极高档要 1.8 ms，超预算；半分辨率约 0.5 ms，AO 是低频效果，看不出差别。
- 天空（深度为 0）和视图深度小于 0.3 格的像素输出 1。玩家碰撞箱半宽 0.3，世界里的面不会离眼睛更近，所以这只排除手和手持物品，不影响一格宽的隧道。
- 雾：AO 按雾的通透度淡回 1，远处被雾盖住的地方不再变暗。通透度取霾、晨雾（`fog_layers.wesl` 的 `height_optical_depth`）和边界渐隐，雾缓冲区绑在 1 号组。洞穴雾不算。
- 输出半分辨率 Rg16Float 纹理（R 为 AO，G 为线性深度，供上采样加权），取自纹理缓存。

**合成 pass**（`ssao_apply.wesl`）：
- 按深度加权上采样：开 TAA 时取最近的 2×2 个纹素；不开 TAA 时取 4×4 个，顺带抹平 4×4 噪声图案。没有纹素深度相近的像素保持 1。
- 是否开 TAA 由管线键里的 `temporal` 决定，取自视图上有没有 `TemporalJitter`（网格视图布局键里没有这一位）。
- 混合：颜色的源因子为 0、目标因子取源颜色，结果为 `场景 × AO`；alpha 不变。
- 画进主 pass 的颜色附件，管线键带视图的 MSAA 采样数，同水下焦散。

原有的顶点 AO 保留，两者相乘。

## 彩色方块光

**体积**：

| 档位 | 范围（x × y × z） | 格数 | 显存（A、B 各 RGBA16F，加占据） |
|---|---|---|---|
| 128 | 128 × 64 × 128 | 约 100 万 | 约 17 MB |
| 256 | 256 × 128 × 256 | 约 840 万 | 约 140 MB |

- **纹理轴**：纹理的 (x, y, z) 对应世界的 (x, z, y)，和区块存储顺序一致，区块数据可以整块直接写入。着色器里用 `world.xzy` 取纹素，尺寸也按 (X, Z, Y) 记。
- **环形寻址**：纹素 = 世界坐标对体积尺寸取模，采样器重复寻址。
- **窗口**：以离眼睛最近的区块角点为中心，各轴向两侧各取一半；纵向截到世界的区块范围。眼睛走到另一个角点更近时，窗口移动一个区块。两档的各边都是 32 的倍数。
- **新进入的区块**：只重写占据数据，A、B 不清零。扩散每一步都由邻格重算，旧光没有光源支撑会自行衰减；新区块又在窗口边缘，那里已经淡回暖色。
- **远跳**（窗口一次移动超过半个体积，比如传送）：整个体积的占据数据重写，A、B 用 `clear_texture` 整体清零。

**占据数据**（R8Uint 3D 纹理，只做采样纹理用 `textureLoad`，不做存储纹理）：
- 0 表示透光；1 表示挡光；2–255 表示光源，减 2 是颜色表下标。
- "挡光"取方块状态的 `is_full_occluder()`，与光照引擎判断整面遮挡的依据相同。
- 编码表由 `voxel-render` 从注册表（`Blocks`）生成：每个方块状态一个字节。发光的状态超过 254 个时，多出的都用最后一个下标（暖色），并记一条警告。
- `voxel-world` 在区块生成、加载、编辑后，按编码表把窗口内的区块交给 `ColoredLightVolume`（每个区块 32³ 字节，`Arc<[u8]>`）。
- **主世界到渲染世界**：主世界每帧有一个系统把 `ColoredLightVolume` 里待传的区块取出，放进每帧重置的上传资源；渲染世界提取这个资源（克隆的只是 `Arc`）。一个区块 32 KB；跨区块时 256 档新进入的一层是 8 × 4 个区块，约 1 MB。
- **关闭**：主世界移除 `ColoredLightVolume` 后，渲染世界的提取系统同步移除它的 GPU 资源（`extract_resource` 不会自动移除），扩散停止，显存释放。

**颜色表**：
- 由注册表里 `light_emission > 0` 的方块状态生成，颜色取 `light_color`，没写时用 `LAMP_COLOR`。
- 存成存储缓冲区，供扩散使用。
- 光源值 = 颜色² × `light_emission / 15` × `1000`。着色时取扩散结果的平方根，所以单个光源照出的正好是它写在 JSON 里的颜色（截图校准时发现：不平方的话，开方会把火把的橙色冲淡到比原来的暖色还白）。RGBA16F 最小正规数约 6e-5，按 1/6.42 衰减，源值为 1 时 11–12 格就下溢；放大 1000 倍后能传 20 格以上，而稳态最大值约为源值的 15 倍，远低于 65504。
- 初始颜色：火把 `(1.0, 0.55, 0.25)`，灯 `(1.0, 0.85, 0.6)`，熔炉 `(1.0, 0.5, 0.2)`；按截图调校。

**扩散**（`colored_light_flood.wesl`，计算着色器，8³ 工作组）：
- 两张 RGBA16F 纹理 A、B，都可采样、可写存储。每帧派发两次：先读 A（采样纹理）写 B（只写存储纹理），再读 B 写 A。结果总在 A 里，体素材质只绑定 A。
- 每格：
  - 挡光格：0；
  - 光源格：颜色表里的光源值；
  - 透光格：6 个邻格之和 / 6.42。邻格超出窗口时当作 0，不会绕回体积对面。
- 每帧两步，光每秒传约 120 格。
- 扩散每帧只跑一次，与摄像机数量无关（`RenderGraphSystems::Begin`）；如果那里拿不到 `RenderContext`，就自建命令编码器并提交。

**着色**（`VOXEL_COLORED_LIGHT`，绑定 115 为 3D 纹理、116 为采样器、117 为体积参数）：
- 绑定 115 是 `Option<Handle<Image>>`，关闭时为 `None`，`AsBindGroup` 用 3D 回退纹理；用 `#[builder(default)]` 建的材质（物品、测试、示例）都能正常建绑定组。
- 在 `世界坐标 + 法线 × 0.55` 处对 A 三线性采样，开方后归一化亮度，得到颜色。
- 方块光的亮度仍取原有的等级，只用这个颜色替换 `LAMP_COLOR`。
- 淡出按各轴分别归一化：`f = max(|p − 中心| / 半边长)`，`f` 超过 0.5 后按 Complementary 的平方曲线淡回 `LAMP_COLOR`。
- 采样亮度低于 `1e-3`（约为光源值的百万分之一）时也用 `LAMP_COLOR`，之间平滑过渡。

## 设置与档位

`LightingOptions` 改用 typed-builder：

```rust
pub struct LightingOptions {
    pub emission: bool,
    pub ambient: bool,                 // detailed ambient light; off compiles the old sky² model
    pub occlusion: Occlusion,          // Off, Low (8 taps), High (24 taps)
    pub colored_light: ColoredLight,   // Off, Near (128), Far (256)
    pub held_light: bool,
    pub cave_brightness: f32,          // 0.0..=2.0, step 0.05
}
```

`ShadowOptions` 新增 `soft_shadows: SoftShadows`（Off, Small, Medium, Large）。

| 选项 | 低 | 中 | 高 | 极高 |
|---|---|---|---|---|
| SSAO | 关 | 低 | 低 | 高 |
| 软阴影 | 关 | 关（中档用 MSAA，PCSS 不会生效） | 中 | 大 |
| 彩色光 | 关 | 关 | 128 | 256 |
| 精细环境光 | 关 | 开 | 开 | 开 |
| 手持光 | 关 | 开 | 开 | 开 |
| 洞穴亮度 | 100% | 100% | 100% | 100% |

- `VoxelFeatures` 新增：`colored_light` 对应 `VOXEL_COLORED_LIGHT`，`held_light` 对应 `VOXEL_HELD_LIGHT`，`ambient` 对应 `VOXEL_AMBIENT`。关掉 `VOXEL_AMBIENT` 时，体素着色器编译出原来的模型：阳光和环境光一起乘天光²，植物不查阴影，没有洞穴微光，白天不压弱方块光；粒子仍用新模型（开销在顶点阶段，可以忽略）。
- 洞穴亮度写进 `SkyLight` 缓冲区，不触发重新编译。
- 设置页"光照"分类新增 6 行；软阴影的说明写明需要 TAA，精细环境光的说明写明核显开销大。
- 生效方式：
  - SSAO：插入或移除摄像机组件 `ScreenSpaceOcclusion`；
  - 软阴影：`apply_sun` 和 `apply_changes`；
  - 彩色光：插入或移除 `ColoredLightVolume` 资源，同时写 `VoxelFeatures`；
  - 手持光：`VoxelFeatures`；
  - 洞穴亮度：`SkyLight` 重写。

## 测试

**单元测试**：
- 档位表、取值目录、`features()` 映射到宏、设置页行数。
- 软阴影：只有 TAA 加非"关"时才设 `soft_shadow_size` 和 `Temporal`。
- SSAO 的 CPU 模型：平地 ≥ 0.97，墙角 ≤ 0.94。
- 彩色光窗口：中心取最近的区块角点；移动一个区块时新进入的区块列表；远跳返回全部区块。
- 编码表：挡光、透光、光源；超过 254 个光源时截断。
- 颜色表：没写 `light_color` 的方块用暖色。
- 手持物品：能放置成方块的物品取其方块光等级，其他为 0。

**GPU 读回测试**（`water_volume` 框架）：
- 天光 4 级的面被阳光直射时，亮度与天光 15 时相同；天光 0 的面不受阳光。
- 阴影关闭时，天光 0 的面不受阳光。
- 树荫下：不受 PBR 光照的植物面与旁边阴影里的 PBR 地面亮度在 0.6–1.6 倍之间。
- 洞穴最低亮度：天光 0、无方块光的面为蓝灰微光；通过 `ShaderOptions` 把洞穴亮度改成 0 后全黑（不推进 `DayTime`）。
- 阴影范围外，天光 0 的面变暗。
- 手持光：原点 3 格处的面被照亮，15 格外不受影响；两只手都不发光时与关闭时逐像素一致。
- SSAO：直角墙角比空旷地面暗；天空和 0.3 格内的像素不变；关闭时逐像素一致；`Msaa::Off` 和 `Msaa::Sample4` 都跑。
- 软阴影：挡板投在地面的阴影，尺寸越大，半影越宽（取 8 帧平均）。
- 彩色光：红、蓝两种光源分别把相邻墙面染成各自的颜色；离红光源 12 格的墙仍偏红；体积中心移动一个区块后颜色不变；开关过程中用默认材质建的物体照常绘制。

**实机截图**：洞穴火把、灯、夜里、森林地面、洞顶缝隙的阳光，中、高、极高三档。

## 性能验收

`spawn` 示例全屏，本步之前的提交在同一轮里先跑作基准：

| 场景 | 目标 |
|---|---|
| 核显，低档 | 在基线 ±2 ms 内 |
| 4060 Laptop，高档 | ≤ 16.7 ms |
| 4060 Laptop，极高档 | ≤ 16.7 ms；SSAO ≤ 1.0 ms，扩散 ≤ 1.5 ms，PCSS 多出 ≤ 1.2 ms |

软阴影、SSAO、彩色光各自做完后就测一次，不等到最后。另外在 `scenery` 的洞穴、森林机位记录高档和极高档的帧时间。

### 实测（3200 × 2000 全屏，`spawn`，基线 6262a19，两轮交替取中位数）

| 场景 | 基线 | 本步 | 结论 |
|---|---|---|---|
| 4060 Laptop，高档 | 12.0 ms | 13.6 ms | ≤ 16.7 ms ✓ |
| 4060 Laptop，极高档 | 11.5 ms | 13.5 ms | ≤ 16.7 ms ✓ |
| 核显，低档 | 155.1 ms | 158.5 ms | +3.4 ms，超出 ±2 ms 1.4 ms |

单项（极高档，各自关掉对比）：软阴影 +1.16 ms（大），SSAO +0.53 ms（半分辨率；全分辨率时 +1.8 ms），彩色光 +1.12 ms（远；画面静止 90 帧后扩散停下，`spawn` 的 180 帧里后半段不再计算）。

核显低档最初是 199.2 ms（+44 ms）。逐项拆开：植物面查阴影约 23 ms，新环境光模型其余的计算约 15 ms（出了级联的淡出、读 `SkyLight`、各项份额；核显上寄存器压力大，差不多的指令数就掉了一截），手持光约 2.4 ms，PCSS 功能开关约 0。于是低档改用旧模型（`VOXEL_AMBIENT` 关）并默认关闭手持光。剩下的 3.4 ms 都在不透明 pass 里，粒子和 PCSS 都排除了；没有改动的 Bevy 环境贴图预过滤 pass 同时也慢了约 5%，看起来是核显和 CPU 共享的功耗、带宽，而不是着色器代码。

### 截图观察（`scenery`，极高档，对照基线）

- 洞穴：火把光是它自己的橙色（光源值存颜色²，开方后正好还原）；墙角略暗（SSAO）；洞穴里有一层淡淡的蓝灰。
- 树荫（`shade`）：几乎不变，树荫下的草略暗，没有发黑。
- 夜里（`overview`）：几乎不变，缝隙里略暗。

扩散超预算时，按顺序退：
1. 256 档每帧一步（光每秒传约 60 格）；
2. A、B 改成 R32Uint，RGB 手工打包成 9-9-9 共享指数，带宽减半；
3. 只扩散附近有光源的 8³ 块（需要一张块标记图）。

## 已知取舍

- **彩色光只在体积内**：128 或 256 格以外淡回暖色；光每秒传约 120 格，新放下的火把要约 0.1 秒才照满周围。
- **挖掉光源后颜色约 1 秒才淡回暖色**：没有光源支撑的光每步最多保留 6 / 6.42，光源值又放大了 1000 倍，要约 60 帧才低于最淡的颜色。Complementary 的 ACT 也有同样的余晖（每帧一步，约 2.5 秒）。
- **SSAO 也压暗直射光和发光**：它乘在最终颜色上，和 Complementary 一样。不透明粒子、掉落物、玩家模型也受 AO。
- **软阴影要 TAA**：不开 TAA 时不设 PCSS，阴影保持 Gaussian；半影宽度在级联交界处会跳。
- **阴影范围外的 `sky⁸` 也作用于环境光**：只在天光低的远处可见。
- **漏光保险**：天光不到 4 级的格子不受阳光，即使阳光真的能照到（极少见）。
- **粒子的洞穴微光不跟随洞穴亮度选项**：固定为 100%。
- **手持光不投阴影**：会穿过墙照亮另一侧 11 格内的面，同 Complementary。
