# 光影设置与后处理 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用"低／中／高／极高／自定义"光影档位和"光影设置"子页替换现有的两档画质，接入 TAA、SMAA、泛光、饱和度、锐化、随眼睛处光照的曝光适应，并让自定义光照随曝光缩放、给发光纹理加上 HDR 发光。

**Architecture:**
- 保持前向渲染。
- `voxel-render` 拥有选项的数据和语义：`ShaderOptions`（分为 `ShadowOptions`、`PostOptions` 两组）和值目录 `ShaderOption`。`ShaderOptions` 替代 `TerrainQuality`，由一个系统和两个观察者落到相机、太阳和阴影图上。
- TAA 档里，地形的运动矢量由 Deferred 阶段的全屏通道 `TerrainMotion` 重投影得出；物品改用开了预通道的 `ItemMaterial`，自己写运动矢量。
- `voxel-player` 只负责存储（`ShaderSettings`）和展示。

**Tech Stack:** Rust 2024，Bevy 0.20.1（`bevy::anti_alias`、`bevy::post_process`、`bevy_settings`、`bevy_ui_widgets`、`bevy_picking`），WESL。

**Spec:** `docs/superpowers/specs/2026-12-08-shader-settings-postprocess-design.md`

## Global Constraints

- **遵守 `AGENTS.md`：**
  - 新增或修改的代码，非平凡逻辑要有英文注释；每个新函数要有函数级注释。
  - 超过 3 个字段的结构体用 `typed-builder`。
  - 模块一旦有子文件，就改成 `name/mod.rs`。
  - 测试只放在 `tests/` 或 `#[cfg(test)] mod tests` 里。
  - 日志用 `tracing::info!("...", x)` 这种完整路径加普通格式化参数的写法。
  - 操作写成持有所需上下文的结构体上的方法。
  - 着色器一律是 `.wesl`。
- **提交：**
  - `git commit` 必须先取得用户明确许可。
  - 提交前读 `.gitmessage` 并按模板写提交信息。
  - 提交前跑 `pre-commit run --all-files`，包括 `cargo fmt` 和 `cargo clippy --tests --examples -- -Dwarnings`。
- **数值照抄 spec：**
  - 选项、取值、步长和四档默认值，以 spec 的"本步的选项与四档默认值"表为准，原样照抄。
  - 曝光：基准 EV `13.0`；`ADAPT = 2.5`；`DARK_ADAPTATION = 3.0` s；`LIGHT_ADAPTATION = 0.8` s。只平滑适应偏移；曝光补偿立即生效。
  - 泛光：`intensity = 0.30 × bloom`，其余参数取 `Bloom::NATURAL`；`bloom == 0` 时移除组件。阴影 `maximum_distance` 保持 160。
  - 相对曝光：`relative_exposure(e) = e × 1.2 × 8192.0`。
- **`shaders` 设置子表的字段一旦发布就不得重命名或删除。**
- **类型约束：**
  - `Bloom`、`ContrastAdaptiveSharpening`、`Exposure`、`CascadeShadowConfig`、`DirectionalLightShadowMap` 没有实现 `PartialEq`，要逐字段比较后再写。
  - 0.20 的点击事件是 `PointerClick`，不是 `Pointer<Click>`。
- **运行环境：**
  - 窗口截图和实机测试在当前桌面上跑，这是用户的偏好，优先于 AGENTS.md 第 16 条。
  - 文档用简体中文，代码注释用英文。

## Review Focus

1. **手改的 `settings.toml`**：`custom = true` 同时带越界值或 NaN。期望：加载后被修正，不崩溃，其他设置不变。（任务 3 `hand_edited_and_legacy_files_load`）
2. **玩家相机和旁观相机来回切换（F4）**。期望：TAA 不混入另一台相机的历史帧；两台相机都用当前选项。（任务 6 `reactivated_cameras_reset_taa_history`，任务 3 `cameras_and_suns_receive_options_on_spawn`）
3. **刚进入世界、眼睛所在区块的光场还没算好**。期望：曝光保持白天的值，不会先突然提亮再暗回去。（任务 5 `eye_light_stays_daylit_until_the_light_field_arrives`）
4. **没有走游戏启动流程的场景**（回读测试、`bay`、`shoreline`）。期望：不 panic，相机保持场景自己设的 MSAA 和色调映射。（任务 3 `missing_options_leave_cameras_alone`）
5. **转头时手里拿着物品**。期望：物品不拖影，背后的地形照常重投影。（任务 6 `terrain_motion_matches_reprojection`）

---

### Task 1: 选项值目录与档位（voxel-render）

**Files:**
- Create: `crates/voxel-render/src/options/mod.rs`、`options/catalog.rs`、`options/profile.rs`、`options/shadows.rs`、`options/post.rs`
- Modify: `crates/voxel-render/src/lib.rs`（声明模块、导出类型、`init_resource::<AutoProfile>()`）

**Interfaces:**
- Produces（`pub`，从 `voxel_render` 根导出）：
  - `ShadowMapSize { S1024, S2048, S4096 }`（`fn texels(self) -> usize`）、`ShadowCascades { Two, Four }`（`fn count(self) -> usize`）。
  - `ShadowOptions { map_size, cascades }`：`fn cascade_config(self) -> CascadeShadowConfig`，`maximum_distance` 为 160。
  - `AntiAliasing { Off, Smaa, Msaa4, Taa }`：`fn msaa(self) -> Msaa`。
  - `ToneMapper { Aces, AgX, TonyMcMapface }`：`impl From<ToneMapper> for Tonemapping`，分别对应 `AcesFitted`、`AgX`、`TonyMcMapface`。
  - `PostOptions { anti_aliasing, sharpening: f32, bloom: f32, eye_adaptation: bool, exposure_compensation: f32, tone_mapper, saturation: f32 }`，用 `TypedBuilder`。
  - `ShaderOptions { pub shadows: ShadowOptions, pub post: PostOptions }`：`Resource`。
    - `fn repair(&mut self) -> bool`：有修正时返回 true，并逐项 `tracing::warn!`。
    - `fn differs(&self, other: &Self, option: ShaderOption) -> bool`。
  - `ShaderOption { ShadowMapSize, ShadowCascades, AntiAliasing, Sharpening, Bloom, EyeAdaptation, ExposureCompensation, ToneMapper, Saturation }`：
    - `const ALL: [Self; 9]`；
    - `fn domain(self) -> OptionDomain`；
    - `fn get(self, &ShaderOptions) -> OptionValue`；
    - `fn set(self, &mut ShaderOptions, OptionValue)`：数值先夹到范围内再吸附到步长，索引取模，类型不符时忽略。
  - `OptionValue { Index(usize), Number(f32), Flag(bool) }`，`OptionDomain { Choices(usize), Range { range: RangeInclusive<f32>, step: f32 }, Flag }`。
  - `ShaderProfile { Low, Medium, High, Ultra }`：`const ALL`，`fn options(self) -> ShaderOptions`，`impl From<DeviceType>`。
  - `AutoProfile(pub ShaderProfile)`：`Resource`，默认 `High`。
- 所有选项类型都 derive `Clone, Copy, Debug, PartialEq, Reflect`，加上 `#[reflect(Default)]`。默认值取 `High` 档对应的部分。

- [ ] **Step 1: 写失败测试**，放在 `options/mod.rs` 和 `catalog.rs` 的 `#[cfg(test)] mod tests` 里：
  - `profiles_match_the_spec_table`：逐档逐字段断言 spec 表中的值。
  - `adapter_picks_low_on_integrated_and_high_on_discrete`：`IntegratedGpu` 和 `Cpu` 对应 `Low`；`DiscreteGpu` 和 `VirtualGpu` 对应 `High`。
  - `every_option_round_trips`：把每档的每一项 `set` 进一份 `Low` 选项，再 `get` 出来，值相同。
  - `set_clamps_and_snaps`：`ExposureCompensation` 设为 `Number(5.0)` 得到 `2.0`，设为 `Number(0.3)` 得到 `0.25`；`Bloom` 设为 `Number(0.33)` 得到 `0.35`；`AntiAliasing` 设为 `Index(5)` 得到 `Smaa`。
  - `repair_clamps_and_replaces_nan`：`bloom = 3.0` 修正为 `1.0`；`saturation = NaN` 修正为 `1.0`，并返回 true；合法值返回 false。
  - `differs_compares_one_option`。
  - `cascade_config_keeps_the_sun_reach`：`bounds.last() == Some(&160.)`，`bounds.len() == count()`。
- [ ] **Step 2: 运行确认失败**：`cargo test -p voxel-render options::` 编译失败。
- [ ] **Step 3: 实现**以上接口。`repair` 对 `ALL` 逐项执行 `set(get)`，NaN 先换成默认值。
- [ ] **Step 4: 运行确认通过**：`cargo test -p voxel-render options::` 通过。
- [ ] **Step 5: 提交**（须经用户许可）：`feat(render): add shader option catalog and profiles`

### Task 2: 光影设置模型（voxel-player，纯逻辑）

**Files:**
- Create: `crates/voxel-player/src/settings/shaders/mod.rs`
- Modify: `crates/voxel-player/src/settings/mod.rs`（声明模块）、`crates/voxel-player/src/lib.rs`（导出）

**Interfaces:**
- Consumes：任务 1 的 `ShaderOptions`、`ShaderOption`、`OptionValue`、`ShaderProfile`。
- Produces（`pub`）：
  - `ShaderPreset { Auto, Low, Medium, High, Ultra }`，默认 `Auto`：
    - `fn profile(self, auto: ShaderProfile) -> ShaderProfile`；
    - `fn next(self) -> Self` 和 `fn previous(self) -> Self`：在 `Auto → Low → Medium → High → Ultra` 之间首尾循环。
  - `ShaderSettings { pub preset: ShaderPreset, pub custom: bool, pub options: ShaderOptions }`，derive `Reflect` 并加 `#[reflect(Default)]`：
    - `fn base(&self, auto) -> ShaderOptions`：来源档的选项。
    - `fn effective(&self, auto) -> ShaderOptions`：自定义时返回 `options`，否则返回 `base`。
    - `fn edit(&mut self, auto, option, value)`：在 `effective` 的基础上执行 `set`，结果写入 `options`；然后 `custom = options != base`。
    - `fn cycle(&mut self, auto, forward: bool)`：切换 `preset`，设 `custom = false`，`options = base`。
    - `fn reset(&mut self, auto)`：设 `custom = false`，`options = base`。

- [ ] **Step 1: 写失败测试**，放在 `shaders/mod.rs` 的 tests 里：
  - `editing_then_reverting_keeps_auto`：`Auto`、`auto = High` 时，把抗锯齿改成 `Msaa4`，`custom` 变为 true；改回 `Taa`，`custom` 变为 false，`preset` 仍是 `Auto`。
  - `matching_another_profile_stays_custom`：`High` 档把阴影分辨率改到 `S4096`，`custom` 为 true，`preset` 仍是 `High`。
  - `cycle_walks_presets_both_ways_and_clears_custom`：`Ultra` 向前到 `Auto`；`Auto` 向后到 `Ultra`；处于 custom 时循环一次，`custom` 变为 false。
  - `reset_returns_to_the_base_profile`。
- [ ] **Step 2: 运行确认失败**：`cargo test -p voxel-player shaders`
- [ ] **Step 3: 实现。**
- [ ] **Step 4: 运行确认通过。**
- [ ] **Step 5: 提交**（须经用户许可）：`feat(settings): model shader presets with a custom flag`

### Task 3: 切换到新选项

本任务删除 `TerrainQuality` 和 `Graphics`，接上 `apply`、主设置页的档位行和游戏侧的同步。

**Files:**
- Modify:
  - `options/{mod.rs,shadows.rs,post.rs}`：`apply` 系统、观察者
  - `environment/mod.rs`：`spawn_sky` 不再读画质；`bundle()` 保留 `Exposure { ev100: 13.0 }` 和 `Tonemapping::AcesFitted` 作为基线
  - `lib.rs`
  - `crates/voxel-player/src/{lib.rs,spawn/mod.rs}`
  - `crates/voxel-player/src/settings/{mod.rs,controls.rs,panel.rs,skin.rs}`
  - `crates/voxel-game/src/{lib.rs,settings.rs}`
  - 示例 `scenery`、`spawn`（含 `comparison/`）、`meadow`
  - 两个语言文件
- Delete: `crates/voxel-render/src/environment/quality.rs`。原有测试迁到 `options/` 下。
- Create: `crates/voxel-game/tests/settings_file.rs`

**Interfaces:**
- Consumes：任务 1、2 的全部类型。
- Produces：
  - `ShaderOptions::configure_game(commands, adapter: Res<RenderAdapterInfo>, requested: Option<Res<ShaderOptions>>)`，在 `PreStartup` 运行：
    - 插入 `AutoProfile(adapter.device_type.into())`；
    - 没有 `requested` 时，插入该档的选项。
  - `ShaderOptions::apply`（`pub(crate)`）：运行条件为 `resource_exists_and_changed::<ShaderOptions>`，作用于所有相机和太阳。
  - 观察者：
    - `ShaderOptions::on_camera(On<Add, CameraEnvironment>, Option<Res<ShaderOptions>>, ...)`
    - `ShaderOptions::on_sun(On<Add, DirectionalLight>, ...)`
    - 没有选项资源时直接返回。
  - `#[derive(QueryData)] #[query_data(mutable)] pub(crate) struct PostView`，字段：
    - `entity`、`msaa: &mut Msaa`、`tonemapping: &mut Tonemapping`、`grading: &mut ColorGrading`；
    - `bloom: Option<&mut Bloom>`、`sharpening: Option<&mut ContrastAdaptiveSharpening>`；
    - `taa: Has<TemporalAntiAliasing>`、`smaa: Has<Smaa>`。
  - `PostOptions::apply(&self, view: PostViewItem<'_, '_>, commands: &mut Commands<'_, '_>)`：
    - TAA 组件组为 `(TemporalAntiAliasing, MotionVectorPrepass, TemporalJitter, MipBias, NoBackgroundMotionVectors)`，整组插入或移除；
    - 饱和度写到 `grading.global.post_saturation`；
    - 只在抗锯齿变化时记 `tracing::info!`。
  - `ShadowOptions::apply(&self, map: &mut DirectionalLightShadowMap, cascades: &mut CascadeShadowConfig)`：逐字段比较后再写。
  - `voxel-game`：`SavedSettings::apply_shaders(settings, auto: Res<AutoProfile>, options: ResMut<ShaderOptions>)` 执行 `options.set_if_neq(settings.shaders.effective(auto.0))`，替代 `apply_quality`。
  - `GameSettings`：
    - 删除 `graphics: Graphics`，新增 `shaders: ShaderSettings`；
    - `repair()` 里调用 `shaders.options.repair()`，不改 `custom`。非自定义时，存下的 `options` 本来就会被来源档覆盖。
  - 主设置页：
    - `SettingControl::Quality` 换成 `SettingControl::ShaderPreset`。它是循环按钮，观察 `PointerClick`：`PointerButton::Primary` 时 `cycle(true)`，`Secondary` 时 `cycle(false)`；不挂 `ui_widgets::Button`。
    - 按钮文字：自定义时为"自定义"；`Auto` 时为"自动（<档名>）"；其他情况为档名。
    - 新增 `SettingControl::ShaderSettings` 按钮，在任务 7 里接上打开子页。
    - 文案键：`settings.shader`、`settings.shader.preset.{auto,low,medium,high,ultra,custom}`、`settings.shader.open`。
  - 示例的命令行档位参数统一为 `low|medium|high|ultra`；拼错时照旧报错退出。
  - 两处结构体字面量 `CameraEnvironment { underwater }`（`examples/bay/samples.rs:209`、`tests/water_volume/main.rs:144`）在任务 5 加字段时会一起改，本任务不动。

- [ ] **Step 1: 写失败测试**
  - `options/mod.rs` 的 tests。每个测试都显式 spawn `Msaa`、`Tonemapping`、`ColorGrading`、`Exposure`，因为空 App 不会自动补上 `Camera3d` 依赖的组件。
    - `anti_aliasing_switches_leave_exactly_the_needed_components`：依次切换 `Off → Smaa → Msaa4 → Taa → Off → Taa`。每一步断言：`Msaa` 的值；`Smaa`、`TemporalAntiAliasing`、`MotionVectorPrepass`、`TemporalJitter`、`NoBackgroundMotionVectors` 是否存在；`DepthPrepass` 始终存在；最后一次切回 TAA 时 `reset == true`。
    - `unchanged_options_do_not_touch_camera_components`：`Tonemapping`、`ColorGrading`、`Msaa` 的 `last_changed` 在不变的帧里保持不变。
    - `bloom_and_sharpening_at_zero_remove_their_components`：`bloom = 1.0` 时 `intensity == 0.30`；改成 0 后移除 `Bloom`。锐化同理。
    - `shadow_options_size_the_map_and_cascades`。
    - `cameras_and_suns_receive_options_on_spawn`：设好 `Ultra` 后生成相机和太阳，**同一次 `update`** 内就带上 TAA 组件组和 4 级联。
    - `missing_options_leave_cameras_alone`：没有 `ShaderOptions` 资源时，生成带 `Msaa::Sample4` 和 `Tonemapping::None` 的相机，跑两帧后不 panic，两个组件不变。
  - `voxel-game/tests/settings_file.rs` 的 `hand_edited_and_legacy_files_load`：
    - 测试二进制用 `std::process::Command` 重新执行自身，设置 `XDG_CONFIG_HOME` 为临时目录，并用一个环境变量标记子进程模式。
    - 子进程写入如下 `voxel-horizon/settings.toml`：
      ```toml
      [game]
      graphics = "High"
      fov = 70.0
      render_distance = 8
      [game.shaders]
      preset = "Low"
      custom = true
      [game.shaders.options.post]
      bloom = nan
      ```
    - 子进程用 `SavedSettings` 加载后断言：`fov == 70.0`、`render_distance == 8`、`preset == Low`、`custom == true`，`bloom` 被修正为合法值。
    - 子进程不得触碰真实的 `~/.config`。
  - `inventory_input/settings.rs` 的 `preset_button_cycles_both_ways`：手动 trigger 左键和右键的 `PointerClick`，左键前进一档、右键后退一档；处于 custom 时显示"自定义"。
- [ ] **Step 2: 运行确认失败**：`cargo test -p voxel-render options:: && cargo test -p voxel-game --test settings_file && cargo test -p voxel-player --test inventory_input settings`
- [ ] **Step 3: 实现，并迁移 `TerrainQuality` 和 `Graphics` 的全部调用方**（用 `rg 'TerrainQuality|Graphics\b|sun_shadows|\.msaa\(\)'` 确认清零）。
- [ ] **Step 4: 运行确认通过**：
  - `cargo test --workspace`；
  - `cargo clippy --workspace --tests --examples -- -Dwarnings`；
  - `cargo test -p voxel-render -- --ignored`：现有的回读测试全部通过。
- [ ] **Step 5: 提交**（须经用户许可）：`refactor(render): replace terrain quality with shader options`

### Task 4: 曝光一致的自定义光照与纹理发光

**Files:**
- Modify:
  - `crates/voxel-render/src/cell_light.wesl`
  - `crates/voxel-render/src/water_optics.wesl`、`water_surface.wesl`
  - `assets/shaders/{voxel.wesl,water_above.wesl,particle_surface.wesl,particle_surface_vertex.wesl}`
  - `crates/voxel-render/src/material.rs`：新增绑定 110 `emission`
  - `crates/voxel-assets/src/texture_array/mod.rs` 及其 mcmeta 解析
  - `voxel-assets` 里 `BlockTextures` 的定义
  - `crates/voxel-world/src/config.rs:115`：测试里的 `VoxelExt::builder()` 补上新字段
  - `assets/content/assets/horizon/textures/block/{torch,lamp}.png.mcmeta`（新建）和 `furnace_front_on.png.mcmeta`（追加字段）
- Test: `crates/voxel-render/tests/water_volume/exposure.rs`；`voxel-assets` 的 mcmeta 单元测试

**Interfaces:**
- `cell_light.wesl`：
  - 新增 `fn relative_exposure(exposure: f32) -> f32 { return exposure * 1.2 * 8192.0; }`。
  - `illuminate_cell(sunlit, albedo, sky, lamp, exposure_scale: f32)`：方块光项乘 `exposure_scale`。
- `water_scatter(tint, sky, lamp, exposure_scale)`：整体结果乘 `exposure_scale`。
- 调用方传入 `relative_exposure(view.exposure)`：
  - `voxel.wesl`：不打阴影分支里的 `daylight(...)` 项也乘它；
  - `water_above.wesl`；
  - `water_surface.wesl`，读水体通道自己的 `view`；
  - 粒子着色器：用 `view.exposure`，`surface_skylight` 的日光表项也乘它。
- `.mcmeta` 新增可选字段 `"emission": { "strength": f32, "threshold": f32 }`。
  - 构建纹理数组时，按层生成 `emission: Vec<[f32; 2]>`，整条链路照抄 `animations` 的写法：`Layer` → 纹理数组 → `BlockTextures.emission: Handle<ShaderBuffer>` → `VoxelExt.emission`（`#[storage(110, read_only)]`）。
  - 动画的每一帧都继承同一个值。
- `voxel.wesl` 在光照之后：`out.color.rgb += texel.rgb * modulation * emission.x * smoothstep(emission.y, emission.y + 0.15, max3(texel.rgb)) * relative_exposure(view.exposure)`，层号与取纹理时用的 `base` 相同。
- 初始值：
  - `torch`：`strength 6.0, threshold 0.55`；
  - `lamp`：`strength 4.0, threshold 0.5`；
  - `furnace_front_on`：`strength 4.0, threshold 0.6`。
  - 任务 8 校准。

- [ ] **Step 1: 写失败测试**
  - `voxel-assets` 的 `emission_reaches_every_frame_of_its_layer`：带 `emission` 的 2 帧动画纹理，两层都是 `[6.0, 0.55]`；没有声明的纹理为 `[0, 0]`。
  - `exposure.rs`（`#[ignore]`）：
    - `custom_light_follows_exposure`：一个天光 0、方块光 15 的面，和一个不打阴影的面（`VERTEX_COLORS` 的 alpha 小于 0.5），在 `Exposure { ev100: 13 }` 和 `ev100: 12` 下分别读回。线性亮度之比都在 `2.0 ± 0.05` 内（用 `Tonemapping::None` 回读）。
    - `emissive_texels_exceed_display_white`：给测试纹理设 `strength 6`，亮纹素读回的线性值大于 1，阈值以下的纹素与不设发光时相同。
- [ ] **Step 2: 运行确认失败**：`cargo test -p voxel-assets emission && cargo test -p voxel-render --test water_volume exposure -- --ignored`
- [ ] **Step 3: 实现。**
- [ ] **Step 4: 运行确认通过**：`cargo test --workspace`；`cargo test -p voxel-render -- --ignored` 全部通过。现有回读测试都在 EV 13 下运行，结果应当不变。
- [ ] **Step 5: 提交**（须经用户许可）：`feat(render): scale custom light with exposure and add emissive texels`

### Task 5: 眼睛处的光照与曝光适应

**Files:**
- Modify:
  - `crates/voxel-mesh/src/light/mod.rs`：新增 `LightLevels::sky`、`LightLevels::lamp`
  - `crates/voxel-render/src/environment/mod.rs`：`CameraEnvironment` 新增 `eye_light` 字段，手写 `Default`，`#[require(DepthPrepass, EyeAdaptation)]`
  - `crates/voxel-render/src/lib.rs`：新增 `RenderSet::Exposure`，注册 `adapt`
  - `crates/voxel-world/src/lighting.rs`：新增 `LightReader`
  - `crates/voxel-world/src/drops/lighting.rs`：改用 `LightReader`
  - `crates/voxel-world/src/lib.rs`
  - `examples/bay/samples.rs:209`、`tests/water_volume/main.rs:144`：结构体字面量补上 `..default()`
- Create: `crates/voxel-render/src/environment/exposure.rs`
- Rename: `crates/voxel-world/src/underwater.rs` 改为 `crates/voxel-world/src/eye.rs`
- Test: `crates/voxel-world/tests/eye.rs`

**Interfaces:**
- `LightLevels::sky(self) -> u8` 和 `LightLevels::lamp(self) -> u8`：`new` 的逆运算。
- `CameraEnvironment { pub underwater: bool, pub eye_light: Vec2 }`：`x` 是天光，`y` 是方块光，范围 0–1；默认值为 `(1, 0)`。
- `#[derive(SystemParam)] pub(crate) struct LightReader<'w, 's> { map: Res<ChunkMap>, fields: Query<Ref<ChunkIllumination>>, demand: ResMut<LightDemand> }`：
  - `fn sample(&mut self, cell: IVec3) -> Option<LightSample>`：会登记该区块的光照需求。
  - `pub(crate) struct LightSample { pub levels: LightLevels, pub stamp: (IVec3, Entity, Tick) }`。
  - `ItemLight::sample` 改用它，行为不变。
- `VoxelReader::update_eye`：替代 `update_camera_media`。
  - 对每个活跃的、带 `CameraEnvironment` 的相机执行，旁观相机也包括在内。
  - 照旧写 `underwater`。
  - 采样成功时写 `eye_light = (sky/15, lamp/15)`，值不变时不写；采样失败时保留原值。
  - 排在 `.before(RenderSet::Exposure)`。
- `EyeAdaptation`：
  ```rust
  #[derive(Component, Default)]
  pub struct EyeAdaptation { offset: Option<f32> }
  ```
  - 常量：`BASE_EV = 13.0`、`ADAPT = 2.5`、`DARK_ADAPTATION = 3.0`、`LIGHT_ADAPTATION = 0.8`。
  - `pub fn target_offset(post: &PostOptions, eye_light: Vec2) -> f32`：开启时为 `ADAPT × (1 − max(x, y))²`，关闭时为 0。
  - `pub fn step(&mut self, target: f32, dt: f32) -> f32`：
    - 第一次调用、或者 `target == 0` 且适应已关闭时，直接取目标值；
    - 否则按 `offset += (target − offset) × (1 − exp(−dt/τ))` 逼近。`target > offset` 时 τ 用 `DARK_ADAPTATION`，否则用 `LIGHT_ADAPTATION`。
  - `pub(crate) fn adapt(time: Res<Time>, options: Res<ShaderOptions>, cameras: Query<(&CameraEnvironment, &mut EyeAdaptation, &mut Exposure)>)`：
    - 在 `PostUpdate` 的 `RenderSet::Exposure` 里运行，加 `run_if(resource_exists::<ShaderOptions>)`；
    - 写 `ev100 = BASE_EV + exposure_compensation − offset`，与原值比较后再写。

- [ ] **Step 1: 写失败测试**
  - `voxel-mesh` 的 `level_accessors_invert_new`：遍历全部 16×16 种组合；输入大于 15 时被夹到 15。
  - `exposure.rs` 的 tests：
    - `target_offset_follows_the_eye_light`：`(1,0)` 得 0；`(0,0)` 得 2.5；`(0,1)` 得 0；`(0.5,0)` 得 0.625；关闭适应时 `(0,0)` 得 0。
    - `offset_adapts_slowly_to_dark_and_quickly_to_light`：以 1/60 s 为步长，从 0 走向 2.5，3 s 后差距 ≤ `2.5/e + 1e-3`，且单调；反方向 0.8 s 后满足同样的界；第一次 `step` 直接取目标值。
    - `compensation_is_immediate_and_disabling_snaps`：用 `adapt` 系统，把补偿改成 +1 后，下一帧 `ev100` 增加 1；关闭适应后，下一帧偏移为 0。
  - `voxel-world/tests/eye.rs`，复用 `tests/common`：
    - `eye_light_reads_the_cell_around_the_eye`：露天时为 `(1, 0)`；在封闭石室里放一个火把时，`x == 0`，`y` 等于眼睛所在格子的方块光除以 15。
    - `eye_light_stays_daylit_until_the_light_field_arrives`：相机移进一个光场还没算出的区块，当帧 `eye_light` 不变。
- [ ] **Step 2: 运行确认失败**：`cargo test -p voxel-mesh -p voxel-render -p voxel-world`
- [ ] **Step 3: 实现。**
- [ ] **Step 4: 运行确认通过**：`cargo test --workspace`。
- [ ] **Step 5: 提交**（须经用户许可）：`feat(render): adapt exposure to the light around the eye`

### Task 6: 物品材质与地形运动矢量

**Files:**
- Modify:
  - `crates/voxel-render/src/material.rs`：`VoxelExt` 加 const 泛型参数；新增 `ItemMaterial` 和 `ItemMaterials`
  - `crates/voxel-render/src/lib.rs`
  - `assets/shaders/voxel_prepass.wesl` 和 `voxel_io.wesl`：`MOTION_VECTOR_PREPASS` 时输出运动矢量
  - `crates/voxel-world/src/drops/render.rs`：物品改用 `ItemMaterial`
  - `crates/voxel-render/src/water/mod.rs`：`copy_bed_depth` 改为 `pub(crate)`，并 `.in_set(ShaderStage::Deferred)`
  - `options/post.rs`：TAA 重置
- Create: `crates/voxel-render/src/pipeline/mod.rs`、`pipeline/motion.rs`、`assets/shaders/terrain_motion.wesl`
- Test: `crates/voxel-render/tests/water_volume/motion.rs`

**Interfaces:**
- **物品材质：**
  - `pub struct VoxelExt<const PREPASS: bool = false>`：`enable_prepass()` 返回 `PREPASS`；其他行为不变。
  - `pub type ItemMaterial = ExtendedMaterial<StandardMaterial, VoxelExt<true>>`。
  - `#[derive(Resource)] pub struct ItemMaterials { solid, cutout, translucent }`：提供 `for_layer`。由 `VoxelMaterials::create` 用同一组绑定一起创建。
  - `set_fog` 和 `cycle_debug_view` 对两组材质都生效。
  - 注册 `MaterialPlugin::<ItemMaterial>`。
  - **如果 `Asset`、`AsBindGroup`、`Reflect`、`TypedBuilder` 的派生宏不接受 const 泛型，停下来向用户报告，不要复制一份结构体。**
- **管线阶段**：`#[derive(SystemSet)] pub enum ShaderStage { Deferred }`，配置为 `.after(main_opaque_pass_3d).before(main_transparent_pass_3d).in_set(Core3dSystems::MainPass)`。
- **TerrainMotion：**
  - `pub(crate) struct TerrainMotion`：渲染世界资源，持有管线 id 和布局。
  - `TerrainMotion::draw`：
    - `.in_set(ShaderStage::Deferred).before(WaterPlugin::copy_bed_depth)`；
    - 只处理带 `MotionVectorPrepass` 且 `Msaa::Off` 的视图；
    - 颜色附件是预通道的运动矢量纹理，使用 `LoadOp::Load`。
- **`terrain_motion.wesl`：**
  - 以 `bevy_core_pipeline/src/prepass/background_motion_vectors.wesl` 为模板：全屏三角形，`PreviousViewUniforms` 在本地定义结构体，不从 `bevy_pbr` 导入。
  - 额外绑定 `scene_depth` 和 `entity_depth`，两者都是 `texture_depth_2d`。
  - `entity_depth != 0` 且 `abs(scene − entity) <= 1e-6 × scene` 时 `discard`。
  - 否则按齐次坐标重投影：`world = view.world_from_clip × vec4(ndc, scene, 1)`，不对天空做特殊处理。
- **TAA 重置**：`PostOptions::reset_history`，在 `Update` 中运行，条件是 `Changed<Camera>`，`Camera.is_active` 从 false 变为 true 时，把该相机的 `TemporalAntiAliasing.reset` 设为 true。上一次的激活状态用 `Local<HashMap<Entity, bool>>` 记录。

- [ ] **Step 1: 写失败测试**
  - `terrain_motion_matches_reprojection`（`#[ignore]`）：
    - 场景：TAA 相机看向 10 格外的一面体素墙；相机下挂一个用真实 `ItemVisual::lit()` 生成的手持物品，位于视线中心偏左。
    - 第 1 帧后，相机沿 +X 平移 1 格，同时偏航 2°。
    - 第 2 帧用一个 blit 通道把运动矢量纹理画进可拷贝的 `Rg32Float` 纹理再读回，因为运动矢量纹理没有 `COPY_SRC`。
    - 断言：
      - 墙中心像素与测试里用两帧矩阵解析算出的值相差不超过 `1e-3`；
      - 物品像素的长度小于 `1e-3`；
      - 天空像素等于只考虑旋转的解析值。
  - `options/` 的 tests 里 `reactivated_cameras_reset_taa_history`：两台带 TAA 的相机，先把 A 设为不激活、B 激活，再切回 A，A 的 `reset == true`。
- [ ] **Step 2: 运行确认失败**：`cargo test -p voxel-render --test water_volume terrain_motion -- --ignored && cargo test -p voxel-render options::`
- [ ] **Step 3: 实现。**
- [ ] **Step 4: 运行确认通过**：`cargo test --workspace`；`cargo test -p voxel-render -- --ignored` 全部通过，包括水下通道在 MSAA 关闭和开启时两种情况，以及现有的物品光照测试 `shared_item_instances_use_independent_voxel_light`。
- [ ] **Step 5: 提交**（须经用户许可）：`feat(render): add item prepass and terrain motion vectors for TAA`

### Task 7: 光影设置子页

**Files:**
- Create:
  - `crates/voxel-player/src/settings/shaders/panel.rs`
  - `crates/voxel-player/src/settings/shaders/present.rs`
- Modify:
  - `settings/controls.rs` 和 `settings/skin.rs`：控件以数据源为参数
  - `settings/panel.rs`
  - `settings/mod.rs`
  - `crates/voxel-player/src/menu/mod.rs`：新增 `Screen::ShaderSettings`
  - 两个语言文件
- Test: `crates/voxel-player/tests/inventory_input/shader_settings.rs`（在 `main.rs` 里声明）

**Interfaces:**
- Consumes：
  - 任务 1 的 `ShaderOption`、`OptionDomain`、`ShaderOptions::differs`；
  - 任务 2 的 `ShaderSettings`；
  - 任务 3 的循环按钮写法和 `AutoProfile`。
- `present.rs`：
  - `pub(crate) enum ShaderCategory { Lighting, Post }`。
  - `pub(crate) enum NumberFormat { Percent, Ev, Ratio }`。
  - `pub(crate) trait ShaderPresentation`，实现在 `ShaderOption` 上：
    - `fn category(self) -> ShaderCategory`；
    - `fn key(self) -> &'static str`；
    - `fn choice_keys(self) -> &'static [&'static str]`：非选择项返回空；
    - `fn format(self) -> NumberFormat`。
- **控件数据源：**
  - `pub(super) enum ControlSource { Setting(SettingControl), Shader(ShaderOption) }`。
  - `controls.rs` 里的滑条和开关构造函数，以及 `Gauge`、`ValueLabel`、`Skin::Switch`，都改为携带 `ControlSource`，开关状态从数据源读取，不再固定读 `vsync`。
  - 普通设置页的行为不变。
- **`ShaderPanel`：**
  - `ShaderPanel::spawn(commands) -> Entity`：使用 `GlassScreen::spawn(commands, "Shader settings screen", "settings.shader.title", px(760))`。
  - 组件：`ShaderTab(ShaderCategory)`、`ShaderRow(ShaderOption)`、`ShaderDescription`、`ShaderReset`。
  - 系统和观察者：
    - `activate`：标签页、开关、重置、"完成"；
    - `click`：循环项和档位按钮，处理 `PointerClick` 的左右键；
    - `slide`：处理 `ValueChange`；
    - `sync`：只显示当前分类的行；与来源档不同的行，数值显示为 `ACCENT` 色并加 ` •`；
    - `describe`：说明栏显示悬停行的 `.desc`，没有悬停时显示 `settings.hint`。
- **菜单：**
  - 在设置页点"光影设置…"，打开 `Screen::ShaderSettings`，并替换当前面板实体。
  - 在子页里按 Esc 或点"完成"，回到 `Screen::Settings`。
- **文案：**
  - `settings.shader.title`：光影设置
  - `settings.shader.reset`：重置为此档
  - `settings.shader.category.{lighting,post}`：光照与阴影 / 后处理
  - 每个选项的 `settings.shader.<snake_case 名>` 和 `.desc`：阴影分辨率、阴影级联、抗锯齿、锐化、泛光、曝光适应、曝光补偿、色调映射、饱和度；`.desc` 写作用和大致开销
  - 各取值的键

- [ ] **Step 1: 写失败测试**（`shader_settings.rs`；`Hovered`、`PointerPress`、`PointerClick` 都手动构造）
  - `shader_settings_open_from_settings_and_escape_returns`：Esc 打开设置页；激活"光影设置…"后出现 `"Shader settings screen"`；按 Esc 回到 `"Settings screen"`；再按 Esc 回到游戏。
  - `right_press_then_click_steps_back_once`：在 `High` 档的抗锯齿行上，依次 trigger 右键的 `PointerPress` 和 `PointerClick`，值变为 `Msaa4`，`custom == true`；再左键一次，回到 `Taa`，`custom == false`。
  - `edited_rows_are_marked_and_reset_restores_the_base`：曝光补偿的滑条发送 `ValueChange(0.5)` 后，该行文字以 ` •` 结尾，颜色为 `ACCENT`；激活"重置为此档"后，`custom == false`，所有行都没有标记。
  - `eye_adaptation_switch_shows_its_own_state`：把 `vsync` 设为 false、曝光适应设为 true，曝光适应开关显示为开。
  - `hovering_a_row_shows_its_description`。
  - `tabs_switch_the_visible_rows`：默认显示"光照与阴影"的 2 行；切到"后处理"后显示 7 行。
- [ ] **Step 2: 运行确认失败**：`cargo test -p voxel-player --test inventory_input shader_settings`
- [ ] **Step 3: 实现。**
- [ ] **Step 4: 运行确认通过**：`cargo test --workspace`，现有设置页测试不变、全部通过。
- [ ] **Step 5: 提交**（须经用户许可）：`feat(settings): add the shader settings screen`

### Task 8: 实机校准、截图与帧时间

**Files:**
- Modify：
  - `crates/voxel-game/examples/scenery/main.rs`：新增 `cave` 机位
  - 涉及校准的常量：`environment/exposure.rs`、`options/post.rs`、三个 `.mcmeta`
  - spec 的"效果"和"开销"两节

- [ ] **Step 1: 新增洞穴机位。**
  - 在参考种子上手动找一个洞穴口，把坐标写进 `scenery` 机位表，并在注释里说明选点理由。
  - 世界加载完成后，在机位旁边的地面上放一个火把，走 `voxel-world` 现有的方块编辑入口，就是玩家放置方块时用的那个。
- [ ] **Step 2: 全量检查**：
  - `cargo test --workspace`；
  - `cargo test --workspace -- --ignored`；
  - `pre-commit run --all-files`。
- [ ] **Step 3: 截图。**
  - 四档各跑一次：`cargo run --release -p voxel-game --example scenery -- <out>/<tier> <tier>`。
  - 再跑一次夜景：`high` 档，`ticks = 18000`。
  - 检查：
    - 高档和极高档边缘稳定、没有拖影；手持物品转头时不拖影。
    - 近处纹素清晰；30% 锐化能补回 TAA 造成的模糊。
    - 泛光 50% 时，火把和太阳圆盘有溢光，白天的雪和天空不发糊。
    - 洞穴机位停留 3 s 后明显提亮，方块光照亮的墙也一起变亮，并且不过曝。
  - 校准时改了哪个常量，就写回 spec 对应的段落。
- [ ] **Step 4: 帧时间。** 用 `spawn` 示例 `comparison/` 里的 `RenderDiagnosticsPlugin` 测量，按机位取最后 120 帧的中位数。
  - 独显，原生 3200×2000：极高档每个机位不超过 16.7 ms。
  - 核显：用 `WGPU_POWER_PREF=low` 启动，并从日志 `terrain rendering on <adapter>` 确认跑在 Intel 上。低档与基线提交的 `low` 档（即原来的 `performance` 档）对比，差距在 ±2 ms 以内。
  - 记录快速飞行时的光场请求次数，确认眼睛取光没有引起额外的重新网格化。
  - **不达标时停下来报告数据，不要自行削减档位内容。**
- [ ] **Step 5: 写回 spec**：
  - 效果表：机位 × 档位，填截图路径和观察结果；
  - 开销表：机位 × 档位，填中位数；
  - 校准后的常量。
- [ ] **Step 6: 提交**（须经用户许可）：`docs(render): record shader tier shots and timings`
