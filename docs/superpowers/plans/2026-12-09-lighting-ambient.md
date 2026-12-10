# 漫反射与环境光 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 本步加入以下 5 项，全部可在光影设置的"光照"分类里配置：
- 按 Complementary 重写环境光模型；
- 手持光源；
- 软阴影（Bevy PCSS）；
- SSAO；
- 彩色方块光（GPU 体积扩散）。

**Architecture:**
- 环境光模型和手持光改的是体素、粒子着色器。
- 软阴影用 Bevy 的 PCSS，只在 TAA 下打开；内部的太阳可见度查询改成自写的硬件采样。
- SSAO 是新阶段 `ShaderStage::Occlusion` 里的两个全屏 pass。
- 彩色光：
  - `voxel-world` 按 `voxel-render` 给的编码表，把区块占据数据写进 `ColoredLightVolume`；
  - 主世界每帧把待传区块取进上传资源，渲染世界写进环形寻址的 3D 纹理；
  - 每帧在 `RenderGraphSystems::Begin` 用计算着色器扩散两步，与摄像机数量无关；
  - 体素材质在法线方向偏移半格处采样，只取颜色。

**Tech Stack:** Rust 2024，Bevy 0.20.1（`experimental_pbr_pcss`、计算管线、存储纹理），WESL。

**Spec:** `docs/superpowers/specs/2026-12-09-lighting-ambient-design.md`

## Global Constraints

- **遵守 `AGENTS.md`：**
  - 非平凡逻辑写英文注释，每个新函数写函数级注释。
  - 超过 3 个字段的结构体用 `typed-builder`（`LightingOptions`、`ColoredLightVolume`）。
  - 克隆 `Arc` 写 `Arc::clone(&x)`。
  - 测试只放在 `tests/` 或 `#[cfg(test)] mod tests` 里。
  - tracing 宏写完整路径，加普通格式化参数。
  - 操作写成持有所需上下文的结构体上的方法；固有 `impl` 只能写在定义该类型的 crate 里。
  - 着色器一律是 `.wesl`。
  - 依赖登记在根 `[workspace.dependencies]`。
- **提交：** 用户要求时才提交；在 main 上提交，不开分支；提交前读 `.gitmessage`，并跑 `pre-commit run --all-files`。
- **数值照抄 spec：**
  - 环境光：
    - `ambient = smoothstep(0, 1, sky)`；
    - `direct = saturate(sky × 4) × beyond`，`beyond` 在级联远界前 16 格内从 1 渐变到 `sky⁸`；阴影关闭或 `num_cascades == 0` 时 `beyond = sky⁸`；
    - 不受 PBR 光照的面：`日光 × (0.45 × ambient + 0.55 × sun_visible × direct) + 0.45 × 夜间环境 × ambient`；
    - `CAVE_LIGHT = (0.45, 0.475, 0.6) × 0.027`；
    - `LAMP_DAYLIGHT_DIM = 0.5`，方块光和手持光都乘 `1 − 0.5 × sky² × 白天份额`；
    - 水面 `water_scatter` 保持现有公式（天光²），不接入新模型。
  - `SkyLight`：32 字节，`new()` 默认洞穴亮度 1、白天份额 1。
  - 手持光：`origin = 玩家脚下 + EYE_HEIGHT − 0.7`；`d = |pos − origin| × 1.33`，等级 `max(level − d, 0)`，与方块光平方和开方叠加。
  - 软阴影：`soft_shadow_size` 小 5、中 10、大 20，只在 TAA 且非"关"时设置，摄像机同时取 `Temporal`；其他情况 `None` 加 `Gaussian`。
  - SSAO：
    - 低档 4 轮、尺度 0.4，高档 12 轮、尺度 0.6；
    - 线性视图深度（格）；公式先在 CPU 上验证：平地 ≥ 0.97，墙角 ≤ 0.85；
    - 视图深度小于 0.3 格、天空的像素输出 1；
    - 按雾量淡回 1；
    - 无 TAA 时 4×4 平铺噪声加 4×4 深度感知模糊。
  - 彩色光：
    - 体积 128 × 64 × 128 或 256 × 128 × 256；纹理轴为世界 (x, z, y)；
    - 窗口中心是离眼睛最近的区块角点；
    - 扩散：邻格和 / 6.42，每帧两次派发；光源值 = 颜色 × 等级/15 × 1000；
    - 新进入的区块不清 A、B；远跳（超过半个体积）整体清零；
    - 在 `世界坐标 + 法线 × 0.55` 处采样；亮度 < 1e-3 时用 `LAMP_COLOR`；淡出按各轴归一化，超过 0.5 后淡回；
    - 初始颜色：火把 `(1.0, 0.55, 0.25)`，灯 `(1.0, 0.85, 0.6)`，熔炉 `(1.0, 0.5, 0.2)`。
- **档位**：

  | | 低 | 中 | 高 | 极高 |
  |---|---|---|---|---|
  | SSAO | 关 | 低 | 低 | 高 |
  | 软阴影 | 关 | 关 | 中 | 大 |
  | 彩色光 | 关 | 关 | 128 | 256 |
  | 手持光 | 开 | 开 | 开 | 开 |
  | 洞穴亮度 | 100% | 100% | 100% | 100% |

- **性能预算**（4060 Laptop，3200 × 2000，极高档）：总计 ≤ 16.7 ms；SSAO ≤ 1.0 ms，扩散 ≤ 1.5 ms，PCSS 比 Gaussian 多 ≤ 1.2 ms（实测后用户同意放宽，原为 0.7 ms）。任务 4、5、7 做完各测一次。
- **事实**：
  - 区块边长 32（`Chunk::SIZE`），存储下标 `x + 32z + 1024y`；
  - 世界区块纵向范围 `ChunkPos::MIN_Y = -4` 到 `MAX_Y = 8`（不含）；
  - 挡光取 `BlockState::is_full_occluder()`；
  - 中档抗锯齿是 MSAA4，高、极高档是 TAA。
- **运行环境：** 窗口截图和实机测试在当前桌面上跑。文档用简体中文，代码注释用英文。

## Review Focus

1. **运行中切换彩色光**（关 → 128 → 256 → 关）。
   - 期望：不出验证错误；材质换绑新的体积纹理；关闭后暖色恢复，渲染世界的资源被移除；用默认材质建的物体（掉落物）一直正常绘制。
   - 测试：任务 7 `colored_light_follows_the_option`。
2. **玩家一次移动很多区块**（传送、换世界）。
   - 期望：整个体积清空后重填，不出现上一处的颜色。
   - 测试：任务 6 `jumping_far_resets_the_volume`；任务 7 `colors_survive_recentering`。
3. **在光源旁放置或挖掉方块**。
   - 期望：约 0.1 秒内颜色跟着变；挖掉火把后颜色消失。
   - 测试：任务 7 `removing_a_source_fades_its_color`。
4. **白天的树荫和黄昏的洞穴**。
   - 期望：树荫下的草不发黑；黄昏和阴影关闭时，深洞里的墙不被阳光照亮。
   - 测试：任务 2 `shaded_plants_match_shaded_ground`、`without_shadows_deep_caves_stay_dark`。
5. **MSAA 视图开 SSAO**。
   - 期望：正常变暗，不出验证错误。
   - 测试：任务 5 的 GPU 测试同时跑 `Msaa::Off` 和 `Msaa::Sample4`。

---

### Task 1: 光照选项、档位、设置页

**Files:**
- Modify：
  - `crates/voxel-render/src/options/{lighting.rs, shadows.rs, catalog.rs, profile.rs, mod.rs}`
  - `crates/voxel-render/src/material/mod.rs`：`VoxelFeatures`
  - `crates/voxel-render/src/lib.rs`：导出
  - `crates/voxel-player/src/settings/shaders/{present.rs, mod.rs}`
  - `assets/content/assets/horizon/lang/{en_us,zh_cn}.json`
- Test：上述文件的 `mod tests`；`crates/voxel-player/tests/inventory_input/shader_settings.rs`

**Interfaces:**
- Produces：

  ```rust
  // options/lighting.rs
  #[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)] pub enum Occlusion { #[default] Off, Low, High }
  impl Occlusion { pub const fn iterations(self) -> u32 /* 0, 4, 12 */; pub const fn scale(self) -> f32 /* 0, 0.4, 0.6 */ }
  #[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)] pub enum ColoredLight { #[default] Off, Near, Far }
  impl ColoredLight { pub const fn extent(self) -> Option<UVec3> /* None, (128,64,128), (256,128,256), world x×y×z */ }
  #[derive(Clone, Copy, Debug, PartialEq, Reflect, TypedBuilder)]
  pub struct LightingOptions { pub emission: bool, pub occlusion: Occlusion, pub colored_light: ColoredLight,
                               pub held_light: bool, pub cave_brightness: f32 }
  impl LightingOptions { pub const CAVE_BRIGHTNESS: RangeInclusive<f32> = 0.0..=2.0; }
  // options/shadows.rs
  #[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)] pub enum SoftShadows { #[default] Off, Small, Medium, Large }
  impl SoftShadows { pub const fn size(self) -> Option<f32> /* None, 1, 2, 3 */ }
  // ShadowOptions 新增 pub soft_shadows: SoftShadows
  // material/mod.rs: VoxelFeatures 新增 colored_light: bool, held_light: bool
  ```

  - 三个枚举都实现 `Choices`。
  - 取值目录新增 `Occlusion`、`SoftShadows`、`ColoredLight`、`HeldLight`、`CaveBrightness`，`ShaderOption::ALL` 变为 24 项。
  - 设置页里这 5 项都归"光照"分类。

- [ ] **Step 1: 写失败测试。**
  - `profiles_match_the_spec_table` 按 Global Constraints 的档位表加列（中档软阴影为关）。
  - `features()` 映射：`colored_light = lighting.colored_light != Off`，`held_light = lighting.held_light`。
  - catalog：新项往返；`CaveBrightness` 截到 0–2、步长 0.05。
  - `voxel-player`：`lighting_tab_shows_eight_rows`，光照分类原有 3 行，加 5 行。
  - 更新 `matching_another_profile_stays_custom`：把高档和极高档的新差异（SSAO、软阴影、彩色光）加入要编辑的列表。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p voxel-render options`；`cargo test -p voxel-player --test inventory_input shader_settings`。
- [ ] **Step 3: 实现。**
  - `ShaderProfile::options` 用 builder 写入档位表。
  - `apply_features` 新增宏 `VOXEL_COLORED_LIGHT`、`VOXEL_HELD_LIGHT`，两个阶段都加。
  - 语言文件（zh / en）：
    - SSAO：关 / 低 / 高；"在墙角和缝隙里加阴影，需要 TAA 才能消掉噪点。"
    - 软阴影：关 / 小 / 中 / 大；"阴影在接触处锐利、远处变软。需要 TAA，否则不生效。"
    - 彩色光：关 / 近 / 远；"火把、灯等光源带颜色，在玩家周围 128 / 256 格内生效。"
    - 手持光："手持火把等光源时照亮周围。"
    - 洞穴亮度："天光照不到的地方保留的微光。"
- [ ] **Step 4: 运行，确认通过**：`cargo test --workspace`；clippy。
- [ ] **Step 5: 提交**（须经用户许可）：`feat(render): add lighting options for occlusion, soft shadows and colored light`

---

### Task 2: 环境光模型

**Files:**
- Modify：
  - `crates/voxel-render/src/cell_light.wesl`
  - `crates/voxel-render/src/water_optics.wesl`：`SkyLight` 结构；`water_scatter` 内联旧公式
  - `crates/voxel-render/src/environment/{daylight.rs, daytime.rs}`、`crates/voxel-render/src/lib.rs`（`SkyLight` 的运行条件）
  - `assets/shaders/{voxel.wesl, particle_surface.wesl, particle_surface_vertex.wesl}`
  - `crates/voxel-world/src/particles/surface.rs`：`SurfaceTable` 的天空头部加洞穴微光
- Test：
  - `crates/voxel-render/tests/water_volume/ambient.rs`（新建）
  - 已有 GPU 测试里依赖旧模型的期望值

**Interfaces:**
- Produces：

  ```wgsl
  // cell_light.wesl
  struct LightShares { ambient: f32, direct: f32 }
  // ambient = smoothstep(0, 1, sky); direct = saturate(sky * 4) * beyond, beyond as in Global Constraints
  fn light_shares(sky: f32, view_z: f32) -> LightShares
  fn illuminate_cell(lit: vec3<f32>, albedo: vec3<f32>, shares: LightShares, lamp: vec3<f32>, exposure_scale: f32) -> vec3<f32>
      // lit × direct + cave light + lamp, where `lamp` is the already colored, already dimmed block light
  fn lamp_light(level: f32, sky: f32) -> f32   // level² × (1 − LAMP_DAYLIGHT_DIM × sky² × sky_light.daylight)
  // water_optics.wesl: SkyLight { light: vec3, water_ambient: f32, cave_brightness: f32, daylight: f32, _pad: vec2 }
  ```

  ```rust
  // environment/daylight.rs
  impl SkyLight { pub fn new(buffers: &mut Assets<ShaderBuffer>) -> Self }   // 32 B: midday light, cave 1, daylight 1
  // SkyLight::follow 在 DayTime 或 ShaderOptions 变化时运行；cave_brightness 取选项，daylight 取 1 − DayTime::night()
  ```

  - `light_shares` 只在 `@if` 有网格视图绑定的阶段可用；粒子着色器另按同一公式计算（无级联数据时 `beyond = sky⁸`）。
  - `voxel_sun.wesl` 的 `sun_visible` 本任务沿用现有实现，任务 4 再换。

- [ ] **Step 1: 写失败测试**（`ambient.rs`）。
  - `sunlit_faces_ignore_sky_level`：同一面向太阳的 PBR 面，天光 4 级与 15 级时亮度相差 < 0.02。
  - `without_shadows_deep_caves_stay_dark`：阴影关闭，天光 0 的面被太阳正对时，与背光时亮度相差 < 0.002。
  - `shaded_plants_match_shaded_ground`：正午，挡板阴影里的不受 PBR 光照的面与旁边阴影里的 PBR 地面亮度比在 0.6–1.6 之间，且都 > 0。
  - `unshaded_faces_take_shadows`：不受 PBR 光照的面在挡板阴影里比在阴影外暗。
  - `caves_keep_a_dim_blue_floor`：
    - 天光 0、方块光 0、背光的面，亮度 > 0.005，且 b > r；
    - 通过 `ShaderOptions` 把洞穴亮度改成 0（不推进 `DayTime`），之后亮度 < 0.002。
  - `beyond_the_shadows_sky_light_returns`：在最后一级级联以外的面，天光 0 时比天光 15 暗一半以上。
  - `lamps_dim_under_the_daytime_sky`：同一方块光 15，天光 15 白天的方块光项比天光 0 时弱。
- [ ] **Step 2: 运行，确认失败**：`cargo test -p voxel-render --test water_volume ambient -- --ignored`。
- [ ] **Step 3: 实现。**
  - `voxel.wesl`：
    - PBR 面：`pbr_input.diffuse_occlusion *= shares.ambient`，`specular_occlusion` 同样处理；`apply_pbr_lighting` 的结果交给 `illuminate_cell`；
    - 不受 PBR 光照的面：按 Global Constraints 的公式；
    - `view_z` 取视图空间深度。
  - `SkyLight`：`new()` 分配两个 `Vec4`；`follow` 的运行条件改为 `resource_changed::<DayTime>` 或 `resource_changed::<ShaderOptions>`，没有 `DayTime` 时白天份额写 1。
  - 粒子：`SurfaceTable::with_sky` 在头部加入 `CAVE_LIGHT`，WGSL 常量随 `sky_layout` 一起生成；顶点着色器按同一份额公式算，白天份额取已有的夜间系数。
  - `water_scatter`：内联旧公式 `tint × light × sky² + tint × LAMP_COLOR × lamp²`，行为不变。
- [ ] **Step 4: 修正依赖旧模型的已有 GPU 测试。**
  - 例如 `blends_only_water_in_front_of_visible_geometry` 里的 `independent sky and lamp light`，以及 `sky_light.rs`。
  - 期望值按新公式重新推导，并在注释里写出推导。不许只放宽容差。
- [ ] **Step 5: 运行，确认通过**：`cargo test -p voxel-render --test water_volume -- --ignored`；`cargo test --workspace`。
- [ ] **Step 6: 提交**（须经用户许可）：`feat(render): light ambient by sky light and sunlight by shadows`

---

### Task 3: 手持光源与方块光颜色

**Files:**
- Modify：
  - `crates/voxel-block/src/schema/block_data.rs`：`light_color`
  - `crates/voxel-block/src/{registry.rs, bake/mod.rs}`：`BlockDef.light_color`
  - `assets/content/data/horizon/block/{torch,lamp,furnace}.json`
  - `crates/voxel-render/src/material/mod.rs`：绑定 114
  - `crates/voxel-render/src/cell_light.wesl`、`assets/shaders/voxel.wesl`
- Create：
  - `crates/voxel-render/src/lighting/{mod.rs, held.rs}`
  - `crates/voxel-player/src/held_light.rs`
- Test：`voxel-block` 单元测试；`crates/voxel-render/tests/water_volume/held.rs`；`voxel-player` 单元测试

**Interfaces:**
- Produces：

  ```rust
  // voxel-block: BlockDataFile 新增 #[serde(default)] pub light_color: Option<[f32; 3]>；
  // BlockDef 新增 pub light_color: Option<Vec3>（#[builder(default)]）
  impl BlockRegistry {
      pub const DEFAULT_LIGHT_COLOR: Vec3 = Vec3::new(1.0, 0.73, 0.40);
      pub fn light_color(&self, id: BlockId) -> Vec3;   // the state's block's color, or the default
  }
  // voxel-render/src/lighting/held.rs
  #[derive(Clone, Copy, Debug, Default, PartialEq)] pub struct HandLight { pub level: f32, pub color: Vec3 }
  #[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
  pub struct HeldLight { pub origin: Vec3, pub main: HandLight, pub off: HandLight }
  #[derive(Clone, Resource)] pub(crate) struct HeldLightBuffer(pub(crate) Handle<ShaderBuffer>);   // binding 114
  impl HeldLightBuffer { pub(crate) fn follow(...) }   // in Last; rewrites the buffer when HeldLight changed
  // voxel-player/src/held_light.rs
  pub(crate) fn publish_held_light(...)   // PostUpdate after TransformSystems::Propagate; set_if_neq into HeldLight
  ```

  ```wgsl
  // cell_light.wesl
  fn held_lamp(position: vec3<f32>) -> vec4<f32>   // rgb = colored held light, a = combined level for quadrature
  ```

  - 着色器里的 `LAMP_COLOR` 保留，与 `DEFAULT_LIGHT_COLOR` 同值，注释互指。
  - `publish_held_light` 是单个系统，没有辅助函数链；按手查方块的逻辑写成闭包。

- [ ] **Step 1: 写失败测试。**
  - `voxel-block`：
    - `light_color_parses_and_defaults`：火把 JSON 的颜色读入为 `(1.0, 0.55, 0.25)`；没写的方块返回 `DEFAULT_LIGHT_COLOR`；
    - 写了 `light_color` 却没有 `light_emission` 时报错。
  - `voxel-player`：
    - `held_light_comes_from_placeable_light_blocks`：主手火把 → `level 14`，颜色为火把的；副手空 → `level 0`；镐 → 0；
    - `held_light_origin_follows_the_player_not_the_camera`：第一人称、第三人称时 `origin` 都等于玩家脚下加 `EYE_HEIGHT − 0.7`。
  - GPU（`held.rs`）：
    - 原点 3 格外的面明显变亮，偏火把的颜色；
    - 15 格外的面不变；
    - 两只手都不发光时与 `held_light = false` 逐像素一致。
- [ ] **Step 2: 运行，确认失败。**
- [ ] **Step 3: 实现。**
  - `publish_held_light`：用 `Inventory::hands`、`Items`、`Blocks` 找到每只手的物品对应的方块，取默认状态的 `emissions().level` 和 `light_color`；`origin` 取玩家的 `GlobalTransform`。
  - `voxel-render`：`HeldLightBuffer` 在 `VoxelMaterials::create` 时建立并绑定到 114。
  - 着色：`@if(VOXEL_HELD_LIGHT)`，按 spec 的公式与方块光叠加，结果同样过 `lamp_light` 的白天压弱。
- [ ] **Step 4: 运行，确认通过。**
- [ ] **Step 5: 提交**（须经用户许可）：`feat(render): light the surroundings of held light sources`

---

### Task 4: 软阴影

**Files:**
- Modify：
  - 根 `Cargo.toml`：bevy 加 `experimental_pbr_pcss`
  - `crates/voxel-render/src/options/{shadows.rs, mod.rs, post.rs}`
  - `assets/shaders/voxel_sun.wesl`
- Test：`options` 单元测试；`crates/voxel-render/tests/water_volume/soft_shadows.rs`

**Interfaces:**
- Produces：

  ```rust
  impl ShadowOptions {
      /// Bevy picks PCSS per light, so the size is set only when every world camera runs TAA.
      pub(crate) fn soft_size(self, anti_aliasing: AntiAliasing) -> Option<f32>;
      pub(crate) fn apply_sun(self, cascades: Mut<CascadeShadowConfig>, sun: Mut<DirectionalLight>, anti_aliasing: AntiAliasing);
  }
  // apply_changes: 每台世界摄像机的 ShadowFilteringMethod = soft_size(..).is_some() ? Temporal : Gaussian
  ```

  ```wgsl
  // voxel_sun.wesl
  fn sun_visible(point: vec3<f32>, normal: vec3<f32>, pixel: vec2<f32>) -> f32
      // picks the cascade, applies the normal and depth bias, blends adjacent cascades, one hardware
      // 2×2 comparison per cascade: mirrors particle_shadow, never the PCSS path
  ```

- [ ] **Step 1: 写失败测试。**
  - 单元测试 `soft_shadows_need_taa`：
    - 极高档：`soft_size == Some(3.0)`，摄像机为 `Temporal`；
    - 改成 MSAA 后：`None`，摄像机为 `Gaussian`；
    - TAA 但软阴影关：`None`，摄像机为 `Gaussian`。
  - GPU 测试 `larger_lights_widen_the_penumbra`：
    - 挡板离地 8 格，测阴影边缘从 10% 到 90% 的像素宽度，取 8 帧平均；
    - 尺寸 3 比尺寸 1 宽；关闭时最窄。
  - 已有的体积光、焦散、水面高光 GPU 测试不改期望，在开 PCSS 时也要通过。
- [ ] **Step 2: 运行，确认失败。**
- [ ] **Step 3: 实现。**
  - `sun_visible`：用 Bevy 的 `get_cascade_index`、`world_to_directional_light_local`、`sample_shadow_map_hardware`；偏移和级联混合照抄 `particle_surface.wesl` 的 `particle_cascade` 和 `particle_shadow`。阴影标志位未设时返回 1。
  - 如果小档总落在 Bevy 的 0.5 下限、看不出变化，调大三档初始值，写回 spec。
- [ ] **Step 4: 运行，确认通过**：全部 GPU 测试，以及 `cargo test --workspace`。
- [ ] **Step 5: 计时**：`spawn` 示例极高档，软阴影大 vs 关，记下差值；超过 1.2 ms 时停下来报告。
- [ ] **Step 6: 提交**（须经用户许可）：`feat(render): soften sun shadows with PCSS under TAA`

---

### Task 5: SSAO

**Files:**
- Create：
  - `crates/voxel-render/src/lighting/occlusion.rs`
  - `assets/shaders/{ssao.wesl, ssao_apply.wesl}`
- Modify：
  - `crates/voxel-render/src/pipeline/mod.rs`：`ShaderStage::Occlusion`
  - `crates/voxel-render/src/options/mod.rs`：`CameraOptions` 加 `Option<&ScreenSpaceOcclusion>`，`apply_changes` 插入或移除
  - `crates/voxel-render/src/water/transparency.rs`：焦散 pass 改为排在 `Occlusion` 之后
- Test：`occlusion.rs` 的 `mod tests`；`crates/voxel-render/tests/water_volume/occlusion.rs`

**Interfaces:**
- Produces：

  ```rust
  #[derive(Clone, Copy, Component, Debug, Eq, ExtractComponent, PartialEq)] #[extract_app(RenderApp)]
  pub struct ScreenSpaceOcclusion { pub iterations: u32, pub scale_milli: u32 }   // from Occlusion; scale in 1/1000
  pub(crate) struct OcclusionPipeline;   // register(render): RenderStartup init after MeshPipelineSystems; draw in ShaderStage::Occlusion
  #[derive(Clone, Copy, Eq, Hash, PartialEq)]
  struct OcclusionKey { samples: u32, temporal: bool, hdr: bool }   // temporal = Has<TemporalJitter>
  ```

  - `ShaderStage::Occlusion`：`.after(ShaderStage::DeferredDepth).before(main_transmissive_pass_3d)`，在 `MainPass` 里。
  - 两个 pass：
    - AO 写进纹理缓存里的 R8Unorm 全分辨率纹理；
    - 合成 pass 用 `FullscreenPass::mesh_view_defs`，混合为颜色 `src = Zero, dst = Src`，alpha 保持不变；
    - 合成 pass 画进 `get_color_attachment()`，管线键带 MSAA 采样数。
  - SSAO 的 uniform 带雾参数（雾量用 `voxel_fog.wesl` 的同一函数）。

- [ ] **Step 1: 确认公式。** 重读 Complementary `program/deferred1.glsl` 的 SSAO 函数，记下深度的单位和归一化。
- [ ] **Step 2: 写 CPU 模型测试**（`occlusion.rs` 的 `mod tests`，与 WESL 同一公式）。
  - `open_ground_is_not_occluded`：眼高 1.62 格，看 10 格外的平地，AO ≥ 0.97。
  - `corners_are_occluded`：直角墙角，AO ≤ 0.85。
  - 达不到时调整深度单位或归一化，直到两条都过；改动写回 spec。
- [ ] **Step 3: 写 GPU 失败测试**（`Msaa::Off` 和 `Msaa::Sample4` 两个视图，时间冻结）。
  - `corners_darken_and_open_ground_does_not`：直角墙角比空旷地面暗 0.05 以上；空旷地面与关闭时相差不超过 CPU 模型给出的余量。
  - `sky_and_near_pixels_stay`：天空像素、离眼睛 0.2 格的面，与关闭时逐像素一致。
  - `fog_hides_occlusion`：边界雾全盖住的墙角与关闭时一致。
  - `off_matches_baseline`：组件被移除后，与从未开启时逐像素一致。
- [ ] **Step 4: 运行，确认失败。**
- [ ] **Step 5: 实现。** 先把深度换成线性视图深度；噪声和模糊按 Global Constraints。
- [ ] **Step 6: 运行，确认通过**：全部 GPU 测试，以及 `cargo test --workspace`。
- [ ] **Step 7: 计时**：`spawn` 示例极高档，SSAO 高 vs 关；超过 1.0 ms 时停下来报告。
- [ ] **Step 8: 提交**（须经用户许可）：`feat(render): add screen-space ambient occlusion`

---

### Task 6: 彩色光体积（CPU 侧）

**Files:**
- Create：`crates/voxel-render/src/lighting/colored/mod.rs`、`crates/voxel-world/src/light_volume.rs`
- Modify：
  - `crates/voxel-world/src/lib.rs`：注册写入系统
  - `crates/voxel-render/src/options/mod.rs`：按选项插入或移除资源
- Test：`colored/mod.rs` 的 `mod tests`；`crates/voxel-world/tests/light_volume.rs`

**Interfaces:**
- Produces：

  ```rust
  /// Cells of the colored light volume around the eye and the chunks waiting for upload.
  /// Present only while colored light is on.
  #[derive(Resource, TypedBuilder)]
  pub struct ColoredLightVolume {
      extent: UVec3,                       // world x, y, z cells
      corner: IVec3,                       // window center: a chunk corner, in chunks
      codes: Arc<[u8]>,                    // per BlockId: 0 clear, 1 occluder, 2.. source
      palette: Arc<[Vec4]>,                // source colors × emission/15 × 1000
      #[builder(default)] pending: HashMap<IVec3, Arc<[u8]>>,
      #[builder(default)] reset: bool,
  }
  impl ColoredLightVolume {
      pub const SOURCE_SCALE: f32 = 1000.0;
      pub fn new(extent: UVec3, blocks: &BlockRegistry) -> Self;    // builds codes and palette, clamps at 254 sources with a warning
      pub fn codes(&self) -> &[u8];
      pub fn recenter(&mut self, eye: Vec3) -> Vec<IVec3>;          // chunks to fill; all of them, and reset, on a far jump
      pub fn contains(&self, chunk: IVec3) -> bool;
      pub fn write_chunk(&mut self, chunk: IVec3, cells: Arc<[u8]>); // 32³ codes in chunk storage order (x, z, y)
      pub(crate) fn drain(volume: Option<ResMut<Self>>, uploads: ResMut<ColoredLightUploads>);   // Last: replaces uploads every frame
  }
  /// The chunks one frame uploads, extracted to the render world.
  #[derive(Clone, Default, Resource, ExtractResource)] #[extract_app(RenderApp)]
  pub(crate) struct ColoredLightUploads { pub(crate) reset: bool, pub(crate) chunks: Vec<(IVec3, Arc<[u8]>)> }

  // voxel-world/src/light_volume.rs
  struct OccupancyWriter<'a> { codes: &'a [u8], volume: &'a mut ColoredLightVolume }
  impl OccupancyWriter<'_> { fn write(&mut self, pos: ChunkPos, chunk: &Chunk) }   // Uniform chunks fill at once
  ```

  - 窗口中心取 `CameraEnvironment` 世界摄像机离眼睛最近的区块角点；纵向截到 `ChunkPos::MIN_Y..MAX_Y`。
  - 远跳：窗口一次移动超过半个体积。

- [ ] **Step 1: 写失败测试。**
  - `codes_follow_the_registry`：空气为 0；石头为 1；火把为 ≥ 2；玻璃、水为 0。
  - `palette_clamps_extra_sources`：255 个发光状态时，第 255 个的编码与第 254 个相同。
  - `window_centers_on_the_nearest_chunk_corner`：眼睛在 (40, 70, −10) 时角点为 (1, 2, 0) 个区块。
  - `recenter_returns_new_slabs_only`：角点移动一个区块，128 档返回 1 × 2 × 4 个新区块，`reset` 为假。
  - `jumping_far_resets_the_volume`：角点跳 100 个区块，返回窗口里的全部区块，旧的待传数据被丢弃，`reset` 为真。
  - `drain_empties_the_pending_chunks`：`drain` 后上传资源里有这些区块，再 `drain` 一次为空。
  - `voxel-world` 集成测试 `chunks_in_range_are_written_once_and_on_edit`：
    - 区块生成后写入一次；
    - 编辑后再写入一次；
    - 范围外的区块不写入。
- [ ] **Step 2: 运行，确认失败。**
- [ ] **Step 3: 实现。**
  - `voxel-world` 的系统，在 `StreamingSet::Apply` 之后运行：
    - 先 `recenter`，对返回的区块从 `ChunkMap` 取数据写入；
    - 再对 `Changed<ChunkData>` 且在范围内的区块写入。
  - 选项切换时，资源随 `apply_changes` 插入或移除。
- [ ] **Step 4: 运行，确认通过。**
- [ ] **Step 5: 提交**（须经用户许可）：`feat(world): feed block occupancy to the colored light volume`

---

### Task 7: 彩色光扩散与着色（GPU 侧）

**Files:**
- Create：
  - `crates/voxel-render/src/lighting/colored/{volume.rs, flood.rs}`
  - `assets/shaders/colored_light_flood.wesl`
- Modify：
  - `crates/voxel-render/src/material/mod.rs`：绑定 115（`texture_3d`，`Option<Handle<Image>>`）、116（采样器）、117（体积参数存储缓冲区）
  - `crates/voxel-render/src/cell_light.wesl`
- Test：`crates/voxel-render/tests/water_volume/colored.rs`

**Interfaces:**
- Consumes：`ColoredLightVolume`、`ColoredLightUploads`（任务 6）。
- Produces：

  ```rust
  // material/mod.rs, in the voxel extension
  #[texture(115, dimension = "3d")] #[sampler(116)] #[builder(default)]
  pub light_volume: Option<Handle<Image>>,   // None while colored light is off: AsBindGroup binds the 3D fallback
  // lighting/colored/volume.rs
  pub(crate) struct ColoredLightImage;   // main world: creates image A (Rgba16Float, 3D, RENDER_WORLD,
                                         // TEXTURE_BINDING | STORAGE_BINDING | COPY_DST) when the volume appears and
                                         // sets or clears every voxel material's light_volume via get_mut
  // lighting/colored/flood.rs
  #[derive(Resource)] pub(crate) struct ColoredLightGpu { occupancy: Texture, b: Texture, palette: Buffer, .. }
  pub(crate) struct ColoredLightFlood;   // extract: insert or remove ColoredLightGpu with the volume;
                                         // RenderGraphSystems::Begin: uploads, reset clears, two dispatches
  ```

  ```wgsl
  fn block_light_color(position: vec3<f32>, normal: vec3<f32>) -> vec3<f32>   // LAMP_COLOR outside the volume
  ```

  - 纹理轴是世界 (x, z, y)：占据纹理、A、B 的尺寸都是 `(X, Z, Y)`，区块数据按原顺序整块 `write_texture`；着色器用 `world.xzy`。
  - 采样器为线性、重复寻址。
  - 体积参数：`{ extent: vec3, corner: vec3 }`，后者是窗口中心的世界坐标。
  - 扩散：
    - `reset` 时 `clear_texture` 清 A、B；然后把上传的区块写进占据纹理；
    - 派发 A→B、B→A 两次，8³ 工作组；读的一方绑成采样纹理，写的一方绑成只写存储纹理；
    - 每帧一次，在 `RenderGraphSystems::Begin`；那里没有 `RenderContext` 时自建命令编码器并提交。
  - 关闭时提取系统移除 `ColoredLightGpu`。

- [ ] **Step 1: 写失败测试**（直接写 `ColoredLightVolume`，绕过 `voxel-world`）。
  - `sources_tint_their_walls`：
    - 红、蓝两种测试颜色的光源，分别贴着两面墙；
    - 红光照到的墙 r > b + 0.1，蓝光照到的墙 b > r + 0.1。
  - `colors_reach_twelve_blocks`：离红光源 12 格、方块光等级仍 > 0 的墙 r > b + 0.05。
  - `colored_light_off_matches_warm_light`：关闭时与本任务之前逐像素一致。
  - `colors_survive_recentering`：中心移动一个区块，等若干帧后两面墙的颜色不变。
  - `removing_a_source_fades_its_color`：写入去掉光源的区块后，墙色回到暖色。
  - `colored_light_follows_the_option`：关 → 近 → 远 → 关，每步都不报错；场景里有一个用 `#[builder(default)]` 建的材质，一直正常绘制；最后与关闭时一致，渲染世界没有 `ColoredLightGpu`。
- [ ] **Step 2: 运行，确认失败。**
- [ ] **Step 3: 实现。**
  - 扩散规则按 spec；邻格超出窗口时当作 0。
  - 着色时开方后归一化亮度；淡出和阈值按 Global Constraints。
- [ ] **Step 4: 运行，确认通过**：全部 GPU 测试，以及 `cargo test --workspace`。
- [ ] **Step 5: 计时**：`spawn` 示例极高档，彩色光远 vs 关。超过 1.5 ms 时，按 spec"性能验收"的退路顺序试第 1 条，再测；仍超就停下来报告。
- [ ] **Step 6: 提交**（须经用户许可）：`feat(render): flood colored block light around the eye`

---

### Task 8: 校准、截图、帧时间、写回 spec

- [ ] **Step 1: 全量检查**：`cargo test --workspace`、`cargo test --workspace -- --ignored`、`pre-commit run --all-files`。
- [ ] **Step 2: 截图。**
  - `scenery` 示例，中、高、极高三档，正午、黄昏和夜里。
  - 机位：
    - 洞穴火把（已有）；
    - 森林地面（`shade`）；
    - 需要时加一个"洞顶缝隙"机位。
  - 对照本步之前的截图检查：
    - 洞顶缝隙的阳光与露天一样亮；
    - 洞穴深处是蓝灰微光，黄昏时深洞不被阳光照亮；
    - 树荫下的草不发黑；
    - 火把光带颜色，越远越淡回暖色；
    - SSAO 只在墙角和缝隙，没有大片发灰，中档看不出噪点图案；
    - 软阴影在接触处锐利，级联交界不明显。
  - 校准 `LAMP_DAYLIGHT_DIM`、`CAVE_LIGHT`、软阴影尺寸和光源颜色，写回 spec。
- [ ] **Step 3: 帧时间。**
  - `spawn` 示例的高、极高档，以及核显的低档（`WGPU_POWER_PREF=low`）。
  - 本步之前的提交在同一轮里先跑，作为基准。
  - 分别记下软阴影、SSAO、彩色光扩散的开销。
  - **不达标时停下来报告数据，不要自行削减档位内容。**
- [ ] **Step 4: 写回 spec**：截图观察、帧时间表、校准后的常量。
- [ ] **Step 5: 提交**（须经用户许可）：`docs(render): record lighting shots and timings`
