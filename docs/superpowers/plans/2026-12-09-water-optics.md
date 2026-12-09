# 水体光学 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在现有水面着色之上，加入以下效果，全部可在光影设置的"水体"分页里配置：
- 法线贴图波纹；
- 折射；
- 屏幕空间反射；
- 焦散，从岸上看和潜到水下都有；
- 岸边泡沫。

**Architecture:**
- **场景颜色副本**：借用 Bevy 的透射阶段。
  - 半透明体素材质始终带极小的 `specular_transmission`，阶段类型是 `Transmissive`。
  - 中档及以上，世界摄像机挂 `ScreenSpaceTransmission { steps: 1 }`。Bevy 先把不透明场景拷进 `view_transmission_texture`，再画水面。
  - 没有这个组件的摄像机，Bevy 按 alpha 模式把材质放回 `Transparent3d`。所以低档只是不挂组件，材质、着色器和画面都与现在相同。
- **水面合成**：在体素片元着色器里完成。用 Bevy 已有的 `VIEW_TRANSMISSION_TEXTURE` 宏选路径，只有朝上的水面走光学路径。
- **水下焦散**：一个全屏 pass，排在水下衰减之前。

**Tech Stack:** Rust 2024，Bevy 0.20.1（`bevy::pbr::{ScreenSpaceTransmission, main_transmissive_pass_3d}`），WESL，Python 3（texgen）。

**Spec:** `docs/superpowers/specs/2026-12-09-water-optics-design.md`

## Global Constraints

- **遵守 `AGENTS.md`：**
  - 非平凡逻辑写英文注释，每个新函数写函数级注释。
  - 超过 3 个字段的结构体用 `typed-builder`。因此：
    - `VoxelFeatures` 加 `water` 后有 4 个字段，要加 `TypedBuilder`；
    - `ShaderOptions` 加 `water` 后有 5 个字段，也要加，`ShaderProfile::options` 改用 builder 构造。
  - 克隆 `Arc` 字段写 `Arc::clone(&x)`。
  - 测试只放在 `tests/` 或 `#[cfg(test)] mod tests` 里。
  - tracing 宏写完整路径，加普通格式化参数。
  - 操作写成持有所需上下文的结构体上的方法。
  - 着色器一律是 `.wesl`。
- **美术规则：** 法线贴图由 `tools/texgen` 生成，不手改 PNG。改了 Python 就跑 `ruff check tools/texgen`。
- **提交：**
  - 每个任务末尾的提交都要先取得用户明确许可；
  - 在 main 上提交，不开分支；
  - 提交前读 `.gitmessage` 按模板写，并跑 `pre-commit run --all-files`。
- **数值照抄 spec：**
  - 波纹：
    - `p = xz × 0.08`，`wind = time × 0.04`；
    - 三个尺度：中 `p + wind` 权重 1.0；小 `4p − 2·wind` 权重 0.45；大 `0.25p − 0.5·wind` 权重 1.2；
    - `RIPPLE_STRENGTH = 0.12`；
    - 一个像素覆盖超过 2 个纹素时，该尺度淡出；
    - 贴图存朝上法线的 xz 分量，`normalize(vec3(s.x, 1, s.y))`，不取反。焦散用同一约定。
  - 折射：
    - `offset = (rippled − normal).xz × REFRACTION / (3 + distance) × smoothstep(0.5, 1.5, path)`，`REFRACTION = 0.06`；
    - `uv = frag_coord.xy / textureDimensions(view_transmission_texture)`；
    - 偏移处的深度比水面近，或重建点高于水面，就退回原 `uv`。
  - 泡沫：
    - `threshold = mix(0.6, 1.2, B(xz × 0.02))`；
    - `foam = pow2(saturate((threshold − dy) / threshold)) × (0.4 + 0.6 × sky_light)`；
    - `FOAM = (0.9, 0.95, 1.05)`。
  - 合成：
    - `surface` 为直通 alpha，先过雾；
    - `bed = (1−F)(1−a)·T·copy(uv')·(1 + caustics)`，不再过雾；
    - 输出 `vec4(fogged.rgb · fogged.a + bed, 1)`。
  - SSR：
    - 步数：高档 16、极高档 24；
    - 起点沿波纹法线外推 `0.05 + 0.02 × 距离`；
    - 首步 0.5 格，每步 ×1.6，抖动 `0.75 + 0.5 × IGN`；
    - 命中条件：深度差 `< 步长 × 1.5 + 0.5`；命中后二分 4 次；
    - 可信度：边缘 10% 淡出，64 格后淡出，残差 > 1 格为 0。
  - 焦散：
    - 图案在 `xz × 0.10 + wind` 和 `xz × 0.075 − wind` 两个尺度上取散度；
    - `CAUSTICS = 0.6`；
    - `slant = 1 / max(to_sun.y, 0.1)`。
  - 档位：
    - 水体光学和焦散：低档关，中、高、极高开；
    - 反射：低、中为天空，高为 `Low`（16 步），极高为 `High`（24 步）。
- **透射只由摄像机组件开关：**
  - 半透明体素材质（地形和物品）的透射标记写死，不随选项变。
  - 绝不能出现"摄像机有组件、材质不透射"：那时 24 号绑定是全零后备纹理，光学路径画出黑水。
- **兼容：**
  - `VoxelFeatures::default()` 的 `water` 为 `{ caustics: true, ssr_steps: 24 }`，与其他特性一样默认全开。这两个宏只在光学路径里起作用，没有组件的独立场景和 GPU 测试不受影响。
  - `ShaderOptions` 的设置文件缺 `water` 键时取低档。
- **GPU 测试的约定（任务 3–6）：**
  - 光学测试的图像至少 256×256，单采样和 `Msaa::Sample4` 视图都跑；
  - 除了晃动测试，时间冻结：`TimeUpdateStrategy::ManualDuration(Duration::ZERO)`；
  - 太阳不放在摄像机的镜面方向上；
  - 测试摄像机不是 HDR，测量区域的亮度要远离 0 和 1。
- **运行环境：** 窗口截图和实机测试在当前桌面上跑，这是用户的偏好，优先于 AGENTS.md 第 16 条。文档用简体中文，代码注释用英文。

## Review Focus

1. **运行中切换"水体光学"**（低 ↔ 中）。
   - 期望：
     - 水和玻璃始终可见，不出黑水，不出 wgpu 验证错误；
     - 切换时所有体素管线重新特化一次，可能有一次卡顿，与其他选项相同；
     - 切回低档后，摄像机上不残留 `ScreenSpaceTransmission`。
   - 测试：任务 2 `water_options_follow_presets_and_toggles`；任务 3 `optics_toggle_keeps_water_visible`。
2. **天空和空气透视的先后**：Bevy 的 `render_sky` 只排在透明 pass 之前，与透射 pass 没有先后。
   - 期望：天空一定在副本之前画完，不会盖住地平线附近的水面。
   - 测试：任务 2 扩展 `late_background_pass_precedes_attenuation`，断言 sky → 透射 pass 的边存在。
3. **水面前面有玻璃，水面和玻璃在同一网格里**。
   - 期望：
     - 前面的玻璃照常叠在水面上；
     - 后面的玻璃在折射里看不到，这是已知取舍；
     - 不出现黑块，也不出现重复叠加。
   - 测试：任务 3 `glass_in_front_of_water_still_blends`，玻璃和水面放在同一个网格里。
4. **摄像机穿过水面**（入水、出水）。
   - 期望：
     - 衰减和水下焦散只在 `underwater` 视图上运行；
     - 透射阶段里的水和玻璃也被水下标记 `WaterSwitch` 覆盖，水下看到的半透明物体与现在一致。
   - 测试：
     - 任务 3 `blends_only_water_in_front_of_visible_geometry_with_optics`：现有测试在挂组件时再跑一遍；
     - 任务 6 `underwater_caustics_only_below_the_surface`。
5. **中档的水颜色不变**：光学路径的雾必须只作用于水面本身，湖床已经在不透明 pass 里雾过。
   - 期望：没有偏移、没有焦散时，光学路径与混合路径逐像素一致。
   - 测试：任务 3 `bed_depth_contrast(true)` 用与关闭时相同的期望值；`optics_match_blending_without_ripples` 在有雾时比较两条路径。

---

### Task 1: 水面法线贴图与材质绑定

**Files:**
- Modify：
  - `tools/texgen/misc.py`：新增 `water_normal()`；
  - `tools/texgen/texgen.py`：`"environment"` 写入 `water_normal`；
  - `crates/voxel-render/src/water/mod.rs`：`WaterNormals`；
  - `crates/voxel-render/src/material/mod.rs`：绑定 112、113，`VoxelBindings.normals`，`VoxelMaterials::create`；
  - `crates/voxel-render/src/water_optics.wesl`：声明绑定 112、113；
  - `crates/voxel-render/src/lib.rs`：导出 `WaterNormals`，并像 `fog_layers.wesl` 一样注册 `water_normals.wesl` 着色器库。
- Create：
  - `assets/content/assets/horizon/textures/environment/water_normal.png`，由 texgen 生成；
  - `assets/content/assets/horizon/textures/environment/water_normal.png.meta`，手写；
  - `crates/voxel-render/src/water_normals.wesl`。

**Interfaces:**
- Produces：

  ```rust
  /// The tileable ripple normal map: RG = 0.5 + 0.5·n.xz, B = height. Its `.meta` file makes
  /// every load, including the content pack's folder load, linear with a repeating sampler.
  #[derive(Clone, Resource, ExtractResource)]
  pub struct WaterNormals(pub Handle<Image>);
  impl WaterNormals {
      pub const PATH: &str = "content/assets/horizon/textures/environment/water_normal.png";
  }
  // VoxelExt: #[texture(112)] #[sampler(113)] #[builder(default)] pub water_normal: Handle<Image>
  ```

  `water_normals.wesl` 不声明绑定，贴图和采样器都作为参数传入，所以材质和水下焦散 pass 可以共用：

  ```wgsl
  fn water_ripples(normals: texture_2d<f32>, normals_sampler: sampler, position: vec3<f32>,
                   normal: vec3<f32>, footprint: f32, time: f32) -> vec3<f32>
  fn caustic_pattern(normals: texture_2d<f32>, normals_sampler: sampler, xz: vec2<f32>, time: f32) -> f32
  fn foam_height(normals: texture_2d<f32>, normals_sampler: sampler, xz: vec2<f32>) -> f32   // B at xz × 0.02
  ```

  - 所有采样都用 `textureSampleLevel(..., 0.0)`，因为调用处在非一致控制流里。
  - `water_optics.wesl` 在材质组声明 `water_normal`（112）和 `water_normal_sampler`（113），与 111 号的 `sky_light` 放在一起。

- [ ] **Step 1: 实现 `misc.water_normal()`。**
  - 返回 128×128 的 `Image`。
  - 高度场：
    - 用 `Field(random.Random(62), [(4,4,.45),(8,8,.3),(16,16,.15),(32,32,.1)], 128, 128)` 叠加；
    - `Field` 按周期取模，所以可以无缝平铺。
  - 法线：
    - 中心差分取 `(h[x−1] − h[x+1], 2/strength, h[y−1] − h[y+1])` 再归一化，邻居按 128 取模；
    - `strength` 选一个让平均倾斜约 0.3 的常数。
  - 写成 `R = 0.5 + 0.5·n.x`、`G = 0.5 + 0.5·n.z`、`B = h`、`A = 255`。
  - 然后 `texgen.py` 的 `"environment"` 加上 `"water_normal": misc.water_normal()`。

- [ ] **Step 2: 生成并检查。**

  ```
  python3 tools/texgen/texgen.py
  ruff check tools/texgen
  python3 -c "import sys; sys.path.insert(0,'tools/texgen'); import misc; im=misc.water_normal(); assert (im.w,im.h)==(128,128); \
  px=lambda x,y: im.get(x,y); \
  assert max(abs(px(0,y)[c]-px(127,y)[c]) for y in range(128) for c in (0,1,2))<40; \
  assert max(abs(px(x,0)[c]-px(x,127)[c]) for x in range(128) for c in (0,1,2))<40; \
  mean=lambda c: sum(px(x,y)[c] for x in range(128) for y in range(128))/128**2/255; \
  assert abs(mean(0)-0.5)<0.03 and abs(mean(1)-0.5)<0.03; print('ok')"
  ```

  - 预期：打印 `ok`，且 `git status` 只多出 `water_normal.png`，其他纹理没有变化。
  - 边缘差 < 40 的意思是：首尾两列（行）的差值和图内相邻像素在同一量级，不是精确相等。
  - R、G 均值接近 0.5，说明法线没有整体倾斜。

- [ ] **Step 3: 写失败测试** `water_normals_load_linear_and_repeating`，放在 `water/mod.rs` 的 `#[cfg(test)] mod tests`。
  - App 用 `MinimalPlugins`、`AssetPlugin { file_path: <仓库>/assets }`、`ImagePlugin::default()`。
  - `load(WaterNormals::PATH)` 后反复 `update`，直到加载完成。
  - 断言：
    - `texture_descriptor.format == TextureFormat::Rgba8Unorm`，不是 `Rgba8UnormSrgb`；
    - `sampler` 是 `ImageSampler::Descriptor`，三个方向都是 `Repeat`，放大、缩小都是 `Linear`。
  - 运行 `cargo test -p voxel-render water_normals_load`。预期失败：还没有 `.meta`，读出 sRGB。

- [ ] **Step 4: 实现。**
  - **`water_normal.png.meta`**：`ImageLoader` 的设置，内容为：
    - `is_srgb: false`；
    - `sampler: Descriptor(...)`，`address_mode_u/v/w: Repeat`，`mag_filter`、`min_filter`、`mipmap_filter` 都是 `Linear`。
    - 为什么必须写在 `.meta` 里：内容包由 `load_folder("content")` 按默认设置整体加载，之后再传加载设置会被忽略（见 `environment/sky.rs` 月相图的注释）；而 sRGB 决定纹理格式，事后改采样器补救不了。
    - 先让 Bevy 生成一份默认 meta，再改这几项，确保格式版本和字段名与 0.20.1 一致。
  - **`VoxelMaterials::create`**：
    - 新增参数 `assets: Res<'_, AssetServer>`；
    - 用 `WaterNormals(assets.load(WaterNormals::PATH))` 得到句柄，经 `VoxelBindings.normals` 传给 `VoxelExt.water_normal`；
    - 和其他资源一起 `insert_resource`。
  - **`WaterPlugin`**：加 `ExtractResourcePlugin::<WaterNormals>`。
  - **`water_normals.wesl`**：先只写 `foam_height` 和两个常量 `RIPPLE_SCALE = 0.08`、`WIND = 0.04`，任务 3、6 再补另外两个函数。

- [ ] **Step 5: 运行，确认通过。**

  ```
  cargo test -p voxel-render
  cargo test -p voxel-render --test water_volume -- --ignored
  ```

  预期：全部通过。新绑定只是声明，没有被读取，画面不变。

- [ ] **Step 6: 提交**（须经用户许可）。提交信息：`feat(render): add a tileable water normal map`

---

### Task 2: 水体选项、档位、设置页、透射阶段与排序

**Files:**
- Create：
  - `crates/voxel-render/src/options/water.rs`；
  - `crates/voxel-render/src/water/caustics.rs`：本任务只写 `WaterCaustics` 组件。
- Modify：
  - `crates/voxel-render/src/options/{mod.rs, catalog.rs, profile.rs}`；
  - `crates/voxel-render/src/material/mod.rs`：`WaterFeatures`、`VoxelFeatures` builder、着色器宏、透射标记；
  - `crates/voxel-render/src/pipeline/mod.rs`：`Deferred`、`DeferredDepth` 改为 `.before(main_transmissive_pass_3d)`；
  - `crates/voxel-render/src/water/transparency.rs`：`WaterPassOrder`；
  - `crates/voxel-render/src/lib.rs`：导出；
  - `crates/voxel-player/src/settings/shaders/present.rs`；
  - `assets/content/assets/horizon/lang/{en_us,zh_cn}.json`。
- Test：
  - 上述文件的 `#[cfg(test)] mod tests`；
  - `crates/voxel-player/tests/inventory_input/shader_settings.rs`；
  - 整个 `water_volume` GPU 套件。

**Interfaces:**
- Produces：

  ```rust
  // options/water.rs
  #[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)] #[reflect(Default)]
  pub enum WaterReflections { #[default] Sky, Low, High }        // impl Choices
  impl WaterReflections { pub const fn steps(self) -> u32 }     // 0 / 16 / 24

  #[derive(Clone, Copy, Debug, PartialEq, Reflect)] #[reflect(Default)]
  pub struct WaterOptions { pub detail: bool, pub caustics: bool, pub reflections: WaterReflections }
  // Default = ShaderProfile::Low.options().water
  impl WaterOptions {
      /// Gives `camera` the scene color copy and caustics these options need; unchanged
      /// components are left untouched.
      pub(crate) fn apply_camera(&self, camera: Entity, transmission: Option<&ScreenSpaceTransmission>,
                                 caustics: Option<&WaterCaustics>, commands: &mut Commands<'_, '_>);
  }

  // water/caustics.rs
  #[derive(Clone, Copy, Component, Debug, Default, ExtractComponent, PartialEq)]
  #[extract_app(RenderApp)]   // 与 LightShafts 相同
  pub struct WaterCaustics;

  // material/mod.rs
  #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Reflect)]
  pub struct WaterFeatures { pub caustics: bool, pub ssr_steps: u32 }   // Default: { true, 24 }
  // VoxelFeatures { emission, exposure, fog, water }：TypedBuilder
  impl<M> LayerMaterials<M> { pub fn set_features(...) }   // 由 pub(crate) 改成 pub，GPU 测试要调用
  ```

  - `ShaderOptions` 新增 `pub water: WaterOptions`，并加 `TypedBuilder`。
  - 值目录新增 `WaterDetail`、`WaterCaustics`、`WaterReflections`，`ShaderOption::ALL` 变为 19 项。

- [ ] **Step 1: 写失败测试。**
  - `profile.rs` 的 `profiles_match_the_spec_table` 加三列 `(detail, caustics, reflections)`：
    - 低：`(false, false, Sky)`；
    - 中：`(true, true, Sky)`；
    - 高：`(true, true, Low)`；
    - 极高：`(true, true, High)`。
  - `options/mod.rs` 新增 `water_features_need_detail`：
    - `detail = false, caustics = true, reflections = High` 时，`features().water == WaterFeatures { caustics: false, ssr_steps: 0 }`；
    - `detail = true` 时为 `{ caustics: true, ssr_steps: 24 }`。
  - `options/mod.rs` 新增 `water_options_follow_presets_and_toggles`，沿用 `shafts_follow_the_option` 的 App 写法：
    - 低档：摄像机既没有 `ScreenSpaceTransmission` 也没有 `WaterCaustics`；
    - 切到中档：两者都有，`ScreenSpaceTransmission.steps == 1`；
    - 只关焦散：只剩 `ScreenSpaceTransmission`；
    - 切回低档：两者都没有；
    - 选项不变的帧里，两个组件的 `is_changed()` 都为假。
  - `catalog.rs`：`every_option_round_trips` 自动覆盖新项。另外断言 `WaterReflections` 设 `Index(4)` 时回绕到 `Low`，与其他选项的取模行为一致。
  - `transparency.rs` 扩展 `late_background_pass_precedes_attenuation`：
    - 再登记一个 `main_transmissive_pass_3d` 的替身；
    - 断言 build pass 加了 sky → 透射 pass、sky → 衰减两条边。
  - `shader_settings.rs` 新增 `water_tab_shows_three_rows`：按下 "Water tab" 后，`shown_rows == 3`。

- [ ] **Step 2: 运行，确认失败。**

  ```
  cargo test -p voxel-render
  cargo test -p voxel-player --test inventory_input shader_settings
  ```

  预期：编译失败，`WaterOptions` 等类型还不存在。

- [ ] **Step 3: 选项与设置页。**
  - **`features()`**：`water = WaterFeatures { caustics: detail && caustics, ssr_steps: if detail { reflections.steps() } else { 0 } }`。
  - **`apply_changes`**：
    - 摄像机查询再加 `Option<&ScreenSpaceTransmission>, Option<&WaterCaustics>`；
    - 在 `apply_shafts` 旁边调用 `options.water.apply_camera(...)`；
    - 如果查询元组触发 `type_complexity`，就把这几项收进一个 `#[derive(QueryData)]`。
  - **`apply_camera`**：
    - 比较 `transmission.map(|t| t.steps)` 和想要的 `Some(1)` 或 `None`，以及 `caustics.is_some()` 和想要的值；
    - 不同才插入或移除；插入写 `ScreenSpaceTransmission { steps: 1, ..default() }`；
    - 有变化时记一条 `tracing::info!("camera {} water optics now {:?}", camera, self)`。
  - **设置页**：
    - `ShaderCategory::Water`，排在 `Atmosphere` 和 `Post` 之间，`ALL` 变为 4 个；
    - 三项的 `category()` 返回 `Water`；
    - 选项键：`settings.shader.water_detail`、`settings.shader.water_caustics`、`settings.shader.water_reflections`，后者的选项有 `.sky`、`.low`、`.high`。
  - **语言文件**（zh_cn / en_us）：
    - 分类名：`settings.shader.category.water` 为 "水体" / "Water"；
    - 水体光学："水体光学" / "Water optics"，说明为"波纹、折射和岸边泡沫。焦散和屏幕空间反射都需要开着它。" / "Ripples, refraction and shore foam. Caustics and screen-space reflections need it on."；
    - 焦散："焦散" / "Caustics"，说明为"阳光穿过波纹在浅水湖床和水下物体上形成的亮纹。" / "Bright patterns rippled sunlight casts on shallow beds and underwater surfaces."；
    - 反射："水面反射" / "Water reflections"，选项为"天空 / 低 / 高"和 "Sky / Low / High"，说明为"低、高两档会反射屏幕上可见的地形，步数越多越准、开销越大。" / "Low and High mirror terrain visible on screen; more steps are more accurate and cost more."。

- [ ] **Step 4: 材质与排序。**
  - **`VoxelBindings::material`**：
    - `AlphaMode::Blend` 的基础材质设 `specular_transmission: f32::MIN_POSITIVE`，其他为 0；
    - 注释写明：这只是把材质送进透射阶段，没有组件的摄像机会按 alpha 模式放回 `Transparent3d`；它必须始终开着，否则有组件的摄像机会读到全零的后备副本。
  - **`specialize`**：
    - 从片元宏里删掉 `STANDARD_MATERIAL_SPECULAR_TRANSMISSION` 和 `STANDARD_MATERIAL_DIFFUSE_OR_SPECULAR_TRANSMISSION`；
    - 注释写明：PBR 不该为这个标记多算环境光和透射采样。
  - **`apply_features`**：
    - `water.caustics` 时加 `VOXEL_WATER_CAUSTICS`；
    - `ssr_steps > 0` 时只给片元阶段推 `ShaderDefVal::UInt("VOXEL_WATER_SSR_STEPS".into(), ssr_steps)`。
  - **`pipeline/mod.rs`**：`(Deferred, DeferredDepth)` 的 `.before(main_transparent_pass_3d)` 改为 `.before(main_transmissive_pass_3d)`。
  - **`WaterPassOrder`**：
    - 衰减改为 `.before(main_transmissive_pass_3d)`；`select_for_view::<false>` 仍然 `.after(main_transparent_pass_3d)`；
    - 仍然收集 `main_transparent_pass_3d` 的全部前驱，但排除衰减、焦散（任务 6 加入）和 `main_transmissive_pass_3d` 本身；
    - 对每个前驱加两条边：到衰减、到 `main_transmissive_pass_3d`；
    - 模块注释和 `WaterSwitch` 的注释写明：
      - Bevy 的 `render_sky` 只排在透明 pass 之前，所以必须由这里把它排到副本之前；
      - 水下标记现在覆盖透射和透明两个阶段。

- [ ] **Step 5: 运行，确认通过。**

  ```
  cargo test --workspace
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test -p voxel-render --test water_volume -- --ignored
  ```

  - 预期：全部通过。GPU 套件不挂组件，材质虽然标记了透射，仍被放回 `Transparent3d`，这证明低档不变。
  - 此时着色器还没有光学路径。在游戏里看一眼中档：水和玻璃仍然可见，天空没有盖住水面，水下画面与之前相同。

- [ ] **Step 6: 提交**（须经用户许可）。提交信息：`feat(render): add water options and route translucency through transmission`

---

### Task 3: 波纹、折射与光学合成

**Files:**
- Create：
  - `assets/shaders/water_refraction.wesl`；
  - `crates/voxel-render/tests/water_volume/optics.rs`。
- Modify：
  - `crates/voxel-render/src/water_normals.wesl`：`water_ripples`；
  - `assets/shaders/water_above.wesl`：两条路径；
  - `assets/shaders/voxel.wesl`：光学路径的雾和合成；
  - `crates/voxel-render/tests/water_volume/{main.rs, above.rs}`。

**Interfaces:**
- Consumes：
  - `WaterFeatures`、`LayerMaterials::set_features`、排序（任务 2）；
  - `water_normal` 绑定（任务 1）。
- Produces：

  ```wgsl
  // water_refraction.wesl
  struct RefractedBed { uv: vec2<f32>, depth: f32 }   // depth: reverse-Z prepass depth at uv, 0 for sky
  fn refracted_bed(frag_coord: vec4<f32>, position: vec3<f32>, rippled: vec3<f32>,
                   normal: vec3<f32>, distance: f32, path: f32) -> RefractedBed
  // water_above.wesl
  struct WaterShade { surface: vec4<f32>, bed: vec3<f32> }   // straight-alpha surface; bed light, already fogged
  fn water_above(color, frag_coord, position, normal, sky_light, lamp, exposure_scale, foam: f32) -> WaterShade
  ```

  - 混合路径的 `bed` 为 0，`surface` 与现在的返回值相同。
  - `voxel.wesl` 的调用暂时传 `foam = 0.0`。

  测试框架（`main.rs`）新增：

  ```rust
  impl Scene {
      /// Gives every view the scene color copy, or takes it away, and compiles `features`
      /// into the voxel materials.
      fn water_optics(&mut self, on: bool, features: WaterFeatures);
      /// Moves every view to (0, height, 0), looking down -Y with screen up toward -Z.
      fn look_down(&mut self, height: f32);
  }
  ```

  光学测试用 `Scene::new(&[View::Dry, View::Perspective(Msaa::Sample4, 0.1)], UVec2::splat(256))`，再 `submerge(false)`。

- [ ] **Step 1: 写失败测试**（`optics.rs`）。
  - `refraction_sways_deep_beds_only`：
    - 只有这个测试用 `ManualDuration(Duration::from_millis(250))`。
    - 布置：
      - `look_down(6.0)`；
      - 水面是朝上的水面四边形，位于 y = 0，16×16；
      - 湖床由交替的白条和 `DIM` 条组成，每条宽 1 格：左半边在 y = −3，右半边在 y = −0.5；
      - 太阳亮度 0，`water_optics(true, ..)`。
    - 隔一帧读回两次。断言：
      - 左半边（深水）最大逐像素变化 > 0.05；
      - 右半边（浅水）最大变化 < 左半边的 0.3 倍。
  - `refraction_ignores_things_in_front_of_the_surface`：
    - 同样布置，时间冻结，再在左半边中心立一根红色不透明柱子，从 y = −3 到 y = 2，0.5 格宽。
    - 断言：柱子投影外 3 像素以上的水面像素，没有一个满足 `r > max(g, b) + 0.1`。
  - `glass_in_front_of_water_still_blends`：
    - 湖床换成均匀的 `PLAIN`，在 y = −3。
    - 在**同一个**半透明网格里放朝上的水面（y = 0）和红色玻璃面（y = 1，盖住左半边）。
    - 两个面按 `voxel-mesh` 的 `sort_back_to_front`（`buffers.rs`）对摄像机位置排好序，与游戏里的网格一致。
    - 在玻璃覆盖区取 16×16 像素的平均值：
      - 光学开和关时都满足 `r > g + 0.05`；
      - 开、关两次的平均值相差 < 0.05。
  - `optics_toggle_keeps_water_visible`：
    - 对 `deeper_beds_show_through_less` 的场景，光学关 → 开 → 关；
    - 每次切换后的读回中，中心像素都不是背景色，也不接近黑色。
  - `optics_match_blending_without_ripples`：
    - 水面是朝向摄像机的竖直面，没有波纹，所以也没有偏移；
    - 写入较浓的霾（参照 `fog.rs` 的 `write_fog`），湖床 8 格深；
    - 光学开、关时中心像素相差 < 0.01。这证明雾没有重复作用在湖床上。
  - `above.rs`：把 `deeper_beds_show_through_less` 的主体抽成 `fn bed_depth_contrast(optics: bool)`，两个 `#[test]` 分别以 `false`、`true` 调用。光学开时，期望值与关时相同，容差仍为 0.012。
  - `main.rs`：新增 `blends_only_water_in_front_of_visible_geometry_with_optics`，复用现有测试的主体，只是先 `water_optics(true, ..)`。

- [ ] **Step 2: 运行，确认失败。**

  ```
  cargo test -p voxel-render --test water_volume optics -- --ignored
  ```

  预期：`refraction_sways_deep_beds_only` 失败，因为现在水面没有偏移，变化为 0。

- [ ] **Step 3: 着色。**
  - **`water_ripples`**：
    - `normal.y < 0.5` 时返回 `normal`；
    - 三个尺度采样，`n.xz = rg × 2 − 1`；
    - 每个尺度的纹素边长 `texel = 1 / (128 × 0.08 × scale)`，`fade = saturate(texel × 2 / footprint − 1)`；
    - 累加 `weight × fade × n.xz`，乘 `RIPPLE_STRENGTH` 得到 `s`，返回 `normalize(vec3(s.x, 1, s.y))`。
  - **`refracted_bed`**：
    - 按 Global Constraints 的公式计算偏移；
    - `uv' = frag_coord.xy / textureDimensions(view_transmission_texture) + offset`，截到 `[0, 1]`；
    - 读 `uv'` 对应像素的 `prepass_depth`。下列情况退回原 `uv`：
      - 深度比 `frag_coord.z` 大（更近）；
      - 由该深度重建的点 `y > position.y`；
    - 返回 `uv` 和它的深度。
  - **`water_above`**：
    - 光学路径的条件：`@if(VIEW_TRANSMISSION_TEXTURE)`，并且 `normal.y > 0.5`。侧面仍走混合路径。
    - 光学路径：
      - 用 `water_ripples` 求法线，`path` 照旧；
      - 用 `refracted_bed` 求 `uv'`，再用 `uv'` 处的深度重算 `through`；
      - `surface` 的写法与混合路径相同，只是用波纹法线；
      - `bed = entering × through × textureSampleLevel(view_transmission_texture, view_transmission_sampler, uv', 0.0).rgb`，`caustics` 暂取 0。
    - 混合路径保留现在的代码，一字不改，`bed = 0`。
    - `view_transmission_texture`、`view_transmission_sampler` 的 import 都放在 `@if(VIEW_TRANSMISSION_TEXTURE)` 下。
  - **`voxel.wesl`**：
    - 调用处补上 `foam` 参数，传 `0.0`；
    - `out.color = apply_fog(shade.surface, ...)`；
    - 然后在 `@if(VIEW_TRANSMISSION_TEXTURE)` 下，对 `water && is_front` 的面写 `out.color = vec4(out.color.rgb × out.color.a + shade.bed, 1.0)`；
    - 注释写明：副本里的湖床已经雾过，所以不再过雾；这与混合时目标里的湖床完全对应。

- [ ] **Step 4: 运行，确认通过。**

  ```
  cargo test -p voxel-render --test water_volume -- --ignored
  ```

  - 预期：全部通过。
  - 然后实机开中档，看溪流和浅湖：
    - 湖床随波纹轻轻晃动，岸边不错位；
    - 水的颜色深浅与低档相同。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`feat(render): refract water beds through a scene color copy`

---

### Task 4: 岸边泡沫

**Files:**
- Create：`assets/shaders/water_foam.wesl`
- Modify：`assets/shaders/voxel.wesl`、`assets/shaders/water_above.wesl`
- Test：`crates/voxel-render/tests/water_volume/optics.rs`

**Interfaces:**
- Consumes：`foam_height`（任务 1），`water_above(..., foam)`（任务 3）。
- Produces：

  ```wgsl
  // 0..1 foam cover of an upward water face at `position`; 0 off the optics path and on side faces.
  fn foam_cover(position: vec3<f32>, normal: vec3<f32>, frag_coord: vec4<f32>, sky_light: f32) -> f32
  ```

- [ ] **Step 1: 写失败测试** `shallow_shores_foam_white`。
  - 布置：
    - `look_down(6.0)`，光学开，时间冻结；
    - 湖床为 `DIM` 纹理：左半边在 y = −3，右半边在 y = −0.3；
    - 太阳从斜上方照来（`aim_sun(Vec3::new(1., −1., 0.), Vec3::Z)`），镜面高光不落在画面里。
  - 断言：
    - 各取两半中心的 16×16 像素平均；
    - 右半边的亮度比左半边高 0.15 以上；
    - 右半边的 `max − min` 通道差小于左半边，也就是更接近白色；
    - 光学关时，两边亮度差 < 0.05：泡沫只在光学路径上出现。

- [ ] **Step 2: 运行，确认失败。**

  ```
  cargo test -p voxel-render --test water_volume shallow_shores -- --ignored
  ```

- [ ] **Step 3: 实现。**
  - **`foam_cover`**：
    - 只在 `@if(VIEW_TRANSMISSION_TEXTURE)` 并且 `@if(DEPTH_PREPASS)` 时计算，其余返回 0；`normal.y < 0.5` 也返回 0；
    - 阈值的 B 通道用 `foam_height(water_normal, water_normal_sampler, position.xz)`；
    - 由 `prepass_depth` 和 `position_ndc_to_world` 重建湖床，`dy = position.y − bed.y`；
    - 深度为 0（天空）时 `dy` 取很大的值；
    - 其余按 Global Constraints 的公式计算。
  - **`voxel.wesl`**：
    - 在把 `texel` 交给 PBR 之前，对 `water && is_front` 的面：
      - `foam = foam_cover(...)`；
      - `texel.rgb = mix(texel.rgb, FOAM, foam)`；
      - `texel.a = mix(texel.a, 1, foam)`；
    - 把 `foam` 传给 `water_above`。
  - **`water_above` 光学路径**：`surface` 里的天空反射项乘 `1 − foam`，高光不变。

- [ ] **Step 4: 运行，确认通过。**

  ```
  cargo test -p voxel-render --test water_volume -- --ignored
  ```

  然后实机看海岸、湖岸：泡沫是破碎的，阴影里变暗，夜里不发白。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`feat(render): foam shallow water along the shore`

---

### Task 5: 屏幕空间反射

**Files:**
- Create：`assets/shaders/water_reflection.wesl`
- Modify：`assets/shaders/water_above.wesl`
- Test：`crates/voxel-render/tests/water_volume/optics.rs`

**Interfaces:**
- Consumes：`VOXEL_WATER_SSR_STEPS`（任务 2）。
- Produces：

  ```wgsl
  // Light the rippled surface at `position` mirrors toward the eye: screen-space hits fading
  // into the sky reflection, or the sky alone without VOXEL_WATER_SSR_STEPS.
  fn water_reflection(position: vec3<f32>, rippled: vec3<f32>, eye: vec3<f32>,
                      frag_coord: vec4<f32>, sky_light: f32) -> vec3<f32>
  ```

- [ ] **Step 1: 写失败测试** `ssr_mirrors_a_wall_and_falls_back_to_sky`。
  - 布置：
    - 光学测试的两个视图，都放在 `(0, 2, 10)`，看向 `(0, 0, −10)`；时间冻结；
    - 水面是朝上的水面四边形，位于 y = 0，40×40；
    - `PLAIN` 湖床在 y = −4；
    - z = −10 处立一面红色不透明墙，宽 20，y 从 0 到 8；
    - 太阳亮度 0，用 `fog.rs` 的纯色环境贴图当天空。
  - 采样像素：`Camera::world_to_viewport` 投影镜像点 `(0, −3, −10)`。
  - 断言：
    - `ssr_steps = 16`：该像素满足 `r > g + 0.05`；
    - 移走墙：该像素的 `|r − g| < 0.02`，退回灰色天空；
    - `ssr_steps = 0` 且墙在：水面像素与"`ssr_steps = 16`、墙移走"那一帧逐像素相差 < 0.01。比较的是墙投影以外、地平线以下的所有像素。时间冻结，所以波纹在两帧里相同；SSR 的抖动在没有命中时不影响结果。

- [ ] **Step 2: 运行，确认失败。**

  ```
  cargo test -p voxel-render --test water_volume ssr_mirrors -- --ignored
  ```

- [ ] **Step 3: 实现 `water_reflection`。**
  - **天空反射**：
    - 沿用现有写法：`sky_color(reflect(−eye, rippled))`，y 取绝对值，乘 `sky_light²`；
    - 不乘 Fresnel，由调用方乘。
  - **SSR**（`@if(VOXEL_WATER_SSR_STEPS)`）：
    - 在视图空间里步进，按 spec "屏幕空间反射"一节和 Global Constraints 的数值；
    - 抖动用 `interleaved_gradient_noise(frag_coord.xy, globals.frame_count)`；
    - 屏幕坐标与折射相同，以 `textureDimensions(view_transmission_texture)` 为准；
    - 场景深度：
      - 读 `prepass_depth(vec4(pixel, 0, 0), 0u)`，MSAA 下读第 0 个采样；
      - 换成视图深度的写法与 `shaft_depth.wesl` 的 `view_depth` 相同，直接 import 它；
    - 命中色：`textureSampleLevel(view_transmission_texture, ..., hit_uv, 0.0)`；
    - 结果：`mix(sky, hit, confidence)`。
  - **`water_above` 光学路径**：用 `water_reflection` 替换天空反射。低档路径不变。

- [ ] **Step 4: 运行，确认通过。**

  ```
  cargo test -p voxel-render --test water_volume -- --ignored
  ```

  然后实机开高档，看 `sea` 和 `snowy-lake` 机位：
  - 岸上的山和树有倒影；
  - 屏幕边缘的倒影平滑淡出，没有硬边；
  - 倒影不会随抖动闪烁，TAA 之后应当稳定。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`feat(render): reflect on-screen terrain in water`

---

### Task 6: 焦散（从岸上看和水下）

**Files:**
- Create：
  - `assets/shaders/water_caustics.wesl`：`caustic_light`，库，没有绑定；
  - `assets/shaders/water_caustics_pass.wesl`：全屏 pass 的入口和 1 号组绑定。
- Modify：
  - `crates/voxel-render/src/water/caustics.rs`：pass；
  - `crates/voxel-render/src/water/{mod.rs, transparency.rs}`；
  - `crates/voxel-render/src/water_normals.wesl`：`caustic_pattern`；
  - `assets/shaders/water_above.wesl`。
- Test：`crates/voxel-render/tests/water_volume/optics.rs`

**Interfaces:**
- Consumes：
  - `WaterCaustics`（任务 2）；
  - `WaterNormals`（任务 1）；
  - `DayTime::shaft_strength`；
  - `CameraEnvironment.water_surface`。
- Produces：

  ```wgsl
  // Caustic brightening (≥ −1) at `point` under water whose surface lies at `surface_y`:
  // CAUSTICS × pattern × sun_visible × transmission(depth × slant), tinted by daylight.
  fn caustic_light(normals: texture_2d<f32>, normals_sampler: sampler, point: vec3<f32>,
                   surface_y: f32, pixel: vec2<f32>) -> vec3<f32>
  ```

  ```rust
  /// Fullscreen pass that multiplies the underwater scene by 1 + caustics, before attenuation.
  pub(super) struct CausticsPipeline { /* layouts, pipeline cache ids, fullscreen shader */ }
  impl CausticsPipeline {
      pub(super) fn register(render: &mut SubApp);
      fn draw(...);   // a Core3d system; WaterPassOrder orders it after all background producers
  }
  #[derive(ShaderType)] struct CausticsUniform { water_surface: f32 }
  ```

  - 字段超过 3 个时用 `TypedBuilder`。
  - 写法：
    - 网格视图绑定组的取法照抄 `ShaftsPipeline`；
    - 管线键必须带视图的 MSAA 采样数，画进 `ViewTarget::get_color_attachment()`。这一点与体积光不同：体积光在后处理阶段画进未采样的附件，这里在主 pass 里，同水下衰减 `WaterPipeline::draw`；
    - 混合：颜色 `src = Dst, dst = One, op = Add`，alpha `src = Zero, dst = One`。

- [ ] **Step 1: 写失败测试。**
  - `caustics_ripple_shallow_beds_in_sunlight`：
    - 布置：
      - `look_down(6.0)`，时间冻结；
      - 水面在 y = 0，`DIM` 湖床在 y = −2，让亮度远离 0 和 1；
      - 太阳从斜上方照来（`aim_sun(Vec3::new(1., −2., 0.), Vec3::Z)`），镜面高光不落在画面里；`DayTime { ticks: 6000, advance: false }`；
      - 光学开，焦散开或关。
    - 取湖床区域 96×96 像素（覆盖一个以上的焦散周期），断言：
      - 开焦散时的方差 > 关时的 2 倍；
      - 两者均值相差 < 5%；
      - 在 y = 10 处放一块 30×30 的黑色不透明板挡住太阳后，开、关焦散的结果逐像素相差 < 0.01。
  - `underwater_caustics_only_below_the_surface`：
    - 布置：
      - 水下视图 `View::Perspective(Msaa::Off, 0.1)` 和 `View::Perspective(Msaa::Sample4, 0.1)`，256×256，时间冻结；
      - 两个水区换成顶面在 y = 0 的盒子，`CameraEnvironment.water_surface = 0`；
      - 摄像机在 y = −1，看向 −Z；
      - z = −6 处立一面 `DIM` 墙，y 从 −6 到 4；
      - 太阳从斜上方照来，摄像机挂 `WaterCaustics`。
    - 断言：
      - 墙在 y < −0.5 的部分，一行像素的方差 > 无 `WaterCaustics` 时的 2 倍；
      - 墙在 y > 0.5 的部分，与无 `WaterCaustics` 时逐像素相差 < 0.01；
      - 改为 `DayTime { ticks: 18000 }`（夜里）后，与无组件时逐像素相差 < 0.01。

- [ ] **Step 2: 运行，确认失败。**

  ```
  cargo test -p voxel-render --test water_volume caustics -- --ignored
  ```

- [ ] **Step 3: 实现图案和光强。**
  - **`caustic_pattern`**：
    - 两个尺度 `q1 = xz × 0.10 + wind`、`q2 = xz × 0.075 − wind`；
    - 各取 `±ε`（ε 为一个纹素）处的 `rg × 2 − 1`，求 `∂n.x/∂x + ∂n.z/∂y` 的负值，即汇聚为正；法线约定与 `water_ripples` 相同；
    - 两者相加后截到 `[−1, 1]`。
  - **`caustic_light`**：
    - 用 `lights.directional_lights[0].direction_to_light` 求 `S`、`depth`、`slant`；
    - `depth ≤ 0` 时返回 0；
    - 阴影：
      - 用 `fetch_directional_shadow`；
      - 视图深度与 `sun_glint` 的取法相同；
      - 法线用 `to_light`，因为点在体积内没有面法线；
    - 结果乘 `daylight(point)`。
  - **`water_above`**：
    - 在 `@if(VOXEL_WATER_CAUSTICS)` 里，由 `uv'` 处的深度重建湖床点 `P`；
    - 用 `bed × (1 + caustic_light(...))` 替换 `bed`。

- [ ] **Step 4: 实现水下 pass。**
  - **`CausticsPipeline::register`**：
    - 加 `RenderStartup` 初始化，要 `.after(MeshPipelineSystems)`；
    - `draw` 放进 `Core3dSystems::MainPass`，`.after(ShaderStage::DeferredDepth)`，`.before(` 衰减系统 `)`。
  - **`WaterPassOrder`**：
    - 加 `caustics: TypeId`；
    - 收集前驱时排除焦散自己，避免自环；
    - 对每个前驱再加一条到焦散的边，让焦散在天空等背景之后运行；
    - `late_background_pass_precedes_attenuation` 再断言 sky → 焦散的边存在。
  - **`draw` 的运行条件**：
    - 视图 `CameraEnvironment.underwater`；
    - 带 `WaterCaustics`；
    - `DayTime` 存在且 `shaft_strength() > 0`。DayTime 缺失时的处理与 `ViewShafts::prepare` 相同。
    - 以上任一不满足就直接返回，不开 render pass。
  - **`water_caustics_pass.wesl`**：
    - 由预通道深度重建 `P`；
    - 天空像素（深度 0），以及 `P.y ≥ water_surface` 的像素，输出 0；
    - 其余输出 `caustic_light(...)`。
  - 在 `draw` 旁写一条 `ponytail:` 注释：水面高度取眼睛上方那片水的近似，与体积光共用这个上限；看向别的水体时不准，需要时改为按像素求水面。

- [ ] **Step 5: 运行，确认通过。**

  ```
  cargo test -p voxel-render --test water_volume -- --ignored
  cargo clippy --workspace --all-targets -- -D warnings
  ```

  然后实机看 `shallows` 和 `underwater` 机位：
  - 亮纹随水面晃动，深处变弱；
  - 树荫下没有焦散；
  - 黄昏时偏红，夜里消失。

- [ ] **Step 6: 提交**（须经用户许可）。提交信息：`feat(render): add water caustics above and below the surface`

---

### Task 7: 校准、截图、帧时间、写回 spec

**Files:**
- Modify：
  - 校准涉及的常量：`RIPPLE_STRENGTH`、`REFRACTION`、`CAUSTICS`、泡沫阈值，以及法线贴图的 `strength`（改它要重跑 texgen）；
  - `crates/voxel-game/examples/scenery/main.rs`：缺 `shallows`、`stream`、`snowy-lake` 机位时补上；
  - spec 的"法线贴图波纹"一节、"性能验收"表。

- [ ] **Step 1: 全量检查。**

  ```
  cargo test --workspace
  cargo test --workspace -- --ignored
  pre-commit run --all-files
  ```

- [ ] **Step 2: 截图。**
  - 命令：`cargo run --release -p voxel-game --example scenery -- <out>/<tick> <tier> <tick>`
  - 机位：`sea`、`shallows`、`stream`、`underwater`、`snowy-lake`。
  - 档位：`medium`、`high`、`ultra`。
  - 时间：tick `6000`（正午）和 `12500`（黄昏）。
  - 与本步之前的截图（提交 `46f7b7c`）对比，检查：
    - 倒影清楚、随波纹晃动；屏幕边缘淡出，没有硬边；
    - 浅水湖床随波纹晃动，岸边浅于 1 格的水不错位；
    - 泡沫是破碎的白边，不是一整条均匀的白带；
    - 焦散是细亮纹，不是整片发亮，深处变弱；
    - 远处水面不闪烁、不出现摩尔纹；
    - 中档的水与之前相比只多了波纹、折射、泡沫和焦散，颜色深浅不变。
  - 校准了哪个常量，就把最终值写回 spec。

- [ ] **Step 3: 帧时间。**
  - 测量方法与第 2 步相同：`spawn` 示例里 `comparison/` 的 `RenderDiagnosticsPlugin`，每个机位取最后 120 帧的中位数。
  - 本步之前的提交 `46f7b7c` 在同一轮里先跑，作为基准。
  - 独显 4060 Laptop、3200×2000：
    - 高档 ≤ 16.7 ms；
    - 极高档 ≤ 16.7 ms，并且比基线多出的不超过 1.5 ms；
    - `scenery` 的 `sea` 机位单独记下高档和极高档的帧时间，作为 SSR 的最坏情况。
  - 核显（`WGPU_POWER_PREF=low`，从日志确认跑在 Intel 上）：低档在基线 ±2 ms 内。
  - **不达标时停下来报告数据，不要自行削减档位内容。**

- [ ] **Step 4: 写回 spec**：截图观察、帧时间表、校准后的常量。

- [ ] **Step 5: 提交**（须经用户许可）。提交信息：`docs(render): record water optics shots and timings`
