# 关闭光影（经典渲染）实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 光影设置加一个总开关，关闭后体素地形、水、粒子、天空和雾都按原版方式渲染，并关掉所有光影效果。

**Architecture:** `ShaderOptions` 增加 `classic` 标志。`ShaderSettings.enabled` 为假时，游戏渲染用 `ShaderOptions::classic()`。材质特化据此加 `VOXEL_CLASSIC`，体素着色器走 `classic.wesl` 的原版光照、雾和水；摄像机去掉大气组件和后处理，挂上新的 `ClassicSky` 全屏天空 pass；太阳不投阴影。粒子通过一个新的粒子属性得知经典模式。

**Tech Stack:** Rust、Bevy 0.20.1、WESL、bevy_hanabi 0.20、Python texgen。

**Spec:** `docs/superpowers/specs/2026-12-10-classic-mode-design.md`

## Global Constraints

- 遵守 `AGENTS.md`：
  - 新增和修改的代码都要写英文注释，每个新函数都有函数级注释；
  - 超过 3 个字段的结构体用 `typed-builder`；
  - 测试只放在 `tests/` 或 `#[cfg(test)] mod tests`；
  - tracing 宏写全路径；
  - 着色器一律用 `.wesl`。
- 新增和修改的着色器都放在 `assets/shaders/` 或 `crates/voxel-render/src/*.wesl`（库）。
- 贴图只能由 `tools/texgen` 生成，改完跑 `ruff check tools/texgen`。
- 光照等级的亮度曲线：`curve(l) = l / (4 − 3l)`，l = 等级 / 15。
- 方块光颜色：`(b, b·((b·0.6 + 0.4)·0.6 + 0.4), b·(b²·0.6 + 0.4))`。
- 天空光颜色：`(0.95·s, 0.97·s, s)`，s = `curve(天空等级) × 日光系数`。
- 光照图 = clamp(天空光 + 方块光, 0.05, 1)，再从 sRGB 转线性。
- 面朝向系数：顶 1.0、底 0.5、南北（±Z）0.8、东西（±X）0.6。
- 温带天空：天顶 sRGB (0.47, 0.65, 1.0)，地平线 sRGB (0.75, 0.85, 1.0)。
- 日出日落光带：sRGB (1.0, 0.55, 0.25)。
- 地面雾：从 0.9 × `border_end` 到 `border_end` 线性变成雾色。
- 水下雾：0 到 16 格线性变成水雾色。水雾色 sRGB (0.05, 0.15, 0.45) × 日光系数 × 眼睛处天空光。
- 经典模式下水面不透明度固定 0.7。
- 不要提交（`git commit`），由用户在最后决定。

## Review Focus

1. 关 → 开之后，大气、环境贴图、阴影、TAA、色调映射全部回到预设值，不能残留经典组件，画面也不能变黑。由 Task 7 的往返 GPU 测试锁定。
2. 关闭光影时，`settings.toml` 里保存的 `options` 必须仍是预设或自定义的值，不能被写成经典选项。由 Task 2 的 `classic_mode_keeps_saved_options` 测试锁定。
3. 白天关闭光影时，太阳的阴影必须一直关着，不能被日夜系统重新打开。由 Task 3 的 `daytime_keeps_classic_sun_unshadowed` 测试锁定。
4. 在水下关闭光影时，用水下雾，不能出现空气里的地平线雾。由 Task 4 的 `classic_underwater_fog_is_blue` GPU 测试锁定。
5. 经典模式没有大气，天空像素必须由 `ClassicSky` 画出，不能出现透明或黑色的清屏色。由 Task 5 的 `classic_sky_fills_background` GPU 测试锁定。

---

### Task 1: `ShaderOptions` 的经典标志与 `VOXEL_CLASSIC`

**Files:**
- Modify: `crates/voxel-render/src/options/mod.rs`（`ShaderOptions` 字段、`classic()`、`features()`、测试）
- Modify: `crates/voxel-render/src/material/mod.rs`（`VoxelFeatures.classic`、`apply_features` 加定义）

**Interfaces:**
- Produces:
  - `ShaderOptions.classic: bool`：`#[builder(default)]`，`#[reflect(default)]`，缺省为 `false`；
  - `ShaderOptions::classic() -> ShaderOptions`；
  - `VoxelFeatures.classic: bool`，对应着色器定义 `"VOXEL_CLASSIC"`。

- [ ] **Step 1: 写失败的测试**（`options/mod.rs` 的 `mod tests`）

```rust
/// Classic options turn every effect off and compile only the classic shader path.
#[test]
fn classic_options_turn_every_effect_off() {
    let options = ShaderOptions::classic();
    assert!(options.classic);
    let features = options.features();
    assert!(features.classic);
    assert!(!features.emission && !features.ambient && !features.held_light);
    assert!(!features.colored_light && !features.exposure);
    assert_eq!(features.fog, FogLayers::default());
    assert_eq!(features.water, WaterFeatures::default());
    assert_eq!(options.post.anti_aliasing, AntiAliasing::Off);
    assert!((options.post.render_scale - 1.0).abs() < 1e-6);
    assert_eq!(options.lighting.occlusion, Occlusion::Off);
    assert_eq!(options.atmosphere.light_shafts, ShaftQuality::Off);
    assert!(ShaderProfile::ALL.iter().all(|p| !p.options().classic));
}
```

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-render --lib classic_options`
Expected: FAIL，提示没有字段 `classic`。

- [ ] **Step 3: 实现**
  - `ShaderOptions::classic()`：以 `ShaderProfile::Low.options()` 为底，设 `classic = true`，关掉低档还开着的东西：
    - `post`：泛光 0、锐化 0、曝光适应关、渲染缩放 1.0；
    - `lighting`：`emission`、`ambient`、`held_light` 都为 false，`occlusion` Off，`colored_light` Off；
    - `atmosphere`：三个雾层关，体积光 Off；
    - `water`：`detail` false，`caustics` false，`reflections` Sky。
  - `features()`：`classic` 为真时，返回只有 `classic: true` 的 `VoxelFeatures`，其余字段都是 `Default`。
  - `VoxelFeatures` 增加 `classic: bool`，在 `apply_features` 的定义表里加上 `(features.classic, "VOXEL_CLASSIC")`。
  - `ShaderOptions::profile()` 和 `repair()` 不变：`ShaderOption::ALL` 里没有 `classic`。

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test -p voxel-render --lib options`
Expected: PASS。

---

### Task 2: 设置开关与保存

**Files:**
- Modify: `crates/voxel-player/src/settings/shaders/mod.rs`（`ShaderSettings.enabled`、`rendered()`、测试）
- Modify: `crates/voxel-player/src/settings/controls.rs`（`SettingControl::Shaders` 开关，仿照 `Vsync`）
- Modify: `crates/voxel-player/src/settings/shaders/panel.rs`（顶部加开关；关闭时选项行变暗、点击无效）
- Modify: `crates/voxel-game/src/settings.rs`（`apply_shaders` 用 `rendered()`；测试）
- Modify: `assets/content/assets/horizon/lang/{en_us,zh_cn}.json`
- Test: `crates/voxel-player/tests/inventory_input/shader_settings.rs`

**Interfaces:**
- Consumes：Task 1 的 `ShaderOptions::classic()`。
- Produces：
  - `ShaderSettings.enabled: bool`，手写 `Default`，缺省为 `true`；
  - `ShaderSettings::rendered(&self, auto: ShaderProfile) -> ShaderOptions`：`enabled` 时返回 `effective(auto)`，否则返回 `ShaderOptions::classic()`；
  - `SettingControl::Shaders`。

- [ ] **Step 1: 写失败的测试**

`voxel-player/src/settings/shaders/mod.rs` 的 `mod tests`：

```rust
/// Turning shaders off renders classic and keeps the preset and edits for later.
#[test]
fn disabling_shaders_renders_classic_and_keeps_edits() {
    let mut settings = on(ShaderPreset::High);
    settings.edit(ShaderProfile::High, ShaderOption::Bloom, OptionValue::Number(1.0));
    settings.enabled = false;
    assert_eq!(settings.rendered(ShaderProfile::High), ShaderOptions::classic());
    assert!(settings.custom);
    assert!((settings.effective(ShaderProfile::High).post.bloom - 1.0).abs() < 1e-6);
    settings.enabled = true;
    assert!((settings.rendered(ShaderProfile::High).post.bloom - 1.0).abs() < 1e-6);
    assert!(ShaderSettings::default().enabled);
}
```

`voxel-game/src/settings.rs` 的 `mod tests`：

```rust
/// With shaders off, the classic options render while the saved options stay the preset's.
#[test]
fn classic_mode_keeps_saved_options() {
    let mut world = World::new();
    let mut settings = GameSettings::default();
    settings.shaders.enabled = false;
    world.insert_resource(settings);
    world.insert_resource(AutoProfile(ShaderProfile::Low));
    world.insert_resource(ShaderProfile::High.options());
    world.run_system_once(SavedSettings::apply_shaders).unwrap();
    assert_eq!(world.resource::<ShaderOptions>(), &ShaderOptions::classic());
    assert_eq!(
        world.resource::<GameSettings>().shaders.options,
        ShaderProfile::Low.options()
    );
}
```

`tests/inventory_input/shader_settings.rs`：新增 `shaders_toggle_switches_to_classic_and_back`。

- 打开光影子页，点 `"Shaders shader toggle"`。
- 断言 `GameSettings.shaders.enabled == false`，`ShaderOptions.classic == true`。
- 再点一次，断言恢复到预设。
- 关闭时点任一选项行（如 `"AntiAliasing shader option"`），断言选项不变。

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-player disabling_shaders && cargo test -p voxel-game classic_mode_keeps && cargo test -p voxel-player --test inventory_input shaders_toggle`
Expected: FAIL（没有 `enabled`、`rendered`、开关）。

- [ ] **Step 3: 实现**
  - **`ShaderSettings`**：新增 `enabled`；手写 `impl Default`，`enabled: true`，其余与现在的默认相同；新增 `rendered()`。
  - **`apply_shaders`**：继续把 `effective` 写回 `settings.shaders.options`；渲染资源用 `options.set_if_neq(settings.shaders.rendered(auto.0))`。
  - **`SettingControl::Shaders`**：一个开关，行为与 `Vsync` 相同。
    - 放在视频分区里 `ShaderPreset` 的前面，也放进光影子页的 `header` 里预设框的左边。
    - 实体名是 `"Shaders shader toggle"`，翻译键是 `settings.shader.enabled`。
  - **光影子页**：
    - `enabled` 为假时，`sync` 把选项行、分页按钮、预设框和重置按钮的文字设为暗色（用现有的暗色主题常量）；
    - `click` 和 `slide` 在 `enabled` 为假时直接返回。
  - **语言文件**：
    - `settings.shader.enabled`：en `Shaders`，zh `光影`；
    - `settings.shader.enabled.desc`：en `Off renders like the classic game: no shadows, sky effects, reflections or post-processing.`，zh `关闭后像原版一样渲染：没有阴影、天空效果、反射和后处理。`

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test -p voxel-player && cargo test -p voxel-game`
Expected: PASS。

---

### Task 3: 经典模式的摄像机与太阳

**Files:**
- Create: `crates/voxel-render/src/classic/mod.rs`（`ClassicPlugin`、`ClassicView`、`ClassicView::apply`）
- Modify: `crates/voxel-render/src/lib.rs`（注册 `ClassicPlugin`，导出 `ClassicView`）
- Modify: `crates/voxel-render/src/options/mod.rs`（`apply_changes` 调用 `ClassicView::apply`）
- Modify: `crates/voxel-render/src/options/shadows.rs`（`apply_sun` 在经典时关阴影）
- Modify: `crates/voxel-render/src/environment/daytime.rs`（`DayTime::light` 尊重经典）
- Modify: `crates/voxel-render/src/environment/mod.rs`（`CameraEnvironment::bundle` 拆出 `sky_bundle()`，供恢复时复用）

**Interfaces:**
- Consumes：Task 1 的 `ShaderOptions.classic`。
- Produces：
  - `#[derive(Component)] pub struct ClassicView;`：标记经典模式的世界摄像机，Task 5 的天空 pass 按它挑选视图。
  - `ClassicView::apply(classic: bool, camera: Entity, current: bool, commands: &mut Commands)`。
  - `CameraEnvironment::sky_bundle() -> impl Bundle`：`AtmosphereSettings::default()` 加 `AtmosphereEnvironmentMapLight::default()`。

- [ ] **Step 1: 写失败的测试**（`options/mod.rs` 的 `mod tests`；`daytime.rs` 的 `mod tests`）

```rust
/// Classic cameras lose the atmosphere and tone mapping, and get both back with shaders on.
#[test]
fn classic_cameras_drop_the_sky_and_restore_it() {
    let mut app = options_app(Some(ShaderOptions::classic()));
    let camera = spawn_camera(&mut app);
    app.world_mut().entity_mut(camera).insert(CameraEnvironment::sky_bundle());
    app.update();
    let entity = app.world().entity(camera);
    assert!(entity.contains::<ClassicView>());
    assert!(!entity.contains::<AtmosphereSettings>());
    assert!(!entity.contains::<AtmosphereEnvironmentMapLight>());
    assert_eq!(entity.get::<Tonemapping>(), Some(&Tonemapping::None));
    *app.world_mut().resource_mut::<ShaderOptions>() = ShaderProfile::High.options();
    app.update();
    let entity = app.world().entity(camera);
    assert!(!entity.contains::<ClassicView>());
    assert!(entity.contains::<AtmosphereSettings>());
    assert!(entity.contains::<AtmosphereEnvironmentMapLight>());
    assert_eq!(entity.get::<Tonemapping>(), Some(&Tonemapping::AcesFitted));
}

/// The classic sun casts no shadows, whatever the options were before.
#[test]
fn classic_suns_cast_no_shadows() {
    let mut app = options_app(Some(ShaderOptions::classic()));
    let sun = app.world_mut().spawn(DirectionalLight { shadow_maps_enabled: true, ..default() }).id();
    app.update();
    assert!(!app.world().get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
}
```

`daytime.rs` 的 `daytime_keeps_classic_sun_unshadowed`：
- 在有 `ShaderOptions::classic()` 资源的 App 里，把 `DayTime` 设为正午（tick 6000），运行 `DayTime::light`。
- 断言太阳 `shadow_maps_enabled == false`。
- 换成 `ShaderProfile::Low.options()` 再运行，断言为 `true`。

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-render --lib classic`
Expected: FAIL。

- [ ] **Step 3: 实现**
  - **`ClassicView::apply`**：`classic` 与 `current`（摄像机上有没有 `ClassicView`）不同时才动手。
    - 进入经典：插入 `ClassicView`，`Tonemapping::None`，`DebandDither::Disabled`；移除 `AtmosphereSettings`、`AtmosphereEnvironmentMapLight`。
    - 离开经典：移除 `ClassicView`；插入 `CameraEnvironment::sky_bundle()`，`DebandDither::Enabled`。
    - 色调映射由随后的 `options.post.apply` 按 `tone_mapper` 写回，所以 `post.apply` 要放在 `ClassicView::apply` 之后，并且经典时跳过色调映射这一步。
    - 切换时写一条 `tracing::info!`。
  - **`apply_changes`**：
    - 摄像机查询加上 `Has<ClassicView>`，每台世界摄像机先调 `ClassicView::apply`；
    - 太阳在 `options.classic` 时设 `shadow_maps_enabled = false`，否则不动它，留给 `DayTime::light`。
  - **`DayTime::light`**：加 `Option<Res<ShaderOptions>>` 参数。经典模式下目标值是 `false`，否则是 `up`。运行条件加上 `resource_changed::<ShaderOptions>`。
  - **`CameraEnvironment::bundle`**：改为调用 `sky_bundle()`。

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test -p voxel-render --lib`
Expected: PASS。

---

### Task 4: `classic.wesl` 与体素经典分支（地形、水、雾）

**Files:**
- Create: `crates/voxel-render/src/classic.wesl`（库，在 `lib.rs` 用 `load_shader_library!` 注册）
- Modify: `crates/voxel-render/src/environment/daylight.rs`（`SkyLight` 第二个 `vec4` 的 z 写入 `DayTime::sky_factor()`）
- Modify: `crates/voxel-render/src/environment/daytime.rs`（`pub fn sky_factor(self) -> f32 { Self::SKY_LIGHT.sample(self.ticks) }`）
- Modify: `crates/voxel-render/src/water_optics.wesl`（`SkyLight` 的 `_pad.x` 改名为 `sky_factor`）
- Modify: `crates/voxel-render/src/environment/fog/layers.rs`、`fog/mod.rs`、`fog_layers.wesl`（`TerrainFog.underwater: f32`，取活动世界摄像机的 `CameraEnvironment.underwater`）
- Modify: `assets/shaders/voxel.wesl`（`VOXEL_CLASSIC` 分支）
- Test: `crates/voxel-render/tests/water_volume/classic.rs`（在 `main.rs` 里 `mod classic;`）

**Interfaces:**
- `classic.wesl` 导出：
  - `fn curve(level: f32) -> f32`：level 为 0..1；
  - `fn lightmap(sky: f32, block: f32, sky_factor: f32) -> vec3<f32>`：线性光；
  - `fn face_shade(normal: vec3<f32>) -> f32`：按 |分量|² 加权混合；
  - `fn sky_color(dir: vec3<f32>, to_sun: vec3<f32>) -> vec3<f32>`：线性光；
  - `fn classic_fog(color: vec3<f32>, ray: vec3<f32>, to_sun: vec3<f32>, fog: TerrainFog, sky_factor: f32, eye_sky: f32) -> vec3<f32>`。
- 天空亮度 `brightness = clamp(to_sun.y · 2 + 0.5, 0, 1)`，即原版的天空亮度；天顶色和地平线色都乘以它，夜里留 0.02 的底色。
- 光带强度：`smoothstep(0.35, 0.0, abs(to_sun.y)) · max(dot(normalize(dir.xz), normalize(to_sun.xz)), 0)²`，只作用在 `dir.y < 0.3` 的方向，按 `1 − dir.y / 0.3` 淡出。

- [ ] **Step 1: 写失败的 GPU 测试**（`tests/water_volume/classic.rs`，仿照 `ambient.rs` 的 `Scene::ambient` 和 `quadrant`）

```rust
/// At noon in classic mode, faces of one light level shade 1 : 0.8 : 0.6 : 0.5 by facing.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_faces_shade_by_facing() { /* top, south, east and bottom faces of one white cube; ratios within 0.03 */ }

/// Full sky light is much brighter than none, and block light alone is warm (R > G > B).
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_light_levels_and_warm_block_light() { /* quadrants sky 15 / sky 0 / sky 0 + lamp 15; ratio > 8, R > G > B */ }

/// Terrain at the border end takes the horizon color, nearer terrain keeps its own.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_fog_fades_into_the_horizon() { /* border_end = 4 via write_fog; far wall ≈ horizon within 0.05, near wall differs by > 0.2 */ }

/// Water in classic mode is a 0.7-opaque tinted texture with no reflection.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_water_is_translucent_without_reflection() { /* bed visible: bed changes shift the pixel by ≈ 0.3 of the change; grazing view equals top view within 0.05 */ }

/// Under water, classic fog turns distant terrain blue and uses no horizon color.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_underwater_fog_is_blue() { /* submerge(true); wall at 20 blocks: B > R and B > G, and differs from the dry horizon */ }
```

每个场景先调用 `scene.compile(|f| f.classic = true)`，再把摄像机设为 `Tonemapping::None`；断言里的数值照抄上面注释。

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-render --test water_volume classic -- --ignored --test-threads=1`
Expected: FAIL，因为现在这些画面还走 PBR。

- [ ] **Step 3: 实现**
  - **`voxel.wesl`**：在 `pbr_input_from_standard_material` 和取贴图之后，加 `@if(VOXEL_CLASSIC)` 分支，在 PBR 之前返回：
    - 颜色 = `surface.rgb × lightmap(sky, block_light, sky_light.sky_factor) × face_shade(N)`；`shaded` 为假时朝向系数为 1。
    - 水面的 alpha 固定 0.7；其余面走 `alpha_discard`。
    - 然后 `classic_fog`，最后 `main_pass_post_lighting_processing`。
    - `to_sun` 取 `lights.directional_lights[0].direction_to_light`；`n_directional_lights == 0` 时用 `vec3(0, 1, 0)`。
  - **`classic_fog`**：`fog.underwater > 0.5` 时用水下雾，参数见 Global Constraints，其中 `eye_sky` 取 `sky_light.light` 的亮度；否则在 0.9·`border_end` 到 `border_end` 之间线性混到 `sky_color(ray, to_sun)`。
  - **Rust 端**：`SkyLight::contents` 的第二个 `vec4` 写成 `(cave_brightness, day, sky_factor, 0)`，没有时间时 `sky_factor` 为 1；`TerrainFog` 按 `cave` 的方式加上 `underwater`。
  - **水下衰减**：水下衰减 pass（`water/pass.rs`）在带 `ClassicView` 的视图上不绘制，水下的颜色只来自 `classic_fog`。`classic_underwater_fog_is_blue` 也要断言这一点：同一场景去掉 `ClassicView` 后像素会变。

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test -p voxel-render --test water_volume -- --ignored --test-threads=1`
Expected: 全部 PASS，包括原有的 61 个。

---

### Task 5: 经典天空 pass、太阳贴图和天穹

**Files:**
- Create: `crates/voxel-render/src/classic/sky.rs`（`ClassicSky` 管线，排在 `ShaderStage::Deferred`，只画带 `ClassicView` 的视图）
- Create: `assets/shaders/classic_sky.wesl`（读 `prepass_depth`，深度 > 0 就 `discard`，否则输出 `sky_color(dir, to_sun)`）
- Modify: `crates/voxel-render/src/environment/sky.rs`（`SkyDome` 加太阳子网格；可见性按子网格分开控制）
- Modify: `tools/texgen/misc.py`（或环境贴图所在的生成器），生成 `environment/sun.png`
- Test: `crates/voxel-render/tests/water_volume/classic.rs`

**Interfaces:**
- Consumes：Task 3 的 `ClassicView`，Task 4 的 `classic.wesl::sky_color`。
- Produces：`ClassicSky::register(render: &mut SubApp)`，在 `ClassicPlugin` 里调用。
- 天空 pass 用 `FullscreenPass`，绑定 mesh view 组（同 `ShaftsPipeline`），写入 `target.get_color_attachment()`，标签 `"classic sky"`。

- [ ] **Step 1: 写失败的 GPU 测试**

```rust
/// Without the atmosphere, classic views paint the sky: lighter toward the horizon by day.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_sky_fills_background() { /* classic view looking level at noon with only sky: top row B > 0.5, horizon row brighter than top row, no pixel at the clear color */ }
```

`sky.rs` 的单元测试 `sun_faces_the_dome_center_opposite_the_moon`：断言太阳网格的中心在 `FRAME * (0, RADIUS, 0)`，法线朝向圆心。

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-render --test water_volume classic_sky -- --ignored --test-threads=1`
Expected: FAIL。

- [ ] **Step 3: 实现**
  - **`ClassicSky`**：管线和 `ShaftsPipeline` 同一个模式，只在视图有 `ClassicView`、`ViewPrepassTextures` 带深度时绘制。
  - **`sun.png`**：32 × 32，原创的柔和暖白方块，中心更亮，边缘 4 个纹素渐暗；用 texgen 生成，跑 `python3 tools/texgen/texgen.py` 和 `ruff check tools/texgen`。
  - **`SkyDome`**：
    - 新增 `sun` 材质和网格（半宽 `0.3 * RADIUS`，在 +Y，即 `moon()` 的镜像）；
    - 根节点一直可见；星星和月亮子网格在白天隐藏，逻辑和现在一样；
    - 太阳子网格只在经典模式、太阳高于地平线时可见：`follow` 读 `Option<Res<ShaderOptions>>`，运行条件加上选项变化；
    - 经典模式下月亮增益 1.0，星星增益 1.0（不再按 ACES 校准）。

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test -p voxel-render --lib sky && cargo test -p voxel-render --test water_volume -- --ignored --test-threads=1`
Expected: PASS。

---

### Task 6: 经典模式的碎屑粒子

**Files:**
- Modify: `crates/voxel-world/src/particles/mod.rs`（`FragmentSun` 记录经典模式和 `sky_factor`）
- Modify: `crates/voxel-world/src/particles/surface.rs`（`attributes()` 加 `Attribute::F32_0`）
- Modify: `crates/voxel-world/src/particles/emitters.rs`（生成粒子时写 `F32_0`）
- Modify: `assets/shaders/particle_surface_vertex.wesl`（`particle.f32_0 >= 0.0` 时走经典光照）
- Test: `crates/voxel-world/tests/`（现有粒子 GPU 测试所在的文件）

**Interfaces:**
- Consumes：Task 1 的 `ShaderOptions.classic`，Task 4 的 `DayTime::sky_factor()` 和 `classic.wesl::{lightmap, face_shade}`。
- Produces：粒子属性 `F32_0`。经典模式下等于 `sky_factor`（≥ 0），否则等于 −1。

- [ ] **Step 1: 写失败的测试**
  - **单元测试** `fragment_sun_marks_classic_mode`：`FragmentSun::sample` 在 `ShaderOptions::classic()` 下给出的经典值为 `DayTime::sky_factor()`；在低档下为 −1。
  - **GPU 测试** `classic_fragments_take_the_lightmap`：经典模式下，天空光 15、正午时的碎屑顶面亮度，等于同样光照的经典地形顶面，误差在 0.05 以内。

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p voxel-world fragment_sun && cargo test -p voxel-world -- --ignored --test-threads=1 classic_fragments`
Expected: FAIL。

- [ ] **Step 3: 实现**
  - `FragmentSun` 增加 `classic: f32` 字段，由 `ShaderOptions` 和 `DayTime` 算出，运行条件加上选项变化。
  - 发射器生成粒子时把它写进 `F32_0`。
  - 顶点着色器在 `particle.f32_0 >= 0.0` 时：`illumination = lightmap(sky, lamp, particle.f32_0) × face_shade(normal_world)`；`paint` 的不着色位为 0 时，朝向系数为 1。

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test -p voxel-world && cargo test -p voxel-world -- --ignored --test-threads=1`
Expected: PASS。

---

### Task 7: 往返切换、性能测量与文档

**Files:**
- Modify: `crates/voxel-game/examples/spawn/main.rs`（`classic` 参数：在预设之后，把 `ShaderOptions` 换成 `ShaderOptions::classic()`；在 `edit_preset` 里加一个分支）
- Test: `crates/voxel-render/tests/water_volume/classic.rs`
- Modify: `docs/superpowers/specs/2026-12-10-classic-mode-design.md`（追加"实测"一节）

- [ ] **Step 1: 写失败的 GPU 测试**

```rust
/// Shaders off and back on renders the same frame as before, with the sky and shadows back.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_round_trip_restores_the_frame() { /* render with Low options, switch to classic for 5 frames, back to Low; final frame equals the first within 2/255 per channel */ }
```

- [ ] **Step 2: 运行，确认失败或通过**

Run: `cargo test -p voxel-render --test water_volume classic_round_trip -- --ignored --test-threads=1`
Expected: 如果 Task 3 的恢复逻辑有漏洞，这里会 FAIL；修到 PASS 为止。

- [ ] **Step 3: 测量**

Run:

```bash
cargo run --release -p voxel-game --example spawn -- low classic fullscreen
WGPU_POWER_PREF=low cargo run --release -p voxel-game --example spawn -- low classic fullscreen
```

Expected: 核显约 20–25 ms，独显约 4 ms。结果和截图写进 spec 的"实测"一节，截图用 `shot` 参数拍正午和夜里两张。

- [ ] **Step 4: 全量验证**

Run:

```bash
cargo clippy --workspace --all-targets
cargo test --workspace
cargo test -p voxel-render --test water_volume -- --ignored --test-threads=1
cargo test -p voxel-world -- --ignored --test-threads=1
ruff check tools/texgen
pre-commit run --all-files
```

Expected: 全部通过。不要提交，等用户决定。
