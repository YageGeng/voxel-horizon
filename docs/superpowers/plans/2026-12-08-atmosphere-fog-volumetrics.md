# 大气、雾与体积光 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在现有边界雾和高度霾之上，加入晨雾与夜雾、洞穴雾、雾中太阳光晕、半分辨率体积光（含水下光束），并为极高档加入渲染缩放；全部效果都能在光影设置的"大气"分页里配置。

**Architecture:**
- **解析雾**：仍在体素材质片元着色器的 `apply_fog` 里，按层特化（`VoxelFeatures.fog`）。参数来自主世界每帧合成的 `TerrainFog`，写进共享的 `FogBuffer`。
- **体积光**：新阶段 `ShaderStage::Composite` 里的两个全屏 pass，排在 TAA 之前：先在半分辨率下步进太阳级联阴影，再按深度上采样合成。0 号组绑定 Bevy 的网格视图组，与 Bevy 自带体积雾的做法相同。
- **渲染缩放**：世界摄像机渲染到离屏图像，再由一台呈现摄像机 `Camera2d` 放大、锐化，并在上面画 UI。

**Tech Stack:** Rust 2024，Bevy 0.20.1（`bevy::render`、`bevy::pbr`、`bevy::sprite_render` 的 `Material2d`、`bevy::anti_alias`），WESL。

**Spec:** `docs/superpowers/specs/2026-12-08-atmosphere-fog-volumetrics-design.md`

## Global Constraints

- **遵守 `AGENTS.md`：**
  - 非平凡逻辑写英文注释，每个新函数写函数级注释。
  - 超过 3 个字段的结构体用 `typed-builder`。
  - 克隆 `Arc` 字段写 `Arc::clone(&x)`。
  - 模块一旦有子文件，就改成 `name/mod.rs`。
  - 测试只放在 `tests/` 或 `#[cfg(test)] mod tests` 里。
  - tracing 宏写完整路径，加普通格式化参数。
  - 操作写成持有所需上下文的结构体上的方法。
  - 着色器一律是 `.wesl`。
- **提交：** 每个任务末尾的提交都要先取得用户明确许可，在 main 上提交，不开分支。提交前读 `.gitmessage` 按模板写，并跑 `pre-commit run --all-files`。
- **数值照抄 spec：**
  - 洞穴：
    - 洞穴程度 `min(saturate((sea_level − eye_y)/32), 1 − eye_sky)`，平滑半衰期 0.5 s；
    - 浓度 `cave × 0.9 × (1 − exp(−0.015 d))`；
    - `CAVE_FOG = (0.13, 0.13, 0.15)`。
  - 高度层：
    - `HeightLayer::HAZE = { 0.0012, 63, 48 }`；
    - `HeightLayer::mist(sea) = { 0.02, sea + 4, 10 }`。
  - 时间轴：
    - 晨雾关键帧 `(500,1) (2000,0) (11500,0) (13500,0.3) (22000,0.3) (23500,1)`；
    - 体积光正午调制 `(1 − y)² × 0.875 + 0.125`，`y` 为太阳方向的 y 分量截到 0..1。
  - 相位函数：光晕 `hg(cosθ, 0.75)`，初始强度 `SUN_GLOW = 0.05`；体积光 `hg(cosθ, 0.6)`。
  - 体积光：
    - 步数 `Low 8 / Medium 12 / High 16`；
    - 第 i 个采样点在 `t = (i + jitter)² / N²` 处；
    - 地平线增强 `1 + (1 − |dir.y|)²`。
  - 渲染缩放：0.5–1.0，步长 0.05；放大用 Catmull-Rom。
  - 档位预设以 spec 的"档位预设"表为准：高档体积光为 `Low`（8 步），极高档为 `High`（16 步）。雾浓度 0.5–2.0，步长 0.05。
- **兼容：**
  - `TerrainFog::default()` 的晨雾浓度、洞穴程度、`shafts` 都为 0。
  - 渲染插件**不**初始化 `FogSettings`，只由 `voxel-world` 插入。所以独立场景和 GPU 测试框架不运行 `FogBuffer::follow`，结果不变。
  - `VoxelFeatures::default()` 全开。
- **光晕与体积光互斥**：`FogLayers.sun_glow = atmosphere.sun_glow && light_shafts == Off`。
- **运行环境：** 窗口截图和实机测试在当前桌面上跑，这是用户的偏好，优先于 AGENTS.md 第 16 条。文档用简体中文，代码注释用英文。

## Review Focus

1. **运行中切换选项**：体积光"关→高→关"、渲染缩放"0.75→1→0.75"。期望：不 panic，不残留呈现摄像机或离屏图像，UI 始终可见，摄像机目标尺寸当帧正确。
   （任务 6 `scaling_round_trip_restores_targets`，任务 4 `shafts_follow_the_option`）
2. **缩放时改窗口大小**。期望：离屏图像按新尺寸重建；因为图像的逻辑尺寸等于窗口，光标拾取仍然对准。
   （任务 6 `frame_follows_target_size`）
3. **缩放时按 F4 切换视角，或离开游戏回到标题**。期望：新激活的摄像机画进离屏图像；任何时刻恰好一台摄像机带 `IsDefaultUiCamera`；回到标题后没有残留的呈现摄像机。
   （任务 6 `scaling_toggles_leave_one_ui_camera`）
4. **刚出水或刚入水**。期望：水下变体只在 `underwater` 时启用；`water_surface` 每次入水重新求，不沿用旧值。
   （任务 5 `water_surface_is_found_only_underwater`）
5. **MSAA 视图开体积光**：中档默认用 MSAA，玩家可以手动打开体积光。期望：正常出光束，不出验证错误。
   （任务 4 `shafts_light_only_the_beam` 的 MSAA 视图）

---

### Task 1: 大气选项、渲染缩放选项与设置页

**Files:**
- Create: `crates/voxel-render/src/options/atmosphere.rs`
- Modify:
  - `crates/voxel-render/src/options/{mod.rs, catalog.rs, profile.rs, post.rs}`
  - `crates/voxel-render/src/lib.rs`：导出
  - `crates/voxel-player/src/settings/shaders/present.rs`
  - `assets/content/assets/horizon/lang/{en_us,zh_cn}.json`
- Test:
  - 各文件的 `#[cfg(test)] mod tests`
  - `crates/voxel-player/tests/inventory_input/shader_settings.rs`

**Interfaces:**
- Produces:
  - `pub struct AtmosphereOptions { pub cave_fog: bool, pub morning_mist: bool, pub sun_glow: bool, pub light_shafts: ShaftQuality, pub fog_density: f32 }`
    - 派生 `TypedBuilder`、`Clone, Copy, Debug, PartialEq, Reflect`；
    - `Default` 取低档；
    - 常量 `FOG_DENSITY: RangeInclusive<f32> = 0.5..=2.0`。
  - `pub enum ShaftQuality { Off, Low, Medium, High }`
    - 实现 `Choices`；
    - `pub const fn steps(self) -> u32`，依次返回 0、8、12、16。
  - `ShaderOptions.atmosphere: AtmosphereOptions`
  - `PostOptions.render_scale: f32`，加常量 `PostOptions::RENDER_SCALE: RangeInclusive<f32> = 0.5..=1.0`
  - `ShaderOption::{CaveFog, MorningMist, SunGlow, LightShafts, FogDensity, RenderScale}`，`ALL: [Self; 16]`
  - `ShaderCategory::Atmosphere`

- [ ] **Step 1: 写失败测试。**

  `profile.rs`：

  ```rust
  /// The presets follow the spec's table for the atmosphere and render scale.
  #[test]
  fn presets_set_atmosphere_and_scale() {
      let low = ShaderProfile::Low.options();
      assert!(!low.atmosphere.cave_fog && !low.atmosphere.morning_mist && !low.atmosphere.sun_glow);
      assert_eq!(low.atmosphere.light_shafts, ShaftQuality::Off);
      let medium = ShaderProfile::Medium.options();
      assert!(medium.atmosphere.cave_fog && medium.atmosphere.morning_mist && medium.atmosphere.sun_glow);
      assert_eq!(medium.atmosphere.light_shafts, ShaftQuality::Off);
      assert_eq!(ShaderProfile::High.options().atmosphere.light_shafts, ShaftQuality::Low);
      assert_eq!(ShaderProfile::Ultra.options().atmosphere.light_shafts, ShaftQuality::High);
      for profile in ShaderProfile::ALL {
          let options = profile.options();
          assert_eq!(options.atmosphere.fog_density, 1.0);
          let scale = if profile == ShaderProfile::Ultra { 0.75 } else { 1.0 };
          assert_eq!(options.post.render_scale, scale, "{profile:?}");
      }
  }
  ```

  `catalog.rs`：扩充 `set_clamps_and_snaps`：
  - `FogDensity` 写 5.0 读回 2.0，写 0.33 读回 0.35；
  - `RenderScale` 写 0.1 读回 0.5；
  - `ShaderOption::LightShafts` 写 `Index(5)` 读回 `ShaftQuality::Low`。

  已有的 `every_option_round_trips` 自动覆盖新项。

  `shader_settings.rs`：
  - `tabs_switch_the_visible_rows` 改为：首个分页 3 行；"Post" 8 行；"Atmosphere" 5 行（`press(&mut app, "Atmosphere tab")`）。
  - 新增 `atmosphere_tab_cycles_light_shafts`：右键 `"LightShafts shader option"` 后，生效值从 `Low` 变为 `Off`。

- [ ] **Step 2: 运行，确认失败。**

  ```
  cargo test -p voxel-render --lib options
  cargo test -p voxel-player --test inventory_input shader_settings
  ```

  预期：编译失败，`atmosphere`、`ShaftQuality` 等未定义。

- [ ] **Step 3: 实现。**
  - **`options/atmosphere.rs`**：`AtmosphereOptions`、`ShaftQuality`。`ShaderOptions` 加字段，序列化名就是 `atmosphere`。
  - **`profile.rs`**：按 spec 表填写。`rich = self != Low` 控制三个雾层开关；体积光按档位取 `Off / Off / Low / High`；渲染缩放极高档 0.75。
  - **`catalog.rs`**：
    - 新项的 `domain`：`FogDensity` 和 `RenderScale` 为 `Range { step: 0.05 }`；`ShaderOption::LightShafts` 为 `Choices(4)`；三个开关为 `Flag`。
    - `get` 和 `set` 照现有写法。
    - `ALL` 的顺序：在 `TextureEmission` 之后依次插入 `CaveFog, MorningMist, SunGlow, LightShafts, FogDensity`，`RenderScale` 放在 `Saturation` 之后。
  - **`present.rs`**：
    - `ShaderCategory::ALL = [Lighting, Atmosphere, Post]`；
    - 新项的 `key`、`description`、`choice_keys`；
    - `ShaderOption::LightShafts` 的选项键为 `.off / .low / .medium / .high`；
    - `FogDensity` 和 `RenderScale` 用 `NumberFormat::Percent`。
  - **语言文件**：两份 json 各加 `settings.shader.category.atmosphere` 和每项的名称与 `.desc`。说明里写清成本，例如"体积光：阳光穿过树冠和地形缝隙的光束，按步数占用 GPU"。

- [ ] **Step 4: 运行，确认通过。** 运行 Step 2 的命令，再运行 `cargo test --workspace`。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`feat(render): add atmosphere and render scale shader options`

---

### Task 2: 雾状态：高度层、晨雾时间轴、洞穴程度、每帧写入

**Files:**
- Move: `crates/voxel-render/src/environment/fog.rs` → `environment/fog/mod.rs`
- Create:
  - `environment/fog/layers.rs`
  - `environment/fog/cave.rs`
- Modify:
  - `environment/{mod.rs, daytime.rs}`
  - `crates/voxel-render/src/lib.rs`：注册系统
  - `crates/voxel-world/src/{config.rs, eye.rs, lib.rs}`：`init_resource::<FogSettings>()` 放在 voxel-world 的插件里
- Test: 各文件的 `#[cfg(test)] mod tests`

**Interfaces:**
- Consumes：`ShaderOptions.atmosphere.{fog_density, cave_fog, light_shafts}`（任务 1）。
- Produces：

  ```rust
  pub struct HeightLayer { pub density: f32, pub floor: f32, pub height: f32 }
  impl HeightLayer { pub const HAZE: Self; pub fn mist(sea_level: f32) -> Self; pub fn scaled(self, factor: f32) -> Self }
  pub struct BorderFog { pub start: f32, pub end: f32 }          // Default: f32::MAX both
  #[derive(TypedBuilder)] pub struct TerrainFog { pub border: BorderFog, pub haze: HeightLayer, pub mist: HeightLayer, pub cave: f32, pub shafts: f32 }
  impl From<TerrainFog> for Vec<f32>   // order: border.start, border.end, haze.{density,floor,height}, mist.{density,floor,height}, cave, shafts
  #[derive(Resource, Default)] pub struct FogSettings { pub border: BorderFog, pub sea_level: Option<f32> }
  impl FogBuffer { pub(crate) fn follow(...) }                    // run_if FogBuffer and FogSettings exist; writes only on change
  impl DayTime { pub fn mist(self) -> f32; pub fn shaft_strength(self) -> f32 }
  CameraEnvironment { pub cave: f32, .. }                          // Default 0
  impl CameraEnvironment { pub fn cave_target(eye_y: f32, sea_level: Option<f32>, eye_sky: f32) -> f32 }
  impl From<&StreamingConfig> for BorderFog                        // replaces From<&StreamingConfig> for TerrainFog
  ```

- [ ] **Step 1: 写失败测试。**

  `daytime.rs`：

  ```rust
  /// Mist is full at sunrise, gone by mid-morning, light all night, and rises before dawn.
  #[test]
  fn mist_follows_its_keyframes() {
      for (ticks, mist) in [(0, 1.0), (1250, 0.5), (6000, 0.0), (18_000, 0.3), (22_750, 0.65), (23_999, 1.0), (24_000 + 250, 1.0)] {
          assert!((at(ticks).mist() - mist).abs() < 1e-3, "{ticks}: {}", at(ticks).mist());
      }
  }

  /// Shafts are weakest with the sun high and strongest low in the sky.
  #[test]
  fn shafts_weaken_toward_noon() {
      let noon = at(6000).shaft_strength();
      let low = at(12_000).shaft_strength();
      assert!(noon < 0.13 && noon >= 0.125, "{noon}");
      assert!(low > 0.6, "{low}");
  }
  ```

  `layers.rs`：
  - `terrain_fog_flattens_in_shader_order`：用 builder 构造一个各字段都不同的 `TerrainFog`，断言 `Vec<f32>` 的 10 个值依次正确。
  - `default_fog_has_no_mist_cave_or_shafts`：默认值的 `mist.density`、`cave`、`shafts` 都为 0；`haze == HeightLayer::HAZE`。

  `cave.rs`：

  ```rust
  /// Open sky, caves above sea level and sealess worlds stay clear; enclosed depth fills in.
  #[test]
  fn cave_target_needs_depth_and_no_sky() {
      let sea = Some(48.0);
      assert_eq!(CameraEnvironment::cave_target(70.0, sea, 1.0), 0.0);
      assert_eq!(CameraEnvironment::cave_target(60.0, sea, 0.0), 0.0);
      assert_eq!(CameraEnvironment::cave_target(40.0, sea, 0.0), 0.25);
      assert_eq!(CameraEnvironment::cave_target(10.0, sea, 0.0), 1.0);
      assert_eq!(CameraEnvironment::cave_target(10.0, sea, 0.5), 0.5);
      assert_eq!(CameraEnvironment::cave_target(10.0, None, 0.0), 0.0);
  }
  ```

  另加 `cave_eases_with_half_life`：
  - App 里有 `FogSettings { sea_level: Some(48.0) }`、手动推进的 `Time`；
  - 一台激活的摄像机在 y = 0、`eye_light.x = 0`；
  - 推进 0.5 s 后，`cave` 在 0.5 ± 0.02。

  `fog/mod.rs`：
  - `fog_buffer_combines_density_mist_and_cave`：
    - 设置：`FogSettings { sea_level: Some(48.0) }`；`DayTime { ticks: 0 }`；低档选项但 `fog_density = 2.0`；激活摄像机的 `cave = 0.5`。
    - 断言缓冲内容：`haze.density = 0.0024`，`mist = { 0.04, 52, 10 }`，`cave = 0.5`，`shafts = DayTime::shaft_strength()`。
    - 再跑一帧，输入不变时没有新的 `AssetEvent::Modified`。
  - `sealess_worlds_have_no_mist`：`sea_level = None` 时 `mist.density == 0`。
  - `fog_waits_for_settings`：
    - 有 `FogBuffer`、没有 `FogSettings` 时，`follow` 不运行，缓冲保持 `TerrainFog::default()`；
    - 两者都没有时 app 能正常跑帧，不 panic。

  `voxel-world/config.rs`：把现有的 `fade_border_follows_the_radius` 改为断言 `FogSettings.border` 随视距变化；`sea_level` 等于 `Generator` 配置的值；测试生成器没有海时为 `None`。

- [ ] **Step 2: 运行，确认失败。**

  ```
  cargo test -p voxel-render --lib environment
  cargo test -p voxel-world --lib config
  ```

- [ ] **Step 3: 实现。**
  - **`DayTime`**：
    - 新增 `MIST: Track`（关键帧照抄 Global Constraints）和 `mist()`；
    - `shaft_strength()` 返回 `(1 − y)² × 0.875 + 0.125`，其中 `y = (self.sky_rotation() * Vec3::Y).y.clamp(0.0, 1.0)`。
  - **`CameraEnvironment::follow_cave`**（`cave.rs`）：
    - 签名：`(time: Res<Time>, settings: Res<FogSettings>, mut cameras: Query<(&Camera, &GlobalTransform, &mut CameraEnvironment)>)`；
    - 对激活的摄像机用 `smooth_nudge`，衰减率 `ln 2 / 0.5`；
    - 运行条件 `resource_exists::<FogSettings>`；
    - 放进 PostUpdate 的 `RenderSet::Exposure`，排在 `EyeAdaptation::adapt` 之前。
  - **`FogBuffer::follow`**：
    - 签名：`(fog: Res<FogBuffer>, settings: Res<FogSettings>, time: Res<DayTime>, options: Option<Res<ShaderOptions>>, cameras: Query<(&Camera, &CameraEnvironment)>, buffers: ResMut<Assets<ShaderBuffer>>, last: Local<Option<TerrainFog>>)`；
    - 合成：
      - `d` = 雾浓度选项，没有选项时为 1；
      - `haze = HAZE.scaled(d)`；
      - 有海时 `mist = mist(sea).scaled(d × time.mist())`，否则密度为 0；
      - `cave` 取激活摄像机的值；
      - `shafts = time.shaft_strength()`；
    - 只在与 `last` 不同时写入；
    - 运行条件 `resource_exists::<FogBuffer>.and_then(resource_exists::<FogSettings>)`，排在 `follow_cave` 之后；
    - `cave` 取值处写一条 `ponytail:` 注释：全局共享，分屏时改为按视图。
  - **`voxel-world`**：
    - 插件里 `init_resource::<FogSettings>()`；
    - `StreamingConfig::fade_border` 改为在视距或 `Generator` 变化时写 `FogSettings`，`sea_level` 取 `generator.0.config().sea_level.map(|y| y as f32)`；
    - `eye.rs` 的读光条件改为 `o.post.eye_adaptation || o.atmosphere.cave_fog || o.atmosphere.light_shafts != ShaftQuality::Off`，并更新函数注释；
    - 确认 `update_eye` 排在 `RenderSet::Exposure` 之前。

- [ ] **Step 4: 运行，确认通过。** 运行 Step 2 的命令，再运行：

  ```
  cargo test --workspace
  cargo test -p voxel-render --test water_volume -- --ignored
  ```

  现有 GPU 测试应全部通过：着色器还没读新字段，缓冲多出的尾部不影响。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`feat(render): compose fog state from time of day, caves and options`

---

### Task 3: 雾层着色器与按层特化

**Files:**
- Create:
  - `crates/voxel-render/src/fog_layers.wesl`：不含绑定的公共库
  - `crates/voxel-render/tests/water_volume/fog.rs`
- Modify:
  - `assets/shaders/voxel_fog.wesl`、`assets/shaders/voxel.wesl`
  - `crates/voxel-render/src/material/mod.rs`：`VoxelFeatures.fog`、着色器定义
  - `crates/voxel-render/src/options/mod.rs`：`features()`
  - `crates/voxel-render/src/lib.rs`：`load_shader_library!(app, "fog_layers.wesl")`
  - `crates/voxel-render/tests/water_volume/main.rs`：声明 `mod fog`
- Test: `tests/water_volume/fog.rs`；`options/mod.rs` 的测试

**Interfaces:**
- Consumes：`TerrainFog` 的布局（任务 2）、`AtmosphereOptions`（任务 1）。
- Produces：
  - `pub struct FogLayers { pub cave: bool, pub mist: bool, pub sun_glow: bool }`，`VoxelFeatures.fog: FogLayers`，`Default` 全开。
  - 着色器定义：`VOXEL_CAVE_FOG`、`VOXEL_MIST`、`VOXEL_SUN_GLOW`，只加在 forward 片元着色器上。
  - WESL 库 `voxel_render::fog_layers`：
    - `struct HeightLayer`；
    - `struct TerrainFog`，字段顺序与任务 2 一致；
    - `fn layer_density(layer: HeightLayer, y: f32) -> f32`；
    - `fn height_optical_depth(layer: HeightLayer, eye: vec3<f32>, ray: vec3<f32>) -> f32`；
    - `fn hg(cos_theta: f32, g: f32) -> f32`。
  - `apply_fog(color: vec4<f32>, position: vec3<f32>, sky_light: f32, block_light: f32, exposure_scale: f32) -> vec4<f32>`

- [ ] **Step 1: 写失败测试。**

  `options/mod.rs`：`fog_layers_follow_presets`：
  - 低档 `features().fog` 三项全为 false；
  - 中档三项全为 true；
  - 高档 `cave` 和 `mist` 为 true，`sun_glow` 为 false，因为开着体积光。

  `tests/water_volume/fog.rs`，测试辅助：
  - `fn solid_environment(world: &mut World, linear: Vec3) -> EnvironmentMapLight`：1×1×6 的 `Rgba16Float` 立方体贴图，同时作为 diffuse 和 specular，`intensity` 为 1。
  - `fn write_fog(scene: &mut Scene, fog: TerrainFog)`：直接写 `FogBuffer`。框架里没有 `FogSettings`，写入不会被覆盖。

  每个测试先给干燥视图挂上环境贴图，然后放一面 unshaded、满天空光的墙：

  ```rust
  /// Mist hazes a level ray by its analytic optical depth, and vanishes when compiled out.
  #[test] #[ignore = "requires a graphics adapter; run with --ignored"]
  fn morning_mist_hazes_by_its_optical_depth() {
      // wall at distance 20, eye at y = 0; mist { density 0.05, floor 0, height 10 }, haze zero
      // expected = mix(wall, fog_rgb, 1 - exp(-0.05 * 20))
      // assert center pixel within 0.02 of expected; with features.fog.mist = false, equals the wall
  }

  /// Cave fog darkens distance toward CAVE_FOG and turns warm next to lamps, even in a view
  /// without an environment map.
  #[test] #[ignore = "requires a graphics adapter; run with --ignored"]
  fn cave_fog_darkens_distance_and_warms_near_lamps() {
      // cave = 1, walls at distance 30: lamp 0 and lamp 15 halves
      // lamp-0 half within 0.02 of mix(wall, CAVE_FOG, 0.9 * (1 - exp(-0.015 * 30)))
      // lamp-15 half: red / blue larger than the lamp-0 half
      // repeat with the environment map removed: the lamp-0 half still matches
  }

  /// Fog toward the sun is brighter than fog away from it; without the glow both match.
  #[test] #[ignore = "requires a graphics adapter; run with --ignored"]
  fn sun_glow_brightens_fog_toward_the_sun() {
      // haze density 0.05, wall at 20; sun facing the camera vs behind it
      // toward.length() > away.length() + 0.01; with features.fog.sun_glow = false, |toward - away| < 0.005
  }
  ```

- [ ] **Step 2: 运行，确认失败。**

  ```
  cargo test -p voxel-render --lib options
  cargo test -p voxel-render --test water_volume fog -- --ignored
  ```

- [ ] **Step 3: 实现。**
  - **`fog_layers.wesl`**：
    - `height_optical_depth` 就是现有 haze 的解析积分，包括近水平时取眼睛处的密度、平均密度封顶在底高处的密度；
    - `hg` 用标准形式 `(1 − g²) / (4π (1 + g² − 2g cosθ)^1.5)`。
  - **`voxel_fog.wesl`**：
    - 绑定 107 改为 `var<storage, read> fog: TerrainFog`，结构来自 `fog_layers`；
    - `inscatter(dir)` = `sky_color(dir).rgb`，开 `VOXEL_SUN_GLOW` 时再加 `sunlight(view.world_position) × view.exposure × hg(dot(dir, sun), 0.75) × SUN_GLOW`，`SUN_GLOW = 0.05`；
    - `apply_fog` 依次处理：
      1. 洞穴雾（`VOXEL_CAVE_FOG`），放在"没有环境贴图就返回"之前；
      2. 霾，晨雾（`VOXEL_MIST`）的光学厚度加进来，只算一次透过率；
      3. 边界雾；
    - 雾色乘 `sky_light²` 的规则不变；
    - `CAVE_GLOW` 先取 0.5，任务 7 校准。
  - **`voxel.wesl`**：调用处传入 `block_light` 和 `exposure_scale`。
  - **`material/mod.rs`**：
    - `FogLayers` 加进 `VoxelFeatures`，它已经属于管线键；
    - specialize 时按开关把三个定义加到 fragment 上，写法同 `VOXEL_EMISSION`。
  - **`ShaderOptions::features()`**：前两项从 `atmosphere` 取；`sun_glow` 按 Global Constraints 的互斥规则取。

- [ ] **Step 4: 运行，确认通过。**

  ```
  cargo test -p voxel-render --lib
  cargo test -p voxel-render --test water_volume -- --ignored
  ```

  全部通过，包括现有的 GPU 测试。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`feat(render): add cave fog, morning mist and sun glow layers`

---

### Task 4: 体积光（空气）

**Files:**
- Create:
  - `crates/voxel-render/src/pipeline/shafts/mod.rs`
  - `crates/voxel-render/src/pipeline/shafts/pipeline.rs`
  - `assets/shaders/light_shafts.wesl`
  - `assets/shaders/light_shafts_upsample.wesl`
  - `crates/voxel-render/tests/water_volume/shafts.rs`
- Modify:
  - `crates/voxel-render/src/pipeline/mod.rs`：`ShaderStage::Composite`，注册 `LightShaftsPlugin`
  - `crates/voxel-render/src/environment/fog/mod.rs`：`FogBuffer` 派生 `ExtractResource`，加上它的 `ExtractResourcePlugin`
  - `crates/voxel-render/src/options/mod.rs`：`apply_changes` 插入或移除 `LightShafts`
- Test: `tests/water_volume/shafts.rs`；`options/mod.rs` 的测试

**Interfaces:**
- Consumes：
  - `fog_layers` 的 `TerrainFog`、`layer_density`、`hg`（任务 3）；
  - `FogBuffer`（任务 2）；
  - Bevy 的 `MeshViewBindGroup`、`MeshPipelineViewLayouts` 和 `MeshPipelineViewLayoutKey`；
  - `bevy_pbr::render::shadows::fetch_directional_shadow`、`prepass_depth`、`voxel_sun::sunlight`。
- Produces：
  - `#[derive(Component, Clone, Copy, Debug, PartialEq, ExtractComponent)] pub struct LightShafts { pub steps: u32 }`
  - `ShaderStage::Composite`：`.in_set(Core3dSystems::EarlyPostProcess).before(bevy::anti_alias::taa::temporal_anti_alias)`
  - 每视图的 `ShaftsUniform`（`TypedBuilder` + `ShaderType`），字段为 `steps: u32, jitter: f32, water_surface: f32, sky: f32`。
  - 每视图组件 `ShaftsTarget`：半分辨率 `Rgba16Float` 纹理（RGB 为散射光，A 为视图深度）和 1 号组绑定组。参照 `WaterPixelEstimates` 的写法：只在尺寸变化时重建；`Remove<LightShafts>` 时清理。
  - 管线键：`(MeshPipelineViewLayoutKey, underwater: bool)`。`UNDERWATER` 分支的着色器在任务 5 填充，本任务只定义这个键。

- [ ] **Step 1: 写失败测试。**

  `options/mod.rs`：`shafts_follow_the_option`：
  - 高档摄像机有 `LightShafts { steps: 8 }`；
  - 改成 `Off` 后组件被移除；
  - 改成 `High` 后组件为 `steps: 16`；
  - 选项不变的帧不触碰组件。

  `tests/water_volume/shafts.rs`：

  ```rust
  /// Sunlight through a hole in a plate lights the fog in its beam and nowhere else, in single
  /// and multisampled views; with no LightShafts component the frame matches the baseline.
  #[test] #[ignore = "requires a graphics adapter; run with --ignored"]
  fn shafts_light_only_the_beam() {
      // views: Dry (Msaa::Off) and Perspective(Msaa::Sample4) kept dry
      // FogBuffer haze { density 0.05, floor 100, height 48 }, shafts 1.0;
      // sun with shadows lighting from the side (+x, slightly above), a plate at x = 3 with a
      // 1-block hole level with the view; black backdrop at z = -20
      // baseline: no LightShafts. With LightShafts { steps: 16 }:
      // a pixel on the beam's screen column brightens by > 0.03, a pixel in the plate's shadow
      // changes by < 0.005, and removing the component returns every pixel to the baseline.
  }
  ```

- [ ] **Step 2: 运行，确认失败。**

  ```
  cargo test -p voxel-render --lib options
  cargo test -p voxel-render --test water_volume shafts -- --ignored
  ```

- [ ] **Step 3: 实现。**
  - **管线和绑定**（以 `bevy_pbr/src/volumetric_fog/render.rs` 为模板）：
    - 0 号组 = 视图的 `MeshViewBindGroup`，布局按视图键从 `MeshPipelineViewLayouts` 取，着色器定义照模板设置（`MULTISAMPLED`、`DEPTH_PREPASS`、`ATMOSPHERE` 以及 `MAX_*` 等）。dynamic offset 也按模板传入。
    - 1 号组 = `FogBuffer`、`ShaftsUniform`；上采样 pass 另加半分辨率纹理和过滤采样器。
    - `ShaftsUniform` 在 prepare 阶段按视图生成：`jitter = fract(frame_count × 0.618034)`，`sky = CameraEnvironment.eye_light.x`。
  - **`light_shafts.wesl`（步进 pass）：**
    - 射线终点取 `prepass_depth(frag, 0)`；天空像素取最后一级级联的 `far_bound`；
    - 采样点 `t = (i + jitter)² / N²`；
    - 每一步累加 `T × density × dt × fetch_directional_shadow(0, p, n, view_z)`，其中 `density = layer_density(fog.haze, y) + layer_density(fog.mist, y)`，`T` 随浓度沿途累乘；
    - 超出最后一级级联的部分，按"可见"补一个远处采样，乘上 `sky`；
    - 输出 RGB = 累加值 × `sunlight` × `view.exposure` × `hg(cosθ, 0.6)` × `fog.shafts` × `(1 + (1 − |dir.y|)²)`，A = 视图深度。
  - **`light_shafts_upsample.wesl`（全分辨率合成）：**
    - 取 4 个半分辨率邻居，权重为 `exp(−|z_i − z| × k)`；
    - 以加法混合写进已解析的 `ViewTarget` 主纹理，只写颜色。
  - **`apply_changes`：**
    - 按 `options.atmosphere.light_shafts.steps()` 插入或移除 `LightShafts`，值相同就不写；
    - 组件出现或消失时记一条 `tracing::info!`。
  - **水的 `ponytail:` 注释：** 在射线终点处说明"水面不写深度，水下段按空气计；第 3 步做水面深度时修"。

- [ ] **Step 4: 运行，确认通过。** 运行 Step 2 的命令，再运行：

  ```
  cargo test -p voxel-render --test water_volume -- --ignored
  ```

  现有测试不带 `LightShafts`，应逐像素不变。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`feat(render): add half-resolution light shafts`

---

### Task 5: 水下光束

**Files:**
- Modify:
  - `crates/voxel-render/src/environment/mod.rs`：`CameraEnvironment.water_surface`，改用 `TypedBuilder`
  - `CameraEnvironment` 的所有字面量构造处：
    - `crates/voxel-render/src/environment/exposure.rs:143`
    - `crates/voxel-game/examples/bay/samples.rs:209`
    - `crates/voxel-render/tests/water_volume/main.rs`
    - 用 `rg "CameraEnvironment \{"` 找出其余处
  - `crates/voxel-world/src/eye.rs`
  - `assets/shaders/light_shafts.wesl`：`UNDERWATER` 分支
- Test：`eye.rs` 的测试；`tests/water_volume/shafts.rs`

**Interfaces:**
- Consumes：
  - 任务 4 的管线键 `underwater` 和 `ShaftsUniform.water_surface`；
  - `water_optics::{transmission, water_scatter}`。
- Produces：
  - `CameraEnvironment.water_surface: f32`：眼睛所在水柱的水面 y，只在 `underwater` 时有意义。
  - `CameraEnvironment` 有 4 个字段，改用 `TypedBuilder`：
    - `cave` 和 `water_surface` 用 `#[builder(default)]`；
    - `eye_light` 默认 `(1, 0)`；
    - `Default` 用 builder 实现。

- [ ] **Step 1: 写失败测试。**
  - `water_surface_is_found_only_underwater`：
    - 用 `voxel-world` 的测试世界，水柱占 y = 40..=49；
    - 眼睛在 y = 45.5 时，`water_surface == 50.0`；
    - 出水后再在 y = 42.5 入水，重新求出 50.0；
    - 把水柱改为 40..=46 后，再次入水得到 47.0，不沿用旧值。
  - GPU 测试 `underwater_beams_move_and_fade_with_depth`：
    - 水下视图，`LightShafts { steps: 16 }`，太阳斜上方；
    - 推进 `Time` 0.5 s 前后各读一帧，光束区域的像素差 > 0.01；
    - 眼睛在水面下 2 格看到的平均散射，比在 12 格处的亮 1.5 倍以上；`water_surface` 由测试直接写入摄像机。

- [ ] **Step 2: 运行，确认失败。**

- [ ] **Step 3: 实现。**
  - **`update_eye`**：
    - 在水中，并且眼睛所在格和上次不同时（`Local<EntityHashMap<IVec3>>`），从该格向上逐格找到第一个不是水的格，最多 16 格；
    - 取该格的底面 y 作为 `water_surface`；
    - 出水时清掉该摄像机的记录，下次入水一定重新求；
    - 注释说明源方块约 0.1 格的误差可以忽略。
  - **着色器 `UNDERWATER` 分支**：
    - 浓度和透过率改用水的光学参数（`transmission()`、`water_scatter` 的颜色）；
    - 每个采样点乘上阳光从水面到该点的透过率 `transmission((water_surface − y) / max(sun.y, 0.1))`；
    - 光线图案：把采样点沿太阳方向投到 `y = water_surface`，取两层随 `globals.time` 滚动的值噪声，相乘后用 smoothstep 收窄。

- [ ] **Step 4: 运行，确认通过。** 运行 GPU 套件和 `cargo test --workspace`，`bay` 示例要能编译。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`feat(render): add underwater light beams`

---

### Task 6: 渲染缩放

**Files:**
- Create:
  - `crates/voxel-render/src/pipeline/scale.rs`
  - `assets/shaders/render_scale.wesl`
  - `crates/voxel-render/tests/water_volume/scale.rs`
- Modify:
  - `crates/voxel-render/src/pipeline/mod.rs`：注册
  - `crates/voxel-render/src/options/post.rs`：`render_scale < 1` 时世界摄像机不挂 CAS
  - `crates/voxel-player/src/camera/mod.rs`、`spawn/mod.rs`：删掉 `IsDefaultUiCamera` 的插拔
- Test：`scale.rs` 的单元测试和 GPU 测试

**Interfaces:**
- Consumes：`PostOptions.render_scale`、`PostOptions.sharpening`（任务 1）。
- Produces：

  ```rust
  /// Present only while the world renders below native resolution.
  #[derive(Resource)] pub struct ScaledFrame { image: Handle<Image>, size: UVec2, present: Entity }
  impl ScaledFrame {
      pub(crate) fn follow(...);            // create, resize, remove; retarget world cameras; present camera CAS
      pub(crate) fn assign_ui_camera(...);  // the only writer of IsDefaultUiCamera in game
  }
  #[derive(Component)] pub(crate) struct ScaledTarget(RenderTarget);   // a world camera's own target while scaled
  #[derive(Asset, AsBindGroup, TypePath, Clone)] pub(crate) struct UpscaleMaterial { #[texture(0)] #[sampler(1)] frame: Handle<Image> }   // Material2d
  ```

- [ ] **Step 1: 写失败测试。**
  - `frame_size_rounds_up`：目标 3200×2000、缩放 0.75 时为 2400×1500；目标 1001×601、缩放 0.5 时为 501×301。
  - `scaled_target_keeps_logical_size`：窗口缩放因子 2、渲染缩放 0.75 时，图像目标的 `scale_factor == 1.5`，世界摄像机的逻辑视口尺寸等于窗口逻辑尺寸。
  - `scaling_round_trip_restores_targets`：
    - 0.75 → 1 → 0.75；
    - 每次切换后的同一帧，世界摄像机的 `physical_target_size()` 依次是缩小尺寸、原尺寸、缩小尺寸；
    - 缩放为 1 时 CAS 在世界摄像机上；缩放时 CAS 只在呈现摄像机上。
  - `scaling_toggles_leave_one_ui_camera`：
    - App 里有 `ShaderOptions`、两台世界摄像机（一台激活）、一个窗口；
    - 缩放期间切换激活的摄像机，并新生成一台世界摄像机；
    - 每帧恰好一个实体带 `IsDefaultUiCamera`：缩放时是呈现摄像机，否则是激活的世界摄像机；
    - 新生成的摄像机也被改到离屏目标；
    - 删掉所有世界摄像机后，`ScaledFrame` 和呈现摄像机都消失。
  - `frame_follows_target_size`：改变窗口物理尺寸后，`ScaledFrame.size` 跟着变，图像资源尺寸一致。
  - GPU 测试 `scaled_frame_presents_at_target_size`：
    - 图像目标 64×64，缩放 0.5；
    - 呈现输出为 64×64；
    - 中心像素与缩放为 1 时相差 < 0.05。

- [ ] **Step 2: 运行，确认失败。**

- [ ] **Step 3: 实现。**
  - **`ScaledFrame::follow`**：放在 PostUpdate，排在 `apply_changes` 之后、`bevy::camera::CameraUpdateSystems` 之前。
    - **缩放小于 1 且有世界摄像机时：**
      - 建离屏图像：`TextureFormat::bevy_default()`，用途 `RENDER_ATTACHMENT | TEXTURE_BINDING`，尺寸为原目标物理尺寸 × 缩放并向上取整；
      - 把每台世界摄像机的 `RenderTarget` 存进 `ScaledTarget`，换成 `ImageRenderTarget { handle, scale_factor: 原缩放因子 × render_scale }`，并对其 `Projection` 调 `set_changed()`；`Added<CameraEnvironment>` 的新摄像机同样处理；
      - 生成呈现摄像机：`Camera2d`、`order` 为世界摄像机最大值加 1、`Msaa::Off`、`Tonemapping::None`、`DebandDither::Disabled`、`DespawnOnExit(GameState::InGame)`；CAS 按 `sharpening` 挂上，为 0 时不挂；
      - 再生成一个铺满目标的 `Mesh2d` 矩形，挂 `MeshMaterial2d<UpscaleMaterial>`；
      - 原目标尺寸变了就重建图像，并更新矩形大小。
    - **缩放等于 1，或没有世界摄像机时：** 恢复各摄像机的 `ScaledTarget` 并 `set_changed()` 它的 `Projection`，删掉呈现实体，移除资源。
    - 状态变化时记一条 `tracing::info!`。
  - **`assign_ui_camera`**：游戏里唯一写 `IsDefaultUiCamera` 的地方。
    - `voxel-player` 里切换视角和生成摄像机时插拔它的代码删除；
    - 改由本系统在 `Added<CameraEnvironment>`、`Changed<Camera>` 或 `ScaledFrame` 变化时重新指定。
  - **CAS**：`PostOptions::apply` 在 `render_scale < 1` 时不给世界摄像机挂 CAS。
  - **`render_scale.wesl`**：Catmull-Rom 双三次插值，用 9 次双线性采样实现。

- [ ] **Step 4: 运行，确认通过。**

  ```
  cargo test --workspace
  cargo test -p voxel-render --test water_volume -- --ignored
  ```

  然后实机检查：按 F4 切换视角、改窗口大小、敲石拾取，以及回到标题界面，确认 UI 一直可见、拾取对准、没有残留画面。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`feat(render): add render scale with a present camera`

---

### Task 7: 校准、截图、帧时间、写回 spec

**Files:**
- Modify：
  - 校准涉及的常量：`SUN_GLOW`、`CAVE_GLOW`、`HeightLayer::mist`、体积光的整体强度；
  - `crates/voxel-game/examples/scenery/main.rs`：需要时加水下机位和洞穴火把机位；
  - spec 的"初始参数"表和"性能验收"表。

- [ ] **Step 1: 全量检查。**

  ```
  cargo test --workspace
  cargo test --workspace -- --ignored
  pre-commit run --all-files
  ```

- [ ] **Step 2: 截图。**
  - 命令：`cargo run --release -p voxel-game --example scenery -- <out>/<tick> <tier> <tick>`
  - 档位：`medium`（看光晕）、`high`、`ultra`。
  - 时间：tick `23800`（黎明）、`500`（日出后）、`6000`（正午）、`12500`（黄昏）、`18000`（夜里）。
  - 与本步之前的截图（提交 `4bc7dbb`）对比，检查：
    - 黎明和日出后，低处有雾，高处清楚；正午没有晨雾；
    - 中档逆光的雾发亮、不过曝，背光不亮，夜里没有光晕；
    - 体积光是成束的，不是整屏均匀的白霾。这是之前那次尝试的失败模式，必须看截图确认；
    - 洞穴机位远处沉进暗雾，火把附近偏暖；
    - 水下光束随深度变弱，并且会晃动；
    - 极高档 0.75 缩放时，UI 清晰，画面没有明显变糊。
  - 校准了哪个常量，就把最终值写回 spec 的"初始参数"表。

- [ ] **Step 3: 帧时间。** 测量方法与第 0+1 步相同：`spawn` 示例里 `comparison/` 的 `RenderDiagnosticsPlugin`，每个机位取最后 120 帧的中位数。
  - 独显 4060 Laptop、3200×2000：
    - 高档 ≤ 16.7 ms；
    - 极高档目标约 12 ms，必须 ≤ 16.7 ms；
    - 单独记下体积光 pass 和放大 pass 的耗时。
  - 核显（`WGPU_POWER_PREF=low`，从日志确认跑在 Intel 上）：低档不超过基线约 100 ms，误差 ±2 ms。
  - **不达标时停下来报告数据，不要自行削减档位内容。**

- [ ] **Step 4: 写回 spec**：截图观察、帧时间表、校准后的常量。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`docs(render): record atmosphere shots and timings`
