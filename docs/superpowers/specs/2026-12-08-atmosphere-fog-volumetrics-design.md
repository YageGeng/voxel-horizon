# 大气、雾与体积光

光影改进路线的第 2 步（路线见 [光影设置与后处理](2026-12-08-shader-settings-postprocess-design.md)）。在 [雾与大气](2026-12-04-fog-atmosphere-design.md) 的边界雾和高度霾之上，加入晨雾与夜雾、洞穴雾、雾中太阳光晕、体积光（含水下光束），并为极高档加入渲染缩放，给第 2–5 步腾出帧时间。全部效果都能在光影设置里配置。

## 目标

- 雾有时间变化：日出前后低洼处、山谷和水面上有薄雾，太阳升高后散尽；夜里有一层轻雾。
- 逆光看时雾发亮，日出时晨雾泛金，夜里没有太阳光晕。
- 阳光穿过树冠和地形缝隙时形成光束，晨雾越浓光束越明显；水下有从水面斜射下来、随水面晃动、越深越弱的光束。
- 深入洞穴时远处沉进暗灰蓝的雾里，火把附近的雾被染暖。
- 性能：
  - 极高档在 RTX 4060 Laptop、3200×2000 下 ≥ 60 fps，并给第 3–5 步留余量；
  - 低档在核显上不比现在慢；
  - 低档不增加逐片元的计算：三个新雾层在编译期去掉，体积光和渲染缩放都不运行。（后来低档改为 0.75 渲染缩放，见[性能优化](2026-12-10-performance-design.md)。）

## 不做

- 天气与雨雾：游戏没有天气系统。
- 群系雾色与群系水雾色：群系数据里没有，需要时另起一步。
- 焦散、水面反射：归第 3 步（水体）。
- 云。
- 月光光束：Bevy 只有一个方向光，也就是太阳。
- 碎屑粒子的空气雾：碎屑只出现在玩家身边几格内，5 格处洞穴雾约 6%，看不出；Hanabi 的视图绑定里也没有环境贴图。

## 参考调研

**MC 原版（26.4，反编译确认）**
- 雾是线性的：
  - 环境雾按球面距离，默认 0 到 1024 格，基本看不见；
  - 视距雾按柱面距离，在视距的最后 10% 淡出。
- 雾色 = 群系 `fog_color` × 时间轴（夜里乘 `#0f0f16`）× 天气，再做两步：
  - 朝太阳看时按 `dot(视线, 太阳)` 混入日出日落色；
  - 向天空色混入约 15%。
- 没有洞穴雾，只有世界最底 32 格内向黑色过渡。
- 水下雾为线性 −8 到 96 格，颜色取群系 `water_fog_color`。
- 没有晨雾。

**Iris**
- Iris 自己不画雾，全部交给光影包。
- 它提供的输入就是本 spec 的"游戏状态"，每项都给原始值和平滑值：
  - 眼睛处天空光 `eyeBrightnessSmooth`，用来判断是否在洞里；
  - 是否在水中、眼睛高度；
  - 太阳角度、时间；
  - 天气、群系。
- 光影包的惯例：
  - 不透明物体在 deferred 阶段加雾，水在自己的 pass 里加雾；
  - 体积光在半分辨率的 composite pass 里步进阴影图，再按深度上采样。

**Complementary（读了 Reimagined 源码，Unbound 与它同源）**

雾按固定顺序叠加 5 层：
1. **洞穴雾**：
   - 洞穴程度 = `clamp(1 − 摄像机Y/62, 0, 1 − 眼睛天空光)`；
   - 浓度 `0.9 × (1 − exp(−0.015 d))`；
   - 颜色为固定的暗灰蓝 `(0.13, 0.13, 0.15)`。
2. **大气雾**：
   - 距离上是平方指数曲线，海平面以上 60 格内随高度变淡；
   - 颜色在夜空色和白天下层天空色之间混合，朝太阳方向更早转为白天色。
3. **边界雾**：取视线方向的天空色，包括天空里的太阳光晕。
4. **水下雾**。
5. **雾中泛光**：洞穴、夜里、水下时加大泛光输入。

体积光：
- 全分辨率步进阴影图，采样数分 6、10、15、30 四档，用蓝噪声抖动，再靠 TAA 收敛。
- 强度按以下因素调制：
  - 视线与太阳的夹角；
  - 贴近地平线时增强；
  - 日出日落时淡入淡出；
  - 正午减弱：`(1 − noon)² × 0.875 + 0.125`。
- 水下光束来自水面噪声写进的阴影颜色。

**Bevy 0.20**
- 大气天空 pass 已经按深度给地形加大气透视，但按真实尺度计算，几百格内看不出来。
- `VolumetricFog` 是全分辨率步进，默认 64 步，在我们的分辨率下太贵，也不能定制形状。

**之前的尝试**
- 体积光在 [光影](2026-12-04-lighting-design.md) 那一步试过：当时太阳固定在高处，只成一层均匀的白霾。
- 现在有了昼夜，太阳会低到地平线。另外本设计让光束密度只来自薄的高度层，并沿用 Complementary 的正午减弱和地平线增强，避免整屏发白。

## 现状

- `voxel_fog.wesl` 的 `apply_fog` 依次叠加高度霾和边界雾。雾色取大气环境贴图第 0 级沿视线的颜色，乘曝光。
- 参数是 `TerrainFog`：边界雾起止、霾的密度、底高、衰减高度。它写进共享的 `FogBuffer`（材质绑定 107），由 `StreamingConfig::fade_border` 在视距变化时写入。
- 霾的底高 `haze_floor` 默认 63，而世界海平面（`worldgen/settings.json`）是 48。这两个值本来就不是同一个概念，本设计把海平面单独传入，不再拿霾的底高当海平面。
- `CameraEnvironment` 记录是否在水中，以及眼睛处的天空光和方块光。眼睛光照只在开着曝光适应时才读，因为读一次就要租用区块光照场。
- `pipeline` 模块已有 `ShaderStage::Deferred` 和 `DeferredDepth`，以及按视图建纹理的写法（`WaterPixelEstimates`）。
- 碎屑粒子着色器里有 `particle_cascade`，按级联投影查太阳阴影。

## 架构

三部分互相独立：

| 部分 | 运行位置 | 成本 |
|---|---|---|
| 解析雾：边界、大气、晨雾、洞穴、太阳光晕 | 体素材质片元着色器里的 `apply_fog`，前向执行，水和半透明自动正确 | 少量指数运算；用 `VoxelFeatures` 按层特化，关掉的层在编译期去掉 |
| 体积光：地面与水下 | 新阶段 `ShaderStage::Composite`；先半分辨率步进，再全分辨率深度感知上采样合成 | 只在开启的档位运行，约 1 ms |
| 渲染缩放 | 世界摄像机渲染到缩小的离屏图像，呈现摄像机把它放大、锐化后输出到窗口 | 只在缩放小于 1 时存在 |

### 游戏状态

- 主世界每帧把全局的雾状态写进 `FogBuffer`，所有材质读同一份。
- 只在输入变化的帧写入，包括视距、时间、选项、洞穴程度。
- 大小不变的 `ShaderBuffer` 由 Bevy 原地写回 GPU，不新建缓冲，绑定组保持有效。
- 体积光的按视图数据放在它自己的每视图 uniform 里，不进全局缓冲。

## 解析雾

### 数据

```rust
/// One exponential height layer: densest at and below `floor`, thinning by e every `height`.
pub struct HeightLayer { pub density: f32, pub floor: f32, pub height: f32 }

/// What `apply_fog` reads; the shared FogBuffer holds exactly this.
pub struct TerrainFog {
    pub border: BorderFog,     // start, end (horizontal blocks)
    pub haze: HeightLayer,     // the existing haze, scaled by fog density
    pub mist: HeightLayer,     // morning and night mist, density × DayTime::mist() × fog density
    pub cave: f32,             // smoothed cave factor of the active world camera, 0..1
    pub shafts: f32,           // light shaft strength by sun height, DayTime::shaft_strength()
}
```

- `TerrainFog` 字段超过 3 个，用 typed-builder 构造。`HeightLayer` 和 `BorderFog` 都是 3 个字段以内的小结构。
- WESL 里有同名结构，字段一一对应，放在 `voxel_fog.wesl`。
- `From<TerrainFog> for Vec<f32>` 按 WESL 的字段顺序展开。
- `TerrainFog::default()` 的晨雾浓度和洞穴程度都是 0，大气雾和边界雾保持现在的默认值。不运行 `FogBuffer::follow` 的独立场景和现有测试，结果因此不变。

**由谁写入**
- 世界提供的输入是资源 `FogSettings { border: BorderFog, sea_level: Option<f32> }`。
  - 由 `voxel-world` 插入和更新：边界距离来自 `StreamingConfig`，海平面来自生成器设置（`Option<i32>`）。
  - 不再直接写缓冲。
  - 没有海平面的世界不生成晨雾，洞穴程度也恒为 0；不拿霾的底高 63 充当海平面。
- 大气雾和晨雾的基础层是常量：`HeightLayer::HAZE` 和 `HeightLayer::mist(sea_level)`。
- `TerrainFog.shafts` 是体积光的正午调制，由 `DayTime::shaft_strength()` 给出。render world 里没有 `DayTime`，所以由 CPU 算好写进共享缓冲。
- `voxel-render` 的 `FogBuffer::follow` 合成最终的 `TerrainFog`：`FogSettings` × 雾浓度选项、`DayTime::mist()`、洞穴程度。
- 运行条件：`FogBuffer` 和 `FogSettings` 都存在。合成结果与上次写入的相同时不写。
- 渲染插件不初始化 `FogSettings`，所以测试框架和 `bay`、`shoreline` 这类独立场景不运行它，缓冲保持默认值；测试直接写 `FogBuffer`，不会被覆盖。

### 洞穴程度

- 在 `CameraEnvironment` 上新增 `cave: f32`，在 `RenderSet::Exposure` 之前由 voxel-render 按帧更新。`sea_level` 取自 `FogSettings`，没有时目标为 0：

  ```
  target = min(saturate((sea_level − eye_y) / 32), 1 − eye_light.sky)
  cave   = smooth_nudge(cave, target, half-life 0.5 s)
  ```

- 结果：
  - 地表为 0；
  - 海平面以上的山洞为 0，因为它不在海平面以下；
  - 海平面以下、见不到天空的深处为 1；
  - 洞口有天空光，会被上限压低。
- `VoxelReader::update_eye` 读眼睛光照的条件，从"开着曝光适应"改为"开着曝光适应或洞穴雾"。
- `FogBuffer` 取当前激活的世界摄像机的 `cave`。
  - 在代码里标一条 `ponytail:` 注释：分屏时所有视图共用同一个洞穴程度，以后改成按视图数据。

### `apply_fog` 的各层

签名改为 `apply_fog(color, position, sky_light, block_light, exposure_scale)`，按下面的顺序叠加。洞穴雾不需要天空色，所以放在"视图没有环境贴图就直接返回"之前；其余各层在它之后，没有环境贴图的视图（物品图标）照旧不加这些雾。

1. **洞穴雾**（`VOXEL_CAVE_FOG`）
   - 浓度 `cave × 0.9 × (1 − exp(−0.015 d))`。
   - 雾色 = `CAVE_FOG × exposure_scale + 暖色 × block_light² × CAVE_GLOW × exposure_scale`。
     - `CAVE_FOG` 为 `(0.13, 0.13, 0.15)`；
     - 暖色与 `cell_light.wesl` 的方块光同色；
     - 火把附近的片元雾色变暖，形成光晕。
2. **大气雾**：现有的高度霾。
   - 解析积分抽成函数 `height_optical_depth(layer, eye, ray)`。
   - 雾色 = `inscatter(ray) × sky_light²`。
3. **晨雾**（`VOXEL_MIST`）
   - 和大气雾是同一个函数，参数换成 `fog.mist`。
   - 两层的光学厚度相加后只算一次透过率，所以开晨雾只多一次积分，不多一次混合。
4. **边界雾**：不变。

**`inscatter(ray)`**
- 等于沿视线的环境贴图天空色（已有的 `sky_color`）。
- 开着 `VOXEL_SUN_GLOW` 时，再加上：

  ```
  sunlight(eye) × view.exposure × hg(dot(ray_dir, sun_dir), 0.75) × SUN_GLOW
  ```

  - `sunlight` 取自 `voxel_sun.wesl`，含大气透过率；
  - `hg` 是 Henyey-Greenstein 相位函数，放在不含绑定的公共库 `fog_layers.wesl` 里，体积光也用它。
- 太阳在地平线以下时，`sunlight` 为 0，光晕自然消失。
- **光晕是体积光关闭时的廉价近似**：两者散射的是同一份阳光，开着体积光时光晕不编译进去，避免重复计算。
- `SUN_GLOW` 初始值 0.05。曝光后的阳光约为 10，`hg(1, 0.75) ≈ 2.2`，取 1 会远亮过天空，以截图校准。

### 晨雾的时间轴

`DayTime` 新增一条 `Track`，写法和原版时间轴一致：

```rust
const MIST: Track = Track(&[
    (500, 1.0),      // full at sunrise (tick 0 is the first sunrise)
    (2000, 0.0),     // gone two game hours later
    (11_500, 0.0),
    (13_500, 0.3),   // a light night mist from dusk
    (22_000, 0.3),
    (23_500, 1.0),   // rising before dawn
]);
pub fn mist(self) -> f32 { Self::MIST.sample(self.ticks) }
```

**初始参数**（按截图调校，调校结果写回本文）

晨雾的底高比讨论时说的"海平面"高 4 格、衰减高度从 8 放宽到 10，这样只比海平面略高的河谷和湖面也能有雾。大气雾保留之前调好的底高 63。

| 层 | floor | height | density |
|---|---|---|---|
| 大气雾 | 63（现值） | 48 | 0.0012（现值） |
| 晨雾 | 海平面 + 4 | 10 | 0.02 |

**校准结果**（高、极高两档，tick 23800、500、6000、12500、18000，加中档的 500 和 12500）：
- 晨雾、`SUN_GLOW = 0.05`、`CAVE_GLOW = 0.5` 保持初始值：日出时山谷和树冠下有晨雾，山顶清楚；正午没有晨雾；中档黄昏时太阳周围的雾泛暖，不过曝。
- 体积光去掉远处采样，加 `SHAFT_INTENSITY = 0.3`，见"体积光"一节。
- 正午鸟瞰远景偏白，与本步之前的同一时刻截图逐像素一致，是正午天空和霾本来的样子，不是本步引入的。
- `scenery` 的洞穴机位在地表下 13.5 格（约 y 58），高于海平面 48，按判定没有洞穴雾，所以截图里看不到；洞穴雾由 GPU 测试覆盖。

### 特化

- `VoxelFeatures` 新增 `fog: FogLayers { cave: bool, mist: bool, sun_glow: bool }`，对应着色器定义 `VOXEL_CAVE_FOG`、`VOXEL_MIST`、`VOXEL_SUN_GLOW`。
  - `sun_glow` 取"光晕选项开着并且体积光关闭"。
- 三项全关时，`apply_fog` 只做现在的霾和边界雾，不增加逐片元计算。
- `Default` 为全开，与现有的 `VoxelFeatures::default` 约定一致：没有光影选项的独立场景按全开渲染。

## 体积光

### 阶段

- `ShaderStage::Composite` 放在 `Core3dSystems::EarlyPostProcess`，排在 `bevy::anti_alias::taa::temporal_anti_alias` 之前，与 [光影设置与后处理](2026-12-08-shader-settings-postprocess-design.md) 里预留的位置一致。
- 这时透明 pass 已经画完，水面在场景颜色里；MSAA 也已解析，所以任何抗锯齿模式下都写同一张单采样颜色纹理。

**绑定**（参照 Bevy 自带体积雾的写法 `bevy_pbr/src/volumetric_fog/render.rs`）
- 0 号组：Bevy 的网格视图绑定组 `MeshViewBindGroup`。布局从 `MeshPipelineViewLayouts` 按视图的键取得，着色器定义也照它设置（`MULTISAMPLED`、`DEPTH_PREPASS`、`ATMOSPHERE` 等）。
  - 这样着色器能直接用 `voxel_sun::sunlight`、`bevy_pbr::render::shadows::fetch_directional_shadow`（级联选择和混合都现成，`water_above.wesl` 已经在用）和 `prepass_depth`。
  - 不另写阴影查找库，粒子代码不动。
- 1 号组：`FogBuffer` 和 `ShaftsUniform`；上采样 pass 另有半分辨率纹理和采样器。

### 第一个 pass：步进

半分辨率，`Rgba16Float`，每个视图一张，写法照搬 `WaterPixelEstimates`。

- 射线从眼睛到预通道深度（`DeferredDepth` 写入的完整不透明深度，MSAA 时取第 0 个样本）；天空像素取最远一级级联的远端。
- 采样数 `N` 为 8、12、16 三档。第 i 个采样点在 `t = (i + jitter)² / N²` 处，近处更密。
  - `jitter` 由交错梯度噪声加上 `帧号 × 黄金比例` 得到，交给 TAA 收敛。
- 每一步：
  1. 用 `fetch_directional_shadow` 判断该点是否被太阳照到。
  2. 该点的雾浓度 = `fog.haze` 与 `fog.mist` 两层在该点的密度之和。不开晨雾的档位只用大气雾。
  3. 累加 `透过率(眼睛→该点) × 浓度 × 步长 × 可见`，透过率由浓度沿途累乘得到。
- 只在阴影图覆盖的范围内步进（最远一级级联的远端，约 160 格）。
  - 原设计还在这之外按"没被遮挡"补一个远处采样。实测它给所有远处的霾再加一层阳光，和 `apply_fog` 里霾本身的天空色重复，正午整屏发白，正是之前那次尝试的失败模式，因此去掉。
- 结果再乘 `SHAFT_INTENSITY = 0.3`：全强度时，低太阳穿过晨雾会给整个视野蒙上一层白纱。
- 结果的 RGB = 累加值 × `sunlight(eye)` × `hg(cosθ, 0.6)` × 调制，乘曝光；A 通道存该像素的视图深度，供上采样做深度加权，不另建深度纹理。调制沿用 Complementary：
  - 正午减弱 `(1 − noon)² × 0.875 + 0.125`，`noon` 为太阳方向的 y 分量截到 0..1。它由 `DayTime::shaft_strength()` 算好，写进 `TerrainFog.shafts`。
  - 贴近地平线时增强 `1 + (1 − |dir.y|)²`，按像素在着色器里算。

### 第二个 pass：上采样合成

- 全分辨率。取 4 个半分辨率邻居，按它们 A 通道里的深度与本像素深度的相近程度加权（双边上采样），加性混合到场景颜色。
- 不开 TAA 的档位，这一步的空间加权也能把抖动抹平。

### 水下光束

摄像机在水中时打开 `UNDERWATER` 着色器定义（属于管线键），仍然是同一个 pass：

- 浓度和透过率改用水的光学参数，复用 `water_optics.wesl` 的 `transmission()` 和散射颜色，与水下体积 pass 保持一致。
- 晃动的光线：把采样点沿太阳方向投到水面 `y = water_surface`，取两层滚动的值噪声，相乘后用 smoothstep 收窄成光线图案。
- 越深越弱：乘上阳光从水面到该点的透过率 `transmission((water_surface − y) / max(sun.y, 0.1))`。
- 水面高度：`CameraEnvironment` 新增 `water_surface: f32`。`update_eye` 判断眼睛在水中时，从眼睛所在格向上逐格找到第一个不是水的格，取它的底面作为水面，最多读 16 格；只在眼睛所在格变化时重新求。
  - 源方块的实际水面比格子顶面低约 0.1 格，这点误差对光束图案看不出来。

### 按视图的数据

`ShaftsUniform` 在 render world 的 prepare 阶段按视图生成：

- 采样数；
- 水面高度。

本帧抖动由着色器从 `globals.frame_count` 算出；是否在水中已经是管线键里的 `UNDERWATER`，都不在 uniform 里重复。

体积光需要的雾层参数直接读共享的 `FogBuffer`，不在这里重复。

### 开关

- 世界摄像机上有 `LightShafts { steps }` 组件时才运行，由 `apply_changes` 按选项插入或移除。
- 组件随 `ExtractComponent` 进入 render world。

### 成本估算

- 极高档：0.75 缩放后半分辨率约 1200×750，16 步，约 1440 万次阴影采样。步进约 0.6 ms，上采样约 0.2 ms。
- 高档：原生分辨率的一半是 1600×1000，所以只用 8 步，约 1280 万次采样，与极高档相当。

## 渲染缩放

**选项**：`PostOptions::render_scale`，范围 0.5–1.0，步长 0.05。

**缩放小于 1 时**，资源 `ScaledFrame` 存在（只在缩放时存在），由它负责以下几件事：
- 把每台世界摄像机的目标改为离屏图像，包括缩放期间新生成的摄像机。整条世界管线都在这个分辨率下运行。
  - 图像尺寸为原目标物理尺寸 × 缩放，向上取整；格式用 `TextureFormat::bevy_default()`，主世界拿不到交换链的格式。
  - 图像目标的 `scale_factor` 设为"原目标缩放因子 × 渲染缩放"，于是它的逻辑尺寸与原目标相同。光标坐标、`viewport_to_world`、敲石拾取都不用换算。
  - Bevy 的 `camera_system` 不检测 `RenderTarget` 的变化，所以每次改目标都标记该摄像机的 `Projection` 已变更，并让这个系统排在 `CameraUpdateSystems` 之前，目标尺寸当帧就更新。
- 生成一个呈现摄像机 `Camera2d`，目标为世界摄像机原来的目标，`order` 排在世界摄像机之后，带 `Msaa::Off`、`Tonemapping::None`、`DespawnOnExit(GameState::InGame)`。它负责：
  1. 一个全屏放大 pass：Catmull-Rom 双三次插值，用 9 次双线性采样实现；
  2. Bevy 的 CAS 锐化，强度取 `PostOptions::sharpening`；
  3. UI。
- CAS 放在哪台摄像机，由 `render_scale < 1` 决定，而不是由 `ScaledFrame` 是否已存在决定：`PostOptions::apply` 在缩放时不给世界摄像机挂 CAS，`ScaledFrame::follow` 给呈现摄像机挂上。
- 指定 `IsDefaultUiCamera`：
  - 缩放时给呈现摄像机，不缩放时给激活的世界摄像机；
  - `voxel-player` 切换视角时插拔 `IsDefaultUiCamera` 的代码删除，归属只在一处决定。
- 原目标尺寸或缩放变化时重建离屏图像。
- 没有世界摄像机时（离开游戏）移除 `ScaledFrame`。

**缩放等于 1 时**：世界摄像机直接画到原目标，没有呈现摄像机，和现在完全相同。

**目标不限于窗口**：原目标可以是窗口，也可以是图像，所以 GPU 测试可以用图像目标覆盖这条路径。

**收益**：极高档默认 0.75，像素数降到 56%。按现在约 15 ms 估算，能省出约 5 ms；放大加锐化约 0.3 ms。

## 设置与档位

**新子结构**：`ShaderOptions` 新增 `atmosphere: AtmosphereOptions`，放在 `options/atmosphere.rs`。

```rust
pub struct AtmosphereOptions {
    pub cave_fog: bool,
    pub morning_mist: bool,
    pub sun_glow: bool,
    pub light_shafts: ShaftQuality,   // Off / Low (8) / Medium (12) / High (16), implements Choices
    pub fog_density: f32,            // 0.5..=2.0, step 0.05; scales haze and mist
}
```

**值目录**
- `ShaderOption` 新增 `CaveFog`、`MorningMist`、`SunGlow`、`LightShafts`、`FogDensity`、`RenderScale`，`ALL` 增加到 16 项。
- 读写、修复、改动标记、重置都走现有目录。

**设置页**
- 新增"大气"分页，5 行。
- "后处理"分页多一行"渲染缩放"。
- 名称和悬停说明写在 `voxel-player` 的 `shaders/present.rs`。

**档位预设**

| 选项 | 低 | 中 | 高 | 极高 |
|---|---|---|---|---|
| 洞穴雾、晨雾、太阳光晕 | 关 | 开 | 开 | 开 |
| 体积光 | 关 | 关 | 低（8 步） | 高（16 步） |

高档和极高档开着体积光，所以光晕选项虽然是开的，实际不编译（见"特化"）。
| 雾浓度 | 1.0 | 1.0 | 1.0 | 1.0 |
| 渲染缩放 | 0.75 | 0.75 | 0.75 | 0.75 |

**生效路径**

| 选项 | 生效方式 |
|---|---|
| 三个雾层开关 | `ShaderOptions::features()` → `VoxelFeatures.fog`，管线重新特化 |
| 体积光 | `LightShafts` 组件 |
| 雾浓度 | `FogBuffer::follow` |
| 渲染缩放 | `ScaledFrame` |

**存储**：`settings.toml` 的 `shaders.options.atmosphere` 子表。缺失的键回落到低档，与现有规则一致。

## 模块与文件

`voxel-render`：

| 路径 | 内容 |
|---|---|
| `environment/fog/mod.rs` | 由 `environment/fog.rs` 改成目录：`FogBuffer`、`FogBuffer::follow`、`FogSettings` |
| `environment/fog/layers.rs` | `TerrainFog`、`HeightLayer`、`BorderFog` |
| `environment/fog/cave.rs` | `CameraEnvironment::cave` 的更新系统 |
| `environment/daytime.rs` | `MIST` 时间轴和 `DayTime::mist()` |
| `pipeline/shafts/mod.rs` | `LightShafts` 组件，注册与调度 |
| `pipeline/shafts/pipeline.rs` | 两个 pass 的管线、绑定、按视图纹理 |
| `pipeline/scale.rs` | `ScaledFrame`：离屏目标、呈现摄像机、放大 pass、UI 摄像机归属 |
| `pipeline/mod.rs` | 新增 `ShaderStage::Composite` |
| `options/atmosphere.rs` | `AtmosphereOptions`、`ShaftQuality` |
| `options/catalog.rs`、`profile.rs`、`post.rs` | 新选项与档位 |
| `fog_layers.wesl` | 不含绑定的公共库：`HeightLayer`、`TerrainFog` 结构、层密度和光学厚度、`hg` |
| `material/mod.rs` | `VoxelFeatures.fog` 和着色器定义 |

着色器：
- `assets/shaders/voxel_fog.wesl`：各层函数和 `inscatter`。
- `assets/shaders/light_shafts.wesl`：步进。
- `assets/shaders/light_shafts_upsample.wesl`：上采样合成。
- `assets/shaders/render_scale.wesl`：Catmull-Rom 放大。

`voxel-world`：
- `config.rs`：写 `FogSettings` 而不是直接写缓冲。
- `eye.rs`：读光照的条件改变，并求水面高度。

`voxel-player`：
- `camera/mod.rs`、`spawn/mod.rs`：删掉 `IsDefaultUiCamera` 的插拔。
- `shaders/present.rs`、`panel.rs`：新增"大气"分页。

## 测试

**单元测试**
- `CameraEnvironment::cave`：
  - 地表为 0，海平面以上的山洞为 0；
  - 海平面以下 32 格并且见不到天空时为 1；
  - 半衰期 0.5 秒内过渡一半。
- `DayTime::mist()`：日出为 1，正午为 0，夜里为 0.3，跨午夜（tick 23999 到 0）连续。
- `HeightLayer` 的解析积分只存在于着色器，由下面的晨雾 GPU 测试覆盖；不为测试单写一份 CPU 版本。
- `FogBuffer::follow`：雾浓度选项和晨雾时间都乘进对应的层；输入不变的帧不写缓冲。
- 档位与目录：
  - 低档的 `VoxelFeatures.fog` 三项全关；
  - 每个新选项都覆盖 `repair` 和 `differs`；
  - 预设表与本文一致。
- `ScaledFrame`：
  - 离屏尺寸取整正确，图像目标的缩放因子使逻辑尺寸等于原目标；
  - 0.75 → 1 → 0.75 来回切换后，世界摄像机的 `physical_target_size()` 当帧正确；
  - 任一时刻恰好一个摄像机带 `IsDefaultUiCamera`；
  - 缩放为 1 时没有呈现摄像机，CAS 在世界摄像机上；缩放时 CAS 只在呈现摄像机上。
- `voxel-player`：大气分页显示 5 行，后处理分页显示 8 行。

**GPU 读回测试**（`crates/voxel-render/tests/water_volume` 测试框架）
- `apply_fog` 在视图没有环境贴图时直接返回，所以雾的测试视图要挂一张纯色立方体贴图（`EnvironmentMapLight`），让雾色可预测。
- 雾参数由测试直接写进 `FogBuffer`。
- **晨雾**：同一场景，低处墙在日出时比正午更接近雾色，高处墙变化很小。
- **洞穴雾**：`cave = 1` 时，远处像素趋近 `CAVE_FOG`；带方块光的片元比不带的更暖。
- **太阳光晕**：两面距离相同的墙，朝太阳的那面比背对太阳的更亮；关掉光晕后两面相同。
- **体积光**：一面带洞的挡板背后是空旷区域，光柱经过的像素被提亮，阴影里的像素不变；关掉以后与基准图逐像素一致；MSAA 视图下同样成立。
- **水下光束**：同一机位在两个时刻（推进 `Time`）的光束图案不同；水面下 2 格的眼睛看到的散射比 12 格处亮。
- **渲染缩放**：图像目标下，呈现输出的尺寸等于目标尺寸，内容与缩放为 1 时近似（允许插值误差）。

**实机截图**（`scenery` 示例）
- 黎明（tick 23800）、日出后（tick 500）、正午、黄昏、夜里、洞穴、水下各拍一组，与本步之前对比。
- 本文的初始参数按这些截图调校，最终值写回本文。

## 性能验收

与第 0+1 步同样的测量方法：

| 场景 | 目标 |
|---|---|
| 核显，低档 | ≤ 现在的基线，约 100 ms |
| 4060 Laptop @3200×2000，高档（原生分辨率，8 步体积光） | ≤ 16.7 ms |
| 4060 Laptop @3200×2000，极高档（0.75 缩放，16 步体积光，全部雾层） | 约 12 ms，给第 3–5 步留余量 |

**实测**（`spawn` 示例全屏，各跑 180 帧取中位数；本步之前的提交 `4bc7dbb` 在同一轮里先跑作基准）：

| 场景 | 本步之前 | 本步之后 | 结论 |
|---|---|---|---|
| 核显 Intel RPL-S，低档 | 154.37 ms | 154.79 ms | 在 ±2 ms 内 ✓（这次的出生点时刻与第 0+1 步测的不同，所以基线不是 100 ms） |
| 4060 Laptop，高档 | 12.73 ms | 13.77 ms | ≤ 16.7 ms ✓，体积光和雾层共约 1 ms |
| 4060 Laptop，极高档 | 15.18 ms | 13.58 ms | ≤ 16.7 ms ✓；约 12 ms 的目标没达到，给第 3–5 步留约 3 ms |

放大 pass（呈现摄像机的 2D 主 pass）GPU 0.30 ms。体积光两个 pass 没有接入 Bevy 的按 pass 计时，开销按总帧时间推算。

## 已知取舍

- **水面不写深度**：摄像机在水面以上时，体积光射线会穿到水底，水里那一段按空气算，深水上方的光束会略强。
  - 标 `ponytail:` 注释，上限是"水面以下照空气计"；第 3 步做水面深度时一起修。
- **洞穴程度全局共用**：取当前激活的世界摄像机，分屏时所有视图共用。
  - 标 `ponytail:` 注释，以后改成按视图数据。
- **体积光只到阴影图的覆盖范围**（约 160 格）：更远处没有光束，远处的雾由 `apply_fog` 着色。
- **洞穴雾只在海平面以下**：这个世界的海平面是 48，而地表大多在 64 以上，所以 48 以上的洞穴没有洞穴雾。
- **晨雾的底高是固定高度**（海平面附近），不跟随地形。高于海平面很多的山谷里晨雾较淡。
  - 按地形高度分布会需要一张高度图，不值得。
