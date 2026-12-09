# 水体光学：反射、折射、焦散、泡沫

光影改进路线的第 3 步（路线见 [光影设置与后处理](2026-12-08-shader-settings-postprocess-design.md)），在 [水体](2026-12-04-water-design.md) 的菲涅尔天空反射、太阳高光、湖床吸收之上，加入：

- 法线贴图波纹；
- 折射；
- 屏幕空间反射（SSR）；
- 焦散，从岸上看和潜到水下都有；
- 岸边泡沫。

全部效果都能在光影设置的"水体"分页里配置。

## 目标

- 静水里能看到岸上的山和树的倒影。倒影随波纹轻轻晃动，屏幕上没有的东西退回天空反射。
- 透过浅水看到的湖床随波纹折射晃动；岸边浅于 1 格的水不错位。
- 浅水湖床上有随水面晃动的亮纹；潜到水下，水底和水中的表面也有。焦散随水深变弱，被遮住的地方和夜里没有。
- 岸边浅水有破碎的白色泡沫，泡沫随光照、阴影和方块光变化。
- 性能：
  - 低档在核显上不变慢，生成的水面着色器和现在相同；
  - 高档、极高档在 RTX 4060 Laptop、3200×2000 下 ≤ 16.7 ms；
  - 极高档给第 4–5 步留出 ≥ 1.5 ms。

## 不做

- 平面反射，也就是把场景镜像再画一遍：开销是整个场景再画一遍。
- 世界空间反射：Complementary 在极高档用 Iris 的自定义图像做体素追踪，Bevy 上没有对应的东西。
- 粗糙度模糊：水当作镜面，同 Complementary。
- 倒影里的其他水面和玻璃：场景颜色副本只有不透明场景。
- 从水下往上看水面时的反射，以及全反射。
- 水面顶点起伏：只扰动法线。
- 视差贴图。
- 雨水和湿润表面：游戏没有天气；通用反射归第 5 步。

## 参考调研（Complementary Reimagined/Unbound 源码）

- **前向和全屏 pass 的分工**：水在自己的前向 pass（`gbuffers_water`）里做颜色、法线、泡沫、太阳高光和全部反射；折射是之后 `composite1` 里的全屏 pass。
- **反射**：
  - 视图空间步进 30 步，每步翻倍，命中后细化 6 次；
  - 命中条件按误差和步长比较；
  - 离屏幕边缘越近越淡；
  - 没命中时退回天空，被遮盖的水按天空光压暗天空反射。
- **折射**：
  - 偏移来自一张噪声贴图（不是波纹法线），量为 `强度 / (3 + 距离)`；
  - 乘水的厚度，浅于约 1 格时几乎不偏移；
  - 偏移后的像素如果不是水，就退回原位。
- **焦散**：经阴影颜色图投射，Bevy 的阴影图只有深度，做不到。Unbound 的图案是法线贴图在两个尺度上的有限差分（散度），亮纹出现在法线汇聚处。
- **泡沫**：
  - 判据是湖床与水面的竖直高度差，阈值 1.2–1.6 格，用纹理或噪声打散；
  - 乘天空光；
  - 颜色 `(0.9, 0.95, 1.05)`；
  - 泡沫会减弱反射。
- **波纹**：一张平铺法线贴图，中、小、大三个尺度按相反方向滚动采样。
- **档位**：低档就有泡沫；"很高"档起开折射；所有开阴影的档位都有焦散。

## 现状

- `water_above.wesl` 给朝向空气的水面着色：
  - 6 列程序正弦波（只扰动朝上的面，按像素覆盖的长度淡出）；
  - Schlick 菲涅尔天空反射（`sky_color`，乘天空光²）；
  - GGX 太阳高光；
  - 按湖床深度算透过率和散射；
  - 输出直通 Alpha，靠普通混合透出湖床。
- 湖床深度：`WaterPlugin::copy_bed_depth`（`ShaderStage::DeferredDepth`）在不透明 pass 之后把主深度拷进预通道深度纹理，排在透明 pass 之前。
- 水下：`water_volume.wesl` 的全屏 pass 沿视线积分水体。`WaterPassOrder` 把它排在"透明 pass 的全部前驱"之后、透明 pass 之前。
- 水和玻璃共用半透明体素材质（`AlphaMode::Blend`），在 Bevy 的 `Transparent3d` 阶段绘制。
- 第 2 步已有：
  - `CameraEnvironment.water_surface`：眼睛所在水柱的水面高度；
  - 体积光用的网格视图绑定组写法；
  - `ShaderStage::Composite`。

## 架构

### 场景颜色副本：Bevy 的透射阶段

- **进入透射阶段**：
  - 半透明体素材质的基础材质始终设 `specular_transmission = f32::MIN_POSITIVE`。`StandardMaterial::reads_view_transmission_texture` 因此为真，`ExtendedMaterial` 原样转发，材质的阶段类型是 `Transmissive`。
  - Bevy 随之给片元着色器加 `STANDARD_MATERIAL_SPECULAR_TRANSMISSION` 和 `STANDARD_MATERIAL_DIFFUSE_OR_SPECULAR_TRANSMISSION`。这两个定义会让 PBR 多算一次环境光，还要采样透射纹理。体素材质特化时把它们删掉（`ExtendedMaterial` 先特化基础材质，再特化扩展），PBR 与现在完全相同。`MIN_POSITIVE` 让 `1 − specular_transmission` 在 f32 下正好等于 1。
- **拷贝副本**：中档及以上，世界摄像机挂 `ScreenSpaceTransmission { steps: 1, .. }`。Bevy 在画透射物体前，把不透明场景（含天空、雾）拷进 `view_transmission_texture`，经网格视图绑定组（24、25 号绑定）提供给所有材质。
  - 视图键带上 `VIEW_TRANSMISSION_TEXTURE`，Bevy 的网格管线同名定义着色器宏。水面着色器直接用 `@if(VIEW_TRANSMISSION_TEXTURE)` 选光学路径，不另设宏。
- **只由摄像机组件开关**：
  - 摄像机没有这个组件时，Bevy 按 alpha 模式把材质放回 `Transparent3d`（`bevy_pbr` `material.rs` 的 `queue_material_meshes`）。所以低档、没有光影选项的独立场景和 GPU 测试里，水面走现在的混合路径，画面和生成的着色器都不变。
  - 反过来不能出现"摄像机有组件、材质不透射"：这时水面在 `Transparent3d` 里画，副本没有准备，24 号绑定是全零的后备纹理，光学路径会画出黑水。所以透射标记写死在材质上，不随选项变。

### 渲染顺序

| 顺序 | 内容 | 变化 |
|---|---|---|
| 1 | 不透明 pass | — |
| 2 | `ShaderStage::Deferred`、`DeferredDepth`（湖床深度拷贝） | `DeferredDepth` 增加 `.before(main_transmissive_pass_3d)` |
| 3 | 水下焦散 → 水下衰减 | 衰减和新增的焦散 pass 排在 `main_transmissive_pass_3d` 之前 |
| 4 | Bevy 拷贝场景颜色，透射阶段画水面和玻璃 | 由 Bevy 完成 |

- `WaterPassOrder` 仍然收集 `main_transparent_pass_3d` 的全部前驱（其中有 Bevy 大气的 `render_sky`，它只排在透明 pass 之前，与透射 pass 没有先后），然后给每个前驱加三条边：到衰减、到焦散、到 `main_transmissive_pass_3d`。这样天空和空气透视一定在副本之前画完，不会盖住水面。
| 5 | 透明 pass，以及之后的体积光、TAA | — |

- 摄像机在水下时，副本已经带上水下焦散和衰减，所以从下往上看的水面折射与水中画面一致。

### 模块与文件

`voxel-render`：

| 路径 | 内容 |
|---|---|
| `options/water.rs` | `WaterOptions`、`WaterReflections` |
| `material/mod.rs` | 半透明材质的透射标记；删掉 Bevy 的透射宏；`VoxelFeatures.water`（`WaterFeatures`）；`VOXEL_WATER_CAUSTICS`、`VOXEL_WATER_SSR_STEPS` 着色器定义；法线贴图绑定 112、113 |
| `water/caustics.rs` | 水下焦散 pass |
| `water/mod.rs` | 调度改动，`WaterNormals` 资源（法线贴图句柄） |
| `water/transparency.rs` | `WaterPassOrder` 让透明 pass 的前驱也排在透射 pass、焦散之前；水下标记 `WaterSwitch` 的开启随衰减提前到透射 pass 之前，所以透射阶段里的水和玻璃也在标记范围内 |
| `water_normals.wesl`（库） | 不声明绑定，贴图和采样器作为参数传入：`water_ripples(...)`、`caustic_pattern(...)`、`foam_height(...)` |
| `water_optics.wesl` | 新增材质绑定 112、113（法线贴图和采样器），与 111 号的 `sky_light` 放在一起 |

着色器（`assets/shaders/`）：

| 文件 | 内容 |
|---|---|
| `water_above.wesl` | 合成：两条路径，光学路径和现在的混合路径 |
| `water_refraction.wesl` | `refracted_bed(...)` |
| `water_reflection.wesl` | `reflection(...)`：SSR 和天空回退 |
| `water_foam.wesl` | `foam_cover(...)` |
| `water_caustics.wesl` | `caustic_light(...)`：焦散光强，岸上和水下共用 |
| `water_caustics_pass.wesl` | 水下焦散 pass |
| `voxel.wesl` | 泡沫混进纹理 |

工具：`tools/texgen/misc.py` 新增 `water_normal()`，`texgen.py` 把它写进 `textures/environment/water_normal.png`。

## 法线贴图波纹

**贴图**
- 128×128 灰阶高度场，由多层整数频率的周期噪声叠加而成，所以可以无缝平铺。
- 由高度场的中心差分求法线，写成 RG = `0.5 + 0.5·n.xz`，B 存高度，供泡沫打散。
- 高度场四层周期噪声 `(4,8,16,32 格, 权重 .45/.3/.15/.1)`，差分乘 `strength = 18`，平均倾斜约 0.31。
- 按美术规则由 texgen 生成，不手改 PNG。
- 加载时 `is_srgb = false`；采样器重复寻址、线性过滤；没有 mip 链，远处靠淡出防闪烁。
  - 内容包由 `load_folder` 按默认设置整体加载，之后再传加载设置会被忽略。所以这些设置写在旁边的 `water_normal.png.meta` 里，任何加载都按它来。

**采样**（`water_ripples(normals, normals_sampler, position, normal, footprint, time) -> vec3`，只在 `VIEW_TRANSMISSION_TEXTURE` 下使用）
- `p = position.xz × 0.08`，大约 12.5 格铺一次；`wind = globals.time × 0.04`。
- 三个尺度：
  - 中：`p + wind`，权重 1.0；
  - 小：`4p − 2·wind`，权重 0.45；
  - 大：`0.25p − 0.5·wind`，权重 1.2。
- 贴图存的就是朝上法线的 xz 分量（不是坡度），`n.xz = rg × 2 − 1`。按权重求和，乘总强度 `RIPPLE_STRENGTH = 0.12` 得到 `s`，结果为 `normalize(normal + vec3(s.x, 0, s.y))`，不取反。焦散图案用同一个约定。
  - 围绕面自己的法线扰动：斜的流水面保持自己的坡度。若按竖直向上构造，坡度本身会变成折射偏移，溪流下的湖床会整体错开几个像素。
- 每个尺度的纹素边长是 `1 / (128 × 0.08 × 尺度)` 格。一个像素覆盖的水面长度超过两个纹素时，这个尺度淡出。
- 只有朝上的面有波纹，侧面返回原法线。
- 关着 `VIEW_TRANSMISSION_TEXTURE` 时（低档）仍用现在的 6 列正弦波，开销不变。

校准后波纹数值不变（`RIPPLE_STRENGTH = 0.12`）。

## 折射

`refracted_bed(frag_coord, position, rippled, normal, distance, straight: WaterBed) -> RefractedBed { uv, bed: WaterBed }`：

- `WaterBed { point, path }` 是水面像素背后的湖床点和视线在水里的长度。`voxel.wesl` 对每个朝空气的水面片元只用 `bed_behind` 读一次预通道深度、重建一次湖床点，泡沫、透过率和折射的回退都用这一份。

- `offset = (rippled − normal).xz × REFRACTION / (3 + distance) × smoothstep(0.5, 1.5, path)`，初始 `REFRACTION = 0.06`。
  - `path` 是本像素视线在水里的路程。浅于 0.5 格不偏移，1.5 格以上全量。
- 屏幕坐标以副本的尺寸为准：`uv = frag_coord.xy / textureDimensions(view_transmission_texture)`，同 Bevy 的 `transmission.wesl`。
- 偏移后的 `uv'` 处，下列情况退回原来的 `uv`：
  - 预通道深度比水面片元更近：水面前面的东西不会被折射进来；
  - 由该深度重建的世界点高于水面（`y > position.y`）：水面后方岸上的地形不会被折射进来。
- 返回 `uv'` 和该处的湖床。透过率按它的路程计算，焦散用它的点。
- `REFRACTION = 0.06` 校准后不变：3200 宽的屏幕上约 2 像素的晃动。

## 泡沫

`foam_cover(position, normal, bed: WaterBed, sky_light) -> f32`，在 `voxel.wesl` 光照之前调用，只对朝上的水面、开着 `VIEW_TRANSMISSION_TEXTURE` 时计算：

- `water = bed.path` 是视线在水里走的长度。湖床点高于水面时不是这片水的湖床，没有泡沫。
- `edge = saturate(1 − water / 0.9)`；`n` 是法线贴图 B 通道在 `position.xz × 0.5` 处的值（2 格铺一次）。
- 用视线长度而不是竖直高度差：低角度看过去时，视线碰到的是远处的岸壁，那一点离水面的高度很小，按高度判断会在岸前铺出一条好几格宽的泡沫带。
- `foam = saturate(edge × 1.5 − n) × (0.4 + 0.6 × sky_light)`。
- **校准说明**：最浅的体素水面也比湖床高约 0.89 格，所以按 Complementary 的 1.2–1.6 格阈值，整片一格深的浅滩都会起泡沫。改为只在 0.9 格以内起泡，也就是岸壁就在水面后方的地方；再用图案减去一部分，让泡沫带碎成斑块和碎点，而不是一条均匀的白边。
- 混进纹理：`texel.rgb = mix(texel.rgb, FOAM, foam)`，`texel.a = mix(texel.a, 1, foam)`，`FOAM = (0.9, 0.95, 1.05)`。因此泡沫和纹理一起受 PBR 光照、阴影和方块光。
- `foam` 传给 `water_above`，反射权重乘 `1 − foam`。

## 合成（`VIEW_TRANSMISSION_TEXTURE`）

只用于朝上的水面。侧面和其他半透明面仍走混合路径，输出直通 alpha，与现在相同；两种输出在同一条管线里共存。

F 是菲涅尔反射率，a 是纹理加泡沫后的不透明度。`water_above` 返回两部分：

```
surface = 混合路径的 (rgb, alpha)，只是反射项乘 (1 − foam)    // 直通 alpha，同现在
bed     = (1−F)·(1−a)·T · view_transmission_texture(uv')·(1 + caustics)
```

`voxel.wesl` 先对 `surface` 做雾，再合成：

```
fogged = apply_fog(surface)
out    = vec4(fogged.rgb · fogged.a + bed, 1)
```

- 副本里的湖床在不透明 pass 里已经按自己的距离做过雾，所以 `bed` 不再过雾。这与混合路径完全对应：混合时目标里的湖床也是雾过的，乘的是 `1 − alpha = (1−F)(1−a)T`。
  - 因此没有偏移、没有焦散时，光学路径与混合路径的结果相同，中档水的颜色深浅不变。
- `T`、`scatter`、`sky_light²` 的规则沿用现有代码。散射乘 `exposure_scale`；副本、天空和高光已经乘过曝光。
- `reflection` 由下一节给出；关掉 SSR 时就是现在的天空反射。

## 屏幕空间反射

步数由 `VOXEL_WATER_SSR_STEPS` 给出，高档 16、极高档 24；为 0 时不做 SSR。`water_reflection(position, rippled, direction, frag_coord, distance, sky)`，`direction` 由 `mirror_direction` 求出，`sky` 由 `sky_reflection` 求出，混合路径也用这两个函数：

- **天空反射**：照旧沿 `reflect(-eye, rippled)` 取环境贴图，y 取绝对值，乘天空光²。
- **起点和方向**：
  - 起点为水面片元的视图坐标，沿波纹法线外推 `0.05 + 0.02 × 距离`；
  - 方向为反射向量转到视图空间。
  - 方向朝着摄像机（视图空间 z 分量 > 0）时直接返回天空反射。
- **步进**：
  - 采样点按平方分布铺满固定的 96 格射程：第 i 步在 `96 × ((i + 抖动) / 步数)²` 处，抖动是交错梯度噪声，与体积光的写法相同。
  - 最初的写法是"首步 0.5 格、每步乘 1.6"：第 11 步就超过 96 格，之后的命中都被距离淡出清零，所以 24 步和 16 步画面一样，远处命中也因步子太大而闪烁。改成平方分布后，每一步都落在射程内。
  - 每一步把射线点投到屏幕，出屏即停。
  - 读预通道深度并换成视图深度。射线点比场景表面更远，并且差距小于 `步长 × 1.5 + 0.5`，记为命中。
  - 命中后在最后一段里二分 6 次。
- **可信度**：
  - 离屏幕边缘 10% 内平滑降为 0；
  - 射线总长 64 格以后线性减弱，96 格时为 0；
  - 细化后残留的深度差大于 1 格时为 0。
- **结果**：`mix(sky_reflection, transmission_texture(hit_uv), 可信度)`。

## 焦散

**图案**（`caustic_pattern(normals, normals_sampler, xz, time) -> f32`，在 `water_normals.wesl`）
- 两个尺度：`q1 = xz × 0.10 + wind`，`q2 = xz × 0.075 − wind`。
- 各取法线贴图在 `±3` 纹素处的中心差分，求法线场的汇聚度（散度取负），两者相加得 `f`。差分取 3 纹素宽，跳过贴图最细的颗粒，否则焦散是一片碎斑。
- `pattern = saturate(f − 0.6)² − 0.057`：只有汇聚最强的约 12% 发亮，成细亮纹；减去整张贴图上的均值 0.057（由生成的贴图实测），湖床的平均亮度不变。贴图改了要重新测这个均值。
- 校准经过：直接把散度放大截断，得到的是明暗各半的迷彩色块，不像焦散。

**强度**
```
caustics = CAUSTICS × pattern(S.xz) × sun_visible(P) × daylight(P) × transmission(depth × slant)
```
- `S = P + to_sun × depth / to_sun.y` 是阳光到达 `P` 前穿过水面的位置，`depth = 水面Y − P.y`，`slant = 1 / max(to_sun.y, 0.1)`。
- `sun_visible` 是 `fetch_directional_shadow` 的结果。
- `daylight` 取自 `voxel_sun`：太阳落下为 0，日出日落时偏红。
- 校准后 `CAUSTICS = 1.2`：现在只有细纹发亮，所以强度比最初的 0.6 高。

**从岸上看**（`water_above` 里，`VOXEL_WATER_CAUSTICS` 下）
- `P` 由 `uv'` 处的湖床深度重建，水面高度取当前片元的 y。
- 作用于副本里的湖床颜色：`bed × (1 + caustics)`，见"合成"。

**水下**（`water/caustics.rs` 加 `water_caustics_pass.wesl`）
- 条件：摄像机在水下，带 `WaterCaustics` 组件，并且太阳在地平线以上（用 `DayTime::shaft_strength() > 0` 判断）。
- 全屏 pass。0 号组是网格视图绑定组，写法同体积光；1 号组是法线贴图、采样器和每视图 uniform `{ water_surface }`。
- 画进主 pass 的颜色附件（`ViewTarget::get_color_attachment()`），管线键带上视图的 MSAA 采样数，同水下衰减。
- 每个像素由预通道深度重建 `P`；天空像素、以及 `P.y ≥ water_surface` 的像素输出 0。
- 混合：颜色的源因子取目标颜色、目标因子取 1，结果为 `场景 × (1 + caustics)`；alpha 保持不变。主纹理是 HDR 浮点，亮纹可以超过 1。
- 排在 `ShaderStage::DeferredDepth` 之后、水下衰减之前（见"渲染顺序"）。
- 水面高度用 `CameraEnvironment.water_surface`，是眼睛上方那片水面的近似。看向别的水体时不准，在代码里标 `ponytail:` 注释，与体积光共用这个上限。

## 设置与档位

```rust
pub struct WaterOptions {
    pub detail: bool,                   // ripples, refraction, foam: needs the scene color copy
    pub caustics: bool,
    pub reflections: WaterReflections,  // Sky, Low (16 steps), High (24 steps); implements Choices
}
```

- 字段只有 3 个，不需要 typed-builder。
- `ShaderOptions::features()`：
  - `water.caustics = detail && caustics`；
  - `water.ssr_steps = if detail { reflections.steps() } else { 0 }`。
- 值目录新增 `WaterDetail`、`WaterCaustics`、`WaterReflections` 三项。
- 设置页新增"水体"分页，3 行。说明里写明焦散和屏幕空间反射都需要"水体光学"开着。

**生效路径**

| 选项 | 生效方式 |
|---|---|
| `detail` | `apply_changes` 给世界摄像机插入或移除 `ScreenSpaceTransmission`；材质的阶段和着色器随视图键切换，所有体素管线重新特化一次 |
| `caustics` | `VoxelFeatures.water.caustics` 对应 `VOXEL_WATER_CAUSTICS`；`apply_changes` 插入或移除 `WaterCaustics` |
| `reflections` | `VoxelFeatures.water.ssr_steps` 对应 `VOXEL_WATER_SSR_STEPS` |

**档位**

| | 低 | 中 | 高 | 极高 |
|---|---|---|---|---|
| 水体光学 | 关 | 开 | 开 | 开 |
| 焦散 | 关 | 开 | 开 | 开 |
| 反射 | 天空 | 天空 | 低（16 步） | 高（24 步） |

## 测试

**单元测试**
- 档位表加水体三列；值目录覆盖新项。
- `features()` 在 `detail` 关闭时关掉焦散和 SSR。
- `ScreenSpaceTransmission` 和 `WaterCaustics` 随选项插入或移除；选项不变的帧不触碰。
- 设置页"水体"分页显示 3 行。
- texgen：`water_normal()` 输出 128×128，左右、上下边缘可以无缝衔接，R、G 的均值在 0.5 附近（法线没有整体倾斜）。

**GPU 读回测试**（`water_volume` 测试框架；水面视图挂 `ScreenSpaceTransmission`）
- 测试图像至少 256×256，否则折射偏移不到一个像素；单采样和 MSAA 4× 视图都跑。
- 除了专门测晃动的那个测试，时间冻结（`TimeUpdateStrategy::ManualDuration(Duration::ZERO)`），开关前后的读回才能逐像素比较。
- 太阳不放在摄像机的镜面方向上，避免高光盖住测量区域。
- 测试摄像机不是 HDR，颜色会截到 0..1；测量区域的亮度要远离两端。
- **折射**：条纹湖床上方 3 格深的水，随时间晃动；0.5 格深的地方不晃动；水面前方的柱子不被折射进水面。
- **SSR**：水面前方立一面红墙。高档下，墙倒影位置的水面像素偏红；移走墙后退回天空颜色；`ssr_steps = 0` 时与天空反射逐像素一致。
- **泡沫**：0.3 格深处的像素比 3 格深处更亮、更接近白色。
- **焦散**：
  - 从岸上看：开焦散时湖床像素的方差变大、均值变化小于 5%；太阳被挡住时与不开焦散的结果一致。
  - 水下：水面以下的墙面像素出现明暗起伏；水面以上的墙面不受影响。
- **低档不变**：不挂 `ScreenSpaceTransmission` 时，现有的水体 GPU 测试全部通过，结果逐像素不变。
- **光学下的水下与玻璃**：`blends_only_water_in_front_of_visible_geometry` 在挂组件时再跑一遍；水面前方的玻璃照常叠加。

**实机截图**
- `scenery` 示例的 `sea`、`shallows`、`stream`、`underwater`、`snowy-lake` 机位。
- 中、高、极高三档，正午和黄昏。
- 和本步之前对比；校准后的常量写回本文。

## 性能验收

`spawn` 示例全屏，本步之前的提交在同一轮里先跑作基准：

| 场景 | 目标 |
|---|---|
| 核显，低档 | 在基线 ±2 ms 内 |
| 4060 Laptop，高档 | ≤ 16.7 ms |
| 4060 Laptop，极高档 | ≤ 16.7 ms，并且比基线多出的不超过 1.5 ms，给第 4–5 步留余量 |

另外在 `scenery` 的 `sea` 机位（满屏是水）记录高档和极高档的帧时间，作为 SSR 的最坏情况。

**实测**（这次的桌面是 2560×1440，不是 3200×2000；`spawn` 各跑 180 帧取中位数，`scenery` 取每个机位最后 120 帧的中位数；基线是提交 `46f7b7c`，同一轮里先跑）：

| 场景 | 基线 | 本步 | 结论 |
|---|---|---|---|
| 核显 Intel RPL-S，低档，`spawn` | 100.45 ms | 100.22 ms | 在 ±2 ms 内 ✓ |
| 4060 Laptop，中档，`spawn` | 9.82 ms | 10.04 ms | +0.22 ms |
| 4060 Laptop，高档，`spawn` | 9.60 ms | 9.68 ms | ≤ 16.7 ms ✓ |
| 4060 Laptop，极高档，`spawn` | 10.46 ms | 10.84 ms | ≤ 16.7 ms ✓，+0.38 ms |

水面机位（`scenery`，正午）：

| 机位 | 中档 基线 → 本步 | 极高档 基线 → 本步 | 高档 本步 |
|---|---|---|---|
| `sea` | 8.99 → 9.78 ms | 7.86 → 8.38 ms（审查修复后 8.71 ms） | 9.63 ms |
| `shallows` | 8.71 → 9.65 ms | 8.54 → 9.24 ms | 9.66 ms |
| `underwater` | 16.59 → 17.23 ms | 11.19 → 11.50 ms（审查修复后 10.74 ms） | 13.57 ms |
| `snowy-lake` | 8.65 → 9.71 ms | 8.71 → 8.71 ms | 9.74 ms |

- 满屏是水时，极高档最多多出 0.85 ms（SSR 改为铺满射程之后），在 1.5 ms 的预算内。
- 中档多出约 1 ms，主要是场景副本的拷贝，以及 MSAA 4× 下的全屏水面。
- 中档水下本来就是 16.6 ms，这是 MSAA 下水下衰减的老开销；焦散只多 0.6 ms。
- `scenery` 示例现在会记录每个机位的帧时间中位数。

**截图观察**（`scenery`，中、高、极高三档）：
- 中档与之前相比，水的颜色深浅不变，多了波纹、折射、泡沫和焦散；溪流（侧面和斜面）不变。
- 阳光高光变成法线贴图的细碎波纹。
- 焦散是稀疏的细亮纹，太阳落下后消失。
- 泡沫只在岸壁边缘，碎成斑块。
- 俯视机位里看不到 SSR 倒影，因为画面里没有岸上的地形可以反射；倒影由 GPU 测试验证。

## 已知取舍

- **玻璃不透过水面显示**：副本在透射物体之前拷贝，水面后面的玻璃在折射里看不到（Bevy `steps = 1` 的限制）。
- **SSR 只能反射屏幕上可见的东西**：屏外和被遮挡的部分退回天空；倒影里看不到别的水面和玻璃。
- **水下焦散和体积光共用一个水面高度近似**：看向别的水体时不准。
- **其他半透明物体总在水面之上**：粒子、挖掘裂纹、敲石预览在 `Transparent3d` 里，中档起排在透射阶段之后。水下的粒子和裂纹从岸上看会直接画在水面上，不被水衰减。
- **排序错误变成遮挡**：朝上的水面在光学路径下输出不透明颜色，也不写深度。水面和玻璃在同一网格里按四边形中心排序，排错时，后画的朝上水面会盖掉它前面的玻璃，而不是错误地混合。侧面仍走混合路径，不受影响。
- **晨雾与水的交互不变**：干燥射线穿过水面时按空气计算，沿用第 2 步的已知取舍。
