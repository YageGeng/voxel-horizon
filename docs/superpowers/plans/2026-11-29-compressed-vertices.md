# Compressed Vertices Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用 Bevy 0.20 内置的网格属性压缩，加上 U16 索引，把每顶点开销从约 62 B 降到约 23 B，从而把默认加载半径恢复到 12。

**Architecture:**
- 网格生成器只输出 4 个标准属性，不再输出 COLOR；UV1 改为 `[起始层号, AO 亮度]`。
- 动画参数移到一张按层号索引的 `ShaderBuffer` 动画表里，由着色器查表。
- 网格的组装和压缩在后台任务里完成，主线程只负责把网格加入资源、挂到子实体上。

**Tech Stack:** Rust stable，bevy 0.20.1（`Mesh::compress_*`、`bevy::render::storage::ShaderBuffer`、WESL）。

**Spec:** `docs/superpowers/specs/2026-11-29-compressed-vertices-design.md`

## Global Constraints

- 不引入新依赖。`ShaderBuffer::new` 需要的 `NoUninit` 约束，`Vec<[u32; 2]>` 本身已经满足。
- 遵守 AGENTS.md 第 1–13 条：
  - 新增逻辑写在所属类型的 `impl` 里，Bevy 系统写成关联函数；
  - 超过 3 个字段的结构体用 typed-builder；
  - 测试只放在 `#[cfg(test)] mod tests` 或 crate 的 `tests/` 目录；
  - tracing 宏写全路径，使用格式化参数。
- 根 `Cargo.toml` 的 lint 和 pre-commit 的 clippy 用 `-D warnings`：非测试代码中禁用 `unwrap`、`panic`，以及会丢失符号的 `as` 转换；`elided_lifetimes_in_paths` 设为 deny。
- 压缩格式固定为：位置 `Snorm16x4`、法线 `Snorm16x2`、UV0 和 UV1 都是 `Unorm16x2`；顶点数 ≤ 65535 时用 `Indices::U16`，否则用 `Indices::U32`。
- UV1 = `[base_layer, ao_brightness]`，其中 `ao_brightness` 来自 `MeshBuffers::AO_BRIGHTNESS`（`[0.45, 0.6, 0.8, 1.0]`）。
- 动画表每个元素为 `[frames, frame_ms]`：静态层是 `[1, 1]`；动画的每一帧都写该动画的参数（例如水为 `[8, 150]`）。
- 默认加载半径 `StreamingConfig::radius = 12`。
- 提交：每个任务末尾的 Commit 步骤，都要先征得用户许可；获准后先跑 pre-commit，再按 `.gitmessage` 写单行标题。

## Review Focus

1. **超过 65535 个顶点的网格**（例如最坏情况的噪声区块）：必须退回 U32 索引，不能截断。测试放在 Task 3。
2. **退化取值范围**：只用一个纹理层，或只有一个面、在某个轴上完全平坦的网格，压缩后要能精确还原。测试放在 Task 3。
3. **半透明面重排**：写回的索引要保持原来的宽度，绘制不能出错。测试放在 Task 4。
4. **水和玻璃与相邻石块的接缝**：不能出现漏光。在 Task 5 截图放大检查。
5. **动画贴图**：要继续播放，水的帧条要能正常切换。动画表的测试放在 Task 2，画面在 Task 5 截图确认。

---

### Task 1: voxel-mesh 去掉 COLOR，UV1 改为层号和 AO 亮度

**Files:**
- Modify: `crates/voxel-mesh/src/buffers.rs`（`MeshBuffers` 字段、`push_face`）
- Modify: `crates/voxel-mesh/src/mesher.rs`（测试模块）

**Interfaces:**
- Produces：`MeshBuffers` 字段变为 `positions, normals, uv0, uv1, indices, quad_centers`（删掉 `colors`）；`uv1[i] = [f32::from(base_layer), ao_brightness]`。

- [ ] **Step 1: 更新并新增测试（`mesher.rs` 的 tests 模块）**

  - 把原有测试中所有读 `colors[i][0]` 的地方改为读 `uv1[i][1]`：`ao_corner_fully_occluded_is_level_zero`、`ao_flips_quad_toward_bright_diagonal`、`open_face_has_full_brightness`、`slab_side_top_corners_lean_up`。
  - 删除 `uv1_packs_animation`。
  - 新增：

```rust
#[test]
fn uv1_holds_layer_and_ao() {
    let r = registry();
    let s = id(&r, "stone");
    let m = mesh(&r, &[([1, 0, 1], s), ([0, 1, 1], s), ([1, 1, 0], s)]);
    let b = &m.solid;
    // stone uses array layer 0; the occluded corner of its top face is darkest.
    assert!(b.uv1.iter().all(|uv| uv[0].abs() < 1e-6));
    let i = (0..b.positions.len())
        .find(|&i| near(b.positions[i], [1.0, 1.0, 1.0]) && near(b.normals[i], [0.0, 1.0, 0.0]))
        .unwrap();
    assert!((b.uv1[i][1] - MeshBuffers::AO_BRIGHTNESS[0]).abs() < 1e-6);
}

#[test]
fn glass_uv1_names_its_base_layer() {
    let r = registry();
    let m = mesh(&r, &[([1, 1, 1], id(&r, "glass"))]);
    // glass is registered at base layer 3 with 4 frames; frames no longer ride on vertices.
    assert!(m.translucent.uv1.iter().all(|uv| (uv[0] - 3.0).abs() < 1e-6 && (uv[1] - 1.0).abs() < 1e-6));
}
```

- [ ] **Step 2: 运行，确认失败**

  Run: `cargo test -p voxel-mesh`
  Expected: 编译失败。测试读的 `uv1[i][1]` 现在存的是打包的动画参数，不是 AO 亮度；`colors` 字段仍然存在。

- [ ] **Step 3: 修改 `MeshBuffers`**

  - 删除 `colors` 字段（包括它的 `#[builder(default)]`，以及 `with_quad_capacity` 里对它的处理）。
  - `push_face`：
    - 用 `AO_BRIGHTNESS[level]` 查出亮度 `b`；
    - 写入 `uv1 = [f32::from(texture.base_layer), b]`；
    - 删掉打包 `frames`、`frame_ms` 的代码，删掉写入 `colors` 的那一行；
    - 三角形对角线的选择逻辑不变。
  - 更新 `uv1` 字段的文档注释。

- [ ] **Step 4: 运行测试和基准**

  Run: `cargo test -p voxel-mesh && cargo bench -p voxel-mesh --bench mesh -- --quick`
  Expected: 测试全部通过；基准耗时与之前持平或更快（少写了一个属性）。

- [ ] **Step 5: Commit**（需用户许可）：`perf(mesh): drop vertex colours and carry ao in uv1`

---

### Task 2: voxel-assets 动画表与 `BlockTextures`

**Files:**
- Modify: `crates/voxel-assets/src/texture_array.rs`（`finish` 的返回类型，测试）
- Modify: `crates/voxel-assets/src/content.rs`（`BlockTextures`）
- Modify: `crates/voxel-assets/src/assemble.rs`（`ContentAssets` 增加 `ShaderBuffer` 资产，创建动画表资产）
- Modify: `crates/voxel-assets/tests/load_content.rs`（无窗口测试需要 `init_asset::<ShaderBuffer>()`）

**Interfaces:**
- Produces:
  - `pub struct TextureArray { pub image: Image, pub table: TextureTable, pub animations: Vec<[u32; 2]> }`；
  - `TextureArrayBuilder::finish(self) -> TextureArray`；
  - `pub struct BlockTextures { pub array: Handle<Image>, pub animations: Handle<ShaderBuffer> }`（`ShaderBuffer` 来自 `bevy::render::storage`）。

- [ ] **Step 1: 写失败的测试（`texture_array.rs` 的 tests 模块）**

```rust
#[test]
fn animation_table_covers_every_layer() {
    let mut b = TextureArrayBuilder::default();
    b.push("a", &image(128, 128, 1), None).unwrap();
    b.push("water", &image(128, 1024, 2), Some(&AnimFile { frame_time: 0.15 })).unwrap();
    let built = b.finish();
    assert_eq!(built.animations.len(), 9);
    assert_eq!(built.animations[0], [1, 1]);
    assert!(built.animations[1..].iter().all(|a| *a == [8, 150]));
}
```

  同时把现有测试 `anim_strip_occupies_consecutive_layers` 和 `mip_chain_averages_texels` 改成使用 `built.image` / `built.table`。在 `tests/load_content.rs` 里：
  - 测试 App 加上 `app.init_asset::<ShaderBuffer>()`；
  - 断言 `BlockTextures` 的 `animations` 资产存在，且共 23 个元素：用 `Assets<ShaderBuffer>` 取出后，检查 `data` 长度为 23 × 8 字节。

- [ ] **Step 2: 运行，确认失败**

  Run: `cargo test -p voxel-assets`
  Expected: 编译失败，`finish` 还是返回元组。

- [ ] **Step 3: 实现**

  - `finish` 在把每个层推入数据时，同时把它对应的 `[frames, frame_ms]` 记入 `animations`。`push` 已经知道这两个值，就在 push 时按层追加；静态贴图记为 `[1, 1]`。
  - `ContentAssets` 增加 `shader_buffers: ResMut<'w, Assets<ShaderBuffer>>`。组装时调用 `ShaderBuffer::new(animations, RenderAssetUsages::RENDER_WORLD)` 并加入资产，写入 `BlockTextures`。
  - `ContentStats` 和日志保持不变。

- [ ] **Step 4: 运行测试**

  Run: `cargo test -p voxel-assets && cargo clippy -p voxel-assets --tests -- -D warnings`
  Expected: PASS，零警告。

- [ ] **Step 5: Commit**（需用户许可）：`feat(assets): build per-layer animation table`

---

### Task 3: voxel-render 压缩网格、索引宽度、着色器与动画表绑定

**Files:**
- Modify: `crates/voxel-render/src/mesh.rs`（`MeshBuffersExt::into_mesh`，新的 `VoxelIndices` trait，测试）
- Modify: `crates/voxel-render/src/material.rs`（`VoxelExt` 增加 `animations` 字段，`VoxelMaterials::create`）
- Modify: `assets/shaders/voxel.wesl`
- Modify: `crates/voxel-render/examples/static_chunk.rs`（如有必要，适配新的 `BlockTextures`）
- Modify: `crates/voxel-render/src/lib.rs`（导出 `VoxelIndices`）

**Interfaces:**
- Consumes：Task 1 的 `MeshBuffers`、Task 2 的 `BlockTextures`。
- Produces:
  - `MeshBuffersExt::into_mesh(self, usage: RenderAssetUsages) -> Mesh`：写入 4 个属性，设置索引，再依次调用 `compress_positions`、`compress_normals`、`compress_uv0`、`compress_uv1`；
  - `pub trait VoxelIndices { fn set_voxel_indices(&mut self, indices: Vec<u32>); }`，为 `Mesh` 实现：`count_vertices() <= u16::MAX as usize` 时写入 `Indices::U16`（逐个 `u16::try_from`，转换失败时整体退回 U32），否则写入 `Indices::U32`。

- [ ] **Step 1: 写失败的测试（`mesh.rs` 的 tests 模块，替换原有的 `into_mesh_sets_all_voxel_attributes`）**

```rust
fn quad(layer: f32, ao: f32) -> MeshBuffers { /* 一个 z=0.5 平面上的四边形：4 个顶点，UV0 取 0..1，uv1 = [layer, ao]，indices 0,1,2,0,2,3 */ }

#[test]
fn into_mesh_compresses_all_attributes() {
    let mesh = quad(3.0, 0.8).into_mesh(RenderAssetUsages::RENDER_WORLD);
    let format = |a: MeshVertexAttribute| mesh.attributes().find(|(m, _)| m.id == a.id).map(|(m, _)| m.format);
    assert_eq!(format(Mesh::ATTRIBUTE_POSITION), Some(VertexFormat::Snorm16x4));
    assert_eq!(format(Mesh::ATTRIBUTE_NORMAL), Some(VertexFormat::Snorm16x2));
    assert_eq!(format(Mesh::ATTRIBUTE_UV_0), Some(VertexFormat::Unorm16x2));
    assert_eq!(format(Mesh::ATTRIBUTE_UV_1), Some(VertexFormat::Unorm16x2));
    assert!(!mesh.contains_attribute(Mesh::ATTRIBUTE_COLOR));
}

#[test]
fn small_mesh_uses_u16_indices() {
    assert!(matches!(quad(0.0, 1.0).into_mesh(RenderAssetUsages::RENDER_WORLD).indices(), Some(Indices::U16(i)) if i.len() == 6));
    let mut big = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 70_000]);
    big.set_voxel_indices(vec![0, 69_999, 1]);
    assert!(matches!(big.indices(), Some(Indices::U32(_))));
}

#[test]
fn compressed_uv1_round_trips() {
    // A mesh with two layers and two AO levels; decode with final_uv_ranges[1].
    // Assert: decoded layer == original (|err| < 0.5 rounds exact), brightness |err| < 1e-4.
}

#[test]
fn degenerate_ranges_round_trip() {
    // quad(5.0, 1.0): one layer, one AO value, flat in z.
    // Decode UV1 (range width 0) and position z (half size 0): layer == 5, z == 0.5 exactly.
}
```

  解码公式：
  - Unorm16：`min + q as f32 / 65535.0 * (max - min)`；
  - Snorm16：`center + (q as f32 / 32767.0).max(-1.0) * half_size`，`center` 和 `half_size` 来自 `mesh.final_aabb`。

- [ ] **Step 2: 运行，确认失败**

  Run: `cargo test -p voxel-render`
  Expected: 失败：属性格式仍是 Float32；`set_voxel_indices` 未定义。

- [ ] **Step 3: 实现 `into_mesh` 与 `VoxelIndices`**

  - 4 个 `compress_*` 依次调用。任何一个返回 `Err` 时，`tracing::warn!("mesh attribute compression failed: {}", err)`，其余照常继续：网格仍然可用，只是那个属性不压缩。
  - 索引统一通过 `set_voxel_indices` 写入，宽度规则见 Interfaces。

- [ ] **Step 4: 动画表绑定与着色器**

  - `VoxelExt` 增加 `#[storage(102, read_only)] pub animations: Handle<ShaderBuffer>`。
  - `VoxelMaterials::create` 从 `BlockTextures` 中取出 `array` 和 `animations`，克隆句柄写入材质。
  - `assets/shaders/voxel.wesl`：
    - 声明 `@group(constants::MATERIAL_BIND_GROUP) @binding(102) var<storage, read> animations: array<vec2<u32>>;`
    - 片元着色器中：
      ```wesl
      let base = u32(in.uv_b.x + 0.5);
      let anim = animations[base];          // x = frames, y = frame_ms
      let frames = max(anim.x, 1u);
      let frame = (u32(globals.time * 1000.0) / max(anim.y, 1u)) % frames;
      let texel = textureSample(block_array, block_sampler, in.uv, i32(base + frame));
      ```
    - 底色 = `texel * vec4(in.uv_b.y, in.uv_b.y, in.uv_b.y, 1.0)`；
    - 删掉对 `in.color` 的引用。
  - `voxel_prepass.wesl` 不改。

- [ ] **Step 5: 运行测试与示例**

  Run: `cargo test -p voxel-render && cargo clippy -p voxel-render --tests --examples -- -D warnings`
  Expected: PASS。

  Run: `VOXEL_SCREENSHOT=/tmp/vh-static-compressed.png cargo run -p voxel-render --example static_chunk`
  Expected：截图与 `/tmp/vh-static3.png` 一致：
  - 贴图层正确、没有横纹；
  - AO 暗角、树叶镂空阴影、玻璃和水的半透明都在；
  - 水有动画；
  - 放大后，水和玻璃与石块之间没有漏光缝隙。

- [ ] **Step 6: Commit**（需用户许可）：`perf(render): compress voxel meshes and look up animations per layer`

---

### Task 4: voxel-world 后台组装网格、重排保持索引宽度、半径改回 12

**Files:**
- Modify: `crates/voxel-world/src/mesh.rs`（`MeshContext::task`、`MeshTask`、`MeshAssets::finish/install/swap`）
- Modify: `crates/voxel-world/src/translucent.rs`（`SortTask::apply`）
- Modify: `crates/voxel-world/src/config.rs`（默认半径 12，更新 `ponytail:` 注释）
- Modify: `crates/voxel-world/tests/edit.rs`、`crates/voxel-world/tests/streaming.rs`

**Interfaces:**
- Consumes：Task 3 的 `MeshBuffersExt::into_mesh`、`VoxelIndices::set_voxel_indices`。
- Produces:
  - `pub struct BuiltMeshes { pub solid: Option<Mesh>, pub translucent: Option<Mesh>, pub quads: MeshBuffers }`：`quads` 只填写半透明网格的 `indices` 和 `quad_centers`；
  - `MeshTask.task: Task<TaskOutcome<BuiltMeshes>>`。

- [ ] **Step 1: 更新测试**

  - `tests/streaming.rs::world_floor_is_not_drawn`：原来用 `as_float3()` 读位置，压缩后读不到了。改为：
    1. 读出 `Snorm16x4` 位置，用 `final_aabb` 按 Task 3 的公式解码成浮点坐标；
    2. 按每 4 个顶点一个四边形遍历；
    3. 断言不存在四个顶点 y 都在 1e-3 以内接近 0 的四边形。
    底面四边形的四个顶点都在 y=0；侧面在 y=0 只有两个顶点，所以只用位置就能判断，不需要解码八面体编码的法线。
  - `tests/edit.rs::chunks_get_mesh_children`：追加断言，子实体网格的位置格式为 `VertexFormat::Snorm16x4`。
  - `tests/edit.rs::translucent_faces_resort_when_camera_moves`：每次重排完成后，追加断言 `matches!(mesh.indices(), Some(Indices::U16(i)) if i.len() == quads.indices.len())`。
  - `tests/streaming.rs`：新增 `default_radius_is_twelve`，断言 `StreamingConfig::default().radius == 12`。

- [ ] **Step 2: 运行，确认失败**

  Run: `cargo test -p voxel-world`
  Expected：`default_radius_is_twelve` 失败（当前是 8）；格式和索引宽度的断言失败（目前在主线程组装未压缩网格，重排写回 U32）。

- [ ] **Step 3: 实现**

  - `MeshContext::task`：在任务闭包里网格生成完成、半透明面排序之后，组装 `BuiltMeshes`：
    - 非空的 solid 调用 `into_mesh(RenderAssetUsages::RENDER_WORLD)`；
    - 非空的 translucent 调用 `into_mesh(RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD)`；
    - `quads` 先从 translucent buffers 中取出 `indices` 和 `quad_centers` 再转换。
  - `MeshAssets`：
    - `install` 和 `swap` 改为接收 `Option<Mesh>`；
    - `swap` 只负责 `meshes.add`，并生成、复用或删除子实体；材质的选择方式不变；
    - 删除 `swap` 中关于 usage 的逻辑，挪到任务里。
  - `SortTask::apply`：把 `mesh.insert_indices(Indices::U32(..))` 改为 `mesh.set_voxel_indices(sorted.indices.clone())`。
  - `StreamingConfig`：`#[builder(default = 12)]`；`ponytail:` 注释改为写明"压缩顶点约 23 B/顶点，半径 12 实测游戏峰值见 Task 5；更远的视距需要第二步的打包格式"。

- [ ] **Step 4: 运行测试**

  Run: `cargo test -p voxel-world && cargo clippy -p voxel-world --tests -- -D warnings`
  Expected: PASS，零警告。

- [ ] **Step 5: Commit**（需用户许可）：`perf(world): build compressed meshes on workers and restore radius 12`

---

### Task 5: 整体验证

**Files:** 无代码改动（除非验证发现问题）。

- [ ] **Step 1: 全量检查**

  Run: `cargo fmt --all --check && cargo clippy --workspace --tests --examples --benches -- -D warnings && cargo test --workspace`
  Expected: 全部通过。

- [ ] **Step 2: 显存与稳定性**

  依次执行以下 3 次，每次都在后台用 `nvidia-smi --query-gpu=memory.used --format=csv,noheader` 每秒采样一次：

  `cargo run -p voxel-game --release --example tour -- /tmp/vh-tour-12`

  Expected:
  - 3 次都没有 `Out of Memory`；
  - 游戏自身的显存峰值（峰值减去启动前的基线）≤ 1.5 GB；
  - 记录初始加载耗时和帧率。

- [ ] **Step 3: 画面与性能**

  - 查看 `/tmp/vh-tour-12/{player,overview,sky}.png`：远处可以看到半径 12 的地形，画面没有退化。
  - Run: `cargo bench -p voxel-mesh --bench mesh -- --quick`，与本次改动前的基线（约 0.66–0.83 ms）对比，波动应在 ±15% 以内。

- [ ] **Step 4: 汇报**

  汇报显存峰值（改动前后对比）、初始加载耗时、帧率和基准结果。如果显存峰值仍超过 1.5 GB，写明原因分析，以及是否需要提前做第二步。

- [ ] **Step 5: Commit**（需用户许可）：仅在 Step 1–3 中做过修复时才需要提交。
