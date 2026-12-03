# Packed Vertices Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把所有体素网格的顶点压成一个 16 B 的属性 `VOXEL_VERTEX`（`Uint32x4`），让 Bevy 上传网格时只需顺序写一遍，从而消除移动时的上传卡顿。位置精度达到 Sodium 的量级（每轴 20 位）。

**Architecture:**
- 注册表在烘焙阶段建立 (染色, 是否受光照) 的全局调色板；网格生成器每个顶点只输出 12 位调色板索引。
- `voxel-render` 在工作线程里把 `MeshBuffers` 编码成 128 位位流。
- 自定义的主 pass 和预处理 pass 顶点着色器负责解码，输出与 Bevy 现有格式完全相同的 `VertexOutput`，所以片元着色器基本不用改。
- F6 改为材质自带的线框档位，取代 Bevy 的 `WireframePlugin`。

**Tech Stack:** Rust stable，bevy 0.20.1（`MaterialExtension::vertex_shader`、`prepass_vertex_shader`、`#[bind_group_data]`、`ShaderBuffer`、WESL）。

**Spec:** `docs/superpowers/specs/2026-12-02-packed-vertices-design.md`

## Global Constraints

- **不要执行任何 `git commit`**（用户明确要求）。每个任务以检查步骤结束，没有提交步骤。
- 遵守 AGENTS.md：
  - 新增函数要有英文函数注释；
  - 字段超过 3 个的结构体用 typed-builder；
  - 克隆 `Arc` 时写 `Arc::clone`；
  - 测试只能放在 `#[cfg(test)] mod tests` 或 crate 的 `tests/` 目录；
  - tracing 宏写全路径，参数用格式化写法；
  - 着色器只写 `.wesl`；
  - 逻辑挂在拥有上下文的结构体上。
- clippy 用 `-D warnings`：非测试代码禁止 `unwrap`、`panic`，以及会丢失符号的 `as` 转换。
- 位流布局固定如下（起始位, 位数）。第 0 位是 `w[0]` 的最低位，字段可以跨越字边界：
  - x (0, 20)，y (20, 20)，z (40, 20)
  - u (60, 14)，v (74, 14)
  - layer (88, 12)，face (100, 3)，water (103, 1)，item_light (104, 1)
  - level (105, 10)，paint (115, 12)
  - 第 127 位保留，恒为 0
- 编码规则：
  - 位置：`round((p + 8) × 16384)`，截断到 [0, 2²⁰−1]；
  - UV：`round(uv × 256)`，截断到 [0, 2¹⁴−1]；
  - 层号：截断到 [0, 4095]。
- face 的取值：0 = +X，1 = −X，2 = +Y，3 = −Y，4 = +Z，5 = −Z，6 = 非轴向（顶点输出零法线），7 保留。
- 调色板：
  - 每个条目是一个 `u32`，等于 `r | g << 8 | b << 16 | (shade as u32) << 24`；
  - 索引 0 固定是 `tint [255; 3]`、`shade = true`；
  - 最多 4096 个条目，超出时报 `RegistryError::TooManyPaints`。
- 绑定号：100 为纹理数组，101 为采样器，102 为动画表，103 为水体，**104 为调色板**（新增）。
- 每帧网格替换数 `mesh_swaps_per_frame` 保持 32，不要改。

## Review Focus

1. **掉落物**：它们和地形共用同一个材质。编码后 `uv_b.y` 必须是 0（物品光照标记），否则掉落物会变黑或亮度不对。由 Task 4 的 `item_models_set_the_instance_light_flag` 测试覆盖。
2. **栅栏染色**：调色板索引必须从烘焙结果一路传到着色器。如果栅栏变成纯白，说明某一环丢了索引。由 Task 1 的测试，以及 Task 5 截图里的栅栏覆盖。
3. **方向剔除重排后的网格**（`TerrainFaces::new`）：重排只改变索引顺序，编码后的顶点字节必须与重排前一致。由 Task 4 改写后的 `index_ranges_keep_vertex_bytes_...` 测试覆盖。
4. **半透明网格重排序**：`SortableMesh` 在主世界保留了网格副本，重排时只替换索引，不能触碰 `VOXEL_VERTEX`。由现有的 `voxel-world` 半透明测试覆盖（Task 4 结束时必须通过）。
5. **阴影管线编译**：方向光阴影走预处理 pass，会带上 `UNCLIPPED_DEPTH_ORTHO_EMULATION` 和 `PREPASS_FRAGMENT`。如果自定义的预处理顶点入口漏写了字段，管线会编译失败，结果是地形没有阴影。由 Task 5 的启动日志检查（不能有着色器错误）和带阴影的截图覆盖。

---

### Task 0: 改动前的基线截图

**Files:**
- Modify: `crates/voxel-game/examples/spawn/main.rs`（新增 `shot <path>` 参数）

**Interfaces:**
- Produces：`spawn ... shot <png path>`。在样本的第 30 帧把主窗口截图保存到指定路径，其余行为不变。Task 5 和 Task 6 都要用它。

- [ ] **Step 1：新增 `shot <path>` 参数。** 解析参数时，`shot` 后面紧跟的一项就是保存路径，存进新的 `Resource ShotPath(PathBuf)`。`SpawnFrames::sample` 在 `frames.len() == 30` 时执行一次 `commands.spawn(Screenshot::primary_window()).observe(save_to_disk(path))`。同时更新文件头的用法注释和 Usage 文本。
- [ ] **Step 2：采集基线。** 运行下面的命令：
  ```bash
  cargo build --release -p voxel-game --example spawn --example tour
  mkdir -p /tmp/vh-before
  ./target/release/examples/spawn faces-on shot /tmp/vh-before/spawn.png
  ./target/release/examples/tour /tmp/vh-before
  ```
  预期：`/tmp/vh-before/spawn.png` 已生成；tour 输出的截图也在 `/tmp/vh-before/` 下。
- [ ] **Step 3：检查。** 运行 `cargo clippy --release -p voxel-game --examples -- -D warnings`，预期没有警告。

### Task 1: 注册表调色板（voxel-block）

**Files:**
- Modify: `crates/voxel-block/src/state.rs`（`FacePaint`）
- Create: `crates/voxel-block/src/paint.rs`（`PaintPalette`）
- Modify: `crates/voxel-block/src/bake/mod.rs`（`BlockBaker`、`bake_face`、`RegistryBuilder::build`）
- Modify: `crates/voxel-block/src/registry.rs`（`BlockRegistry::paints`）
- Modify: `crates/voxel-block/src/error.rs`（`TooManyPaints`）
- Modify: `crates/voxel-block/src/lib.rs`（`mod paint;`）

**Interfaces:**
- Produces：
  - `FacePaint { pub tint: [u8; 3], pub shade: bool, pub palette: u16 }`，`Default` 为 `{[255; 3], true, 0}`；
  - `FacePaint::packed(self) -> u32`，按 Global Constraints 中的调色板条目格式打包；
  - 删除 `FacePaint::vertex()`；
  - `BlockRegistry::paints(&self) -> &[FacePaint]`，其中第 i 项的 `palette == i`；
  - `RegistryError::TooManyPaints { count: usize }`。
- 内部：`pub(crate) struct PaintPalette { paints: Vec<FacePaint>, index: HashMap<([u8; 3], bool), u16> }`：
  - `PaintPalette::MAX: usize = 4096`；
  - `fn intern(&mut self, tint: [u8; 3], shade: bool) -> Result<FacePaint, RegistryError>`；
  - `impl Default`：预先放入默认项，作为索引 0。
- `BlockBaker` 新增字段 `paints: &'a RefCell<PaintPalette>`，由 `build()` 创建并注入。构建结束时，`BlockRegistry` 的 builder 新增 `.paints(Vec<FacePaint>)`。

- [ ] **Step 1：在 `paint.rs` 的 `#[cfg(test)] mod tests` 里写失败测试。**
  ```rust
  #[test]
  fn paint_palette_deduplicates_and_reserves_default() {
      let mut p = PaintPalette::default();
      assert_eq!(p.intern([255; 3], true).unwrap(), FacePaint::default());
      let fence = p.intern([224, 211, 190], true).unwrap();
      assert_eq!(fence.palette, 1);
      assert_eq!(p.intern([224, 211, 190], true).unwrap(), fence);
      assert_eq!(p.intern([224, 211, 190], false).unwrap().palette, 2);
  }

  #[test]
  fn paint_palette_overflow_is_an_error() {
      let mut p = PaintPalette::default();
      for i in 1..PaintPalette::MAX {
          let i = u32::try_from(i).unwrap();
          p.intern([(i & 255) as u8, (i >> 8) as u8, 7], true).unwrap();
      }
      assert!(matches!(
          p.intern([0, 0, 9], true),
          Err(RegistryError::TooManyPaints { count: 4097 })
      ));
  }

  #[test]
  fn packed_entry_layout() {
      let paint = FacePaint { tint: [1, 2, 3], shade: true, palette: 5 };
      assert_eq!(paint.packed(), 0x0103_0201);
  }
  ```
- [ ] **Step 2：确认测试失败。** 运行 `cargo test -p voxel-block paint`，预期编译失败（`PaintPalette` 和 `palette` 字段都还不存在）。
- [ ] **Step 3：实现。**
  - 实现 `PaintPalette`，以及 `FacePaint::palette` 和 `FacePaint::packed`。
  - `bake_face` 改为通过 `baker.paints.borrow_mut().intern(tint, face.shade)?` 得到 `paint`。
  - `build()` 结束时把调色板放进注册表，并新增 `BlockRegistry::paints`。
  - 错误信息写成 `"too many distinct face paints: {count} (limit 4096)"`。
- [ ] **Step 4：新增注册表级测试。** 写在 `bake/mod.rs` 的 tests 中，命名为 `baked_faces_carry_palette_indices`：
  - 一个带 `"tints":[[128,64,32]]` 的方块，它烘焙出的面 `paint.palette != 0`；
  - `registry.paints()[usize::from(paint.palette)] == paint`；
  - `registry.paints()[0] == FacePaint::default()`。
- [ ] **Step 5：确认测试通过。** 运行 `cargo test -p voxel-block`，预期全部通过。原有断言 `face.paint.tint`、`face.paint.shade` 的测试保持不变；如果有断言整个 `FacePaint` 的测试，补上 `palette` 字段。

### Task 2: 网格生成器改为输出调色板索引（voxel-mesh）

**Files:**
- Modify: `crates/voxel-mesh/src/buffers.rs`（`colors` 改为 `paints`）
- Modify: `crates/voxel-mesh/src/greedy.rs`（测试）

**Interfaces:**
- Consumes：`FacePaint::palette`（Task 1）。
- Produces：`MeshBuffers::paints: Vec<u16>`，每个顶点一个调色板索引。为空表示所有顶点都是索引 0。

- [ ] **Step 1：改写测试。** 把 `greedy.rs` 中的 `greedy_merge_keeps_paint_boundaries_and_packed_colors` 改名为 `greedy_merge_keeps_paint_boundaries_and_palette_indices`：
  - 两个染色 tile 分别设置 `tile.paint.palette = 1`（shade 为 true）和 `palette = 2`（shade 为 false）；
  - 断言三段 quad 各自第一个顶点的 `mesh.paints` 依次为 `[0, 1, 2]`。
- [ ] **Step 2：确认测试失败。** 运行 `cargo test -p voxel-mesh greedy`，预期编译失败，提示 `paints` 字段不存在。
- [ ] **Step 3：实现。**
  - 把字段 `colors` 改为 `paints: Vec<u16>`，并更新字段注释。
  - `push_quad` 中，当 `!self.paints.is_empty() || paint.palette != 0` 时：先用 `resize(self.positions.len(), 0)` 补齐，再追加 `[paint.palette; 4]`。
- [ ] **Step 4：确认测试通过。** 运行 `cargo test -p voxel-mesh`，预期全部通过。此时 `voxel-render` 还引用着 `colors`，会编译失败；这一处在 Task 4 修复。

### Task 3: 把调色板上传到 GPU（voxel-assets）

**Files:**
- Modify: `crates/voxel-assets/src/content.rs`（`BlockTextures`）
- Modify: `crates/voxel-assets/src/assemble.rs`（构建调色板缓冲）
- Modify: `crates/voxel-render/tests/water_volume/main.rs:282`（测试夹具）
- Test: `crates/voxel-assets/tests/load_content.rs`

**Interfaces:**
- Consumes：`BlockRegistry::paints`、`FacePaint::packed`（Task 1）。
- Produces：`BlockTextures { array, animations, paints: Handle<ShaderBuffer> }`。`paints` 的内容是 `Vec<u32>`，第 i 项等于 `registry.paints()[i].packed()`。

- [ ] **Step 1：写失败测试。** 在 `load_content.rs` 中新增 `paint_palette_buffer_matches_registry`：加载正式内容后，取出 `BlockTextures::paints` 对应的 `ShaderBuffer`，断言：
  - 字节长度 = `4 × registry.paints().len()`；
  - 前 4 字节（小端）= `0x01FF_FFFF`；
  - 内容里能找到栅栏的染色 `0x01BE_D3E0`（224, 211, 190，受光照）。

  读取 `ShaderBuffer` 字节的方式参照该文件里已有的动画表测试。
- [ ] **Step 2：确认测试失败。** 运行 `cargo test -p voxel-assets paint_palette`，预期编译失败。
- [ ] **Step 3：实现。** 在 `assemble.rs` 里，紧挨着 `animations`，用 `ShaderBuffer::new(paints, RenderAssetUsages::RENDER_WORLD)` 创建调色板，其中 `paints: Vec<u32>` 由 `registry.paints().iter().map(|p| p.packed())` 收集而来。`water_volume` 测试夹具里补上 `paints`（取同一个 `ShaderBuffer` 资源，内容为 `vec![FacePaint::default().packed()]`）。
- [ ] **Step 4：确认测试通过。** 运行 `cargo test -p voxel-assets`，预期全部通过。

### Task 4: 打包编码器（voxel-render，CPU 侧）

**Files:**
- Create: `crates/voxel-render/src/mesh/packed.rs`
- Modify: `crates/voxel-render/src/mesh/mod.rs`（删除 `compressed_vertices`，`into_mesh` 和 `SortableMesh::from` 改用编码器，改写测试）
- Modify: `crates/voxel-render/src/lib.rs`（导出 `PackedVertices`）

**Interfaces:**
- Consumes：`MeshBuffers::{positions, normals, uv0, uv1, paints}`（Task 2）。
- Produces：
  - `pub struct PackedVertices<'a> { buffers: &'a MeshBuffers }`；
  - `pub const PackedVertices::ATTRIBUTE: MeshVertexAttribute = MeshVertexAttribute::new("Voxel_Vertex", 0x7a0b_9e11, VertexFormat::Uint32x4)`；
  - `impl<'a> From<&'a MeshBuffers> for PackedVertices<'a>`；
  - `PackedVertices::words(&self) -> Vec<[u32; 4]>`：逐顶点编码；如果发生截断，对每个字段用 `tracing::warn!` 汇总报告一次；
  - `PackedVertices::bounds(&self) -> Option<Aabb3d>`，取 positions 的最小值和最大值；
  - `PackedVertices::mesh(&self, usage: RenderAssetUsages) -> Mesh`：只插入 `ATTRIBUTE`，并设置 `final_aabb = bounds()`。不负责索引，索引由调用方插入。
  - 叶子函数（自由函数，AGENTS.md 第 12 条允许）：`fn put_bits(words: &mut [u32; 4], offset: u32, count: u32, value: u32)`，以及 `fn face_code(normal: [f32; 3]) -> u32`，其中某个分量的绝对值 ≥ 1 − 1e-4 时视为轴向。
- 由 `uv1` 还原光照：
  - `b = |uv1[1]|`；
  - `b == 0` 时 `item_light = 1`、`level = 0`；
  - 否则 `levels = floor(b / 2)`，`ao` 取 `MeshBuffers::AO_BRIGHTNESS` 中最接近 `b − 2·levels` 的那一项的下标，`level = levels << 2 | ao`；
  - `water = uv1[1] < 0`；
  - `layer = round(uv1[0])`。

- [ ] **Step 1：在 `packed.rs` 的 `#[cfg(test)] mod tests` 里写失败测试。** 测试里写一个 `fn get_bits(words: &[u32; 4], offset: u32, count: u32) -> u32` 和一个完整解码 `fn decode(words: [u32; 4]) -> Decoded`，并覆盖以下用例：
  - `packed_vertex_round_trips`：位置 `[0, 0, 0]`、`[32, 32, 32]`、`[-1, 33.0625, 12.4375]` 精确还原；UV `[31.5, 0.25]` 误差 ≤ 1/256；层号 4095、level 0x3FF、water、paint 4095 都能还原；
  - `fields_crossing_word_boundaries`：y、u、层号分别取 0 和最大值时都能还原，相邻字段保持为 0；
  - `axial_normals_and_tilted_faces`：6 个轴向得到 0–5，`[0.7071, 0.7071, 0]` 得到 6；
  - `out_of_range_values_clamp`：位置 −9 编码为 0，位置 60 编码为 2²⁰−1，UV 70 编码为 2¹⁴−1，层号 5000 编码为 4095；
  - `item_models_set_the_instance_light_flag`：对 `MeshBuffers::from(state)` 编码后，所有顶点 `item_light == 1`；
  - `packed_mesh_has_single_attribute_and_bounds`：`mesh.attributes().count() == 1`，`final_aabb` 等于 positions 的最小值和最大值。
- [ ] **Step 2：确认测试失败。** 运行 `cargo test -p voxel-render packed`，预期编译失败。
- [ ] **Step 3：实现 `packed.rs`。** `mod.rs` 中删除 `compressed_vertices`：`into_mesh` 改为 `PackedVertices::from(&self).mesh(usage)`，然后插入索引并调用 `compress_indices()`；`SortableMesh::from` 同样改用 `mesh(usage)`，索引宽度的规则保持不变。
- [ ] **Step 4：改写 `mod.rs` 里依赖旧格式的测试。**
  - `index_ranges_keep_vertex_bytes_and_original_quantization_ranges` 改名为 `index_ranges_keep_packed_vertex_words`：重排后 `VOXEL_VERTEX` 的字按顶点与重排前逐一相等；
  - `into_mesh_compresses_all_attributes` 改名为 `into_mesh_uses_the_packed_attribute`：只有 `ATTRIBUTE`，格式为 `Uint32x4`；
  - 删除 `decoded_uv1` 等不再适用的辅助函数；改写原先设置 `colors` 的测试，改为设置 `paints`。
- [ ] **Step 5：确认测试通过。** 运行 `cargo test -p voxel-render -p voxel-world -p voxel-player`，预期全部通过（GPU 测试 `water_volume` 除外，它在 Task 5 才能通过）。这时游戏运行起来是看不到地形的，因为着色器还没改。

### Task 5: 解码着色器与材质特化（voxel-render，GPU 侧）

**Files:**
- Create: `assets/shaders/voxel_packed.wesl`
- Create: `assets/shaders/voxel_vertex.wesl`
- Create: `assets/shaders/voxel_prepass_vertex.wesl`
- Modify: `assets/shaders/voxel.wesl`（非轴向面的法线）
- Modify: `crates/voxel-render/src/material.rs`（调色板绑定、顶点着色器、特化）

**Interfaces:**
- Consumes：
  - `PackedVertices::ATTRIBUTE`（Task 4）；
  - `BlockTextures::paints`（Task 3）；
  - 位流布局与编码规则（Global Constraints）。
- Produces：
  - `voxel_packed.wesl` 中的 `fn bits(w: vec4<u32>, offset: u32, count: u32) -> u32`；
  - `struct Unpacked { position: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>, uv_b: vec2<f32>, color: vec4<f32> }`；
  - `fn unpack(w: vec4<u32>) -> Unpacked`，其中调色板声明为 `@group(constants::MATERIAL_BIND_GROUP) @binding(104) var<storage, read> paints: array<u32>;`。
- 顶点输入：`struct PackedInput { @builtin(instance_index) instance_index: u32, @location(0) packed: vec4<u32> }`。

- [ ] **Step 1：实现 `voxel_packed.wesl`。** 解码规则：
  - 位置：`f32(bits) / 16384 − 8`；
  - UV：`/ 256`；
  - `uv_b = vec2(layer, sign · (2·floor(level / 4) + AO[level & 3]))`，其中 AO 表为 `[0.45, 0.6, 0.8, 1.0]`，水面时 sign = −1；`item_light` 为 1 时 `uv_b.y = 0`；
  - `color = vec4(rgb / 255, f32(shade))`；
  - `normal` 用常量表按 face 取 0–5 的轴向，6 取零向量。
- [ ] **Step 2：实现 `voxel_vertex.wesl`。** 照 Bevy 的 `bevy_pbr::render::mesh` 顶点入口来写，但输入改为 `PackedInput`：
  - 用 `mesh_functions::get_world_from_local`、`mesh_position_local_to_world`、`mesh_normal_local_to_world`，以及 `position_world_to_clip`；
  - 输出 `forward_io::VertexOutput`；
  - 照常按宏处理 `VERTEX_OUTPUT_INSTANCE_INDEX` 和 `VISIBILITY_RANGE_DITHER` 两个字段。
- [ ] **Step 3：实现 `voxel_prepass_vertex.wesl`。** 照 Bevy 的 `bevy_pbr::prepass` 顶点入口来写，输出 `prepass::io::VertexOutput`，以下字段都按对应的宏处理：
  - `UNCLIPPED_DEPTH_ORTHO_EMULATION`（`unclipped_depth`，并把 `position.z` 截到 1）；
  - `VERTEX_UVS_A` / `VERTEX_UVS_B`；
  - `NORMAL_PREPASS_OR_DEFERRED_PREPASS`（`world_normal`）；
  - `MOTION_VECTOR_PREPASS`（`previous_world_position`，用 `get_previous_world_from_local`）；
  - `VERTEX_OUTPUT_INSTANCE_INDEX`、`VISIBILITY_RANGE_DITHER`。
- [ ] **Step 4：修改 `voxel.wesl` 中非轴向面的法线。**
  - 在片元入口最前面（统一控制流中）计算 `let derived = normalize(cross(dpdx(in.world_position.xyz), dpdy(in.world_position.xyz)));`；
  - 如果 `dot(derived, view.world_position.xyz − in.world_position.xyz) < 0`，就取反，让它朝向相机；
  - 如果 `!is_front`，再取反一次，抵消 Bevy 对双面材质的翻转；
  - 当 `length(in.world_normal) < 0.5` 时，用这个结果替换 `in.world_normal`，再传给 `pbr_input_from_standard_material`。
- [ ] **Step 5：修改 `material.rs`。**
  - `VoxelExt` 新增 `#[storage(104, read_only)] pub paints: Handle<ShaderBuffer>`；
  - 实现 `vertex_shader()`，返回 `"shaders/voxel_vertex.wesl"`；实现 `prepass_vertex_shader()`，返回 `"shaders/voxel_prepass_vertex.wesl"`；
  - 在 `specialize` 中：
    - `layout.0.contains(PackedVertices::ATTRIBUTE)` 为 false 时，返回 `Err(SpecializedMeshPipelineError::MissingVertexAttribute(...))`；
    - 否则令 `descriptor.vertex.buffers = vec![layout.0.get_layout(&[PackedVertices::ATTRIBUTE.at_shader_location(0)])?]`；
    - 往顶点和片元的 shader_defs 中加入 `VERTEX_POSITIONS`、`VERTEX_UVS`、`VERTEX_UVS_A`、`VERTEX_UVS_B`；
    - 主 pass（即 vertex defs 中不包含 `PREPASS_PIPELINE` 时）再加 `VERTEX_NORMALS` 和 `VERTEX_COLORS`。
  - `VoxelMaterials::create` 从 `BlockTextures` 中取出 `paints` 传入。同时更新测试里手写 `VoxelExt` 的地方。
- [ ] **Step 6：编译并检查日志。**
  ```bash
  cargo build --release -p voxel-game --example spawn
  ./target/release/examples/spawn faces-on shot /tmp/vh-after-spawn.png 2>&1 | grep -iE "error|panic|FPS"
  ```
  预期：只输出 FPS 那一行，不能有任何着色器或管线错误。
- [ ] **Step 7：对比画面。** 把 `/tmp/vh-after-spawn.png` 与 `/tmp/vh-before/spawn.png` 并排比较，以下各项必须一致：
  - 树叶镂空和镂空阴影
  - 草地顶面
  - 栅栏染色
  - AO
  - 水面
  - 方块阴影

  然后运行 `./target/release/examples/tour /tmp/vh-after`，逐张与 `/tmp/vh-before` 对比，其中必须包含掉落物、旁观相机和 F3 面板的截图。如有差异，先查明原因再继续。
- [ ] **Step 8：跑测试。** 运行 `cargo test --release --workspace --no-fail-fast`，预期全部通过，包括 `water_volume`。

### Task 6: F6 材质线框

**Files:**
- Modify: `crates/voxel-render/src/material.rs`（`DebugView`、`VoxelExtKey`、特化、切换系统）
- Modify: `crates/voxel-render/src/lib.rs`（导出 `DebugView`）
- Modify: `crates/voxel-game/src/lib.rs`（移除 `WireframePlugin` 和 `cycle_wireframe`，改为挂载新系统）

**Interfaces:**
- Produces：
  - `#[repr(u8)] pub enum DebugView { #[default] Off, Lines, XRay }`；
  - `DebugView::next(self) -> Self`，循环顺序为 Off → Lines → XRay → Off；
  - `VoxelExt` 新增字段 `pub debug: DebugView`；
  - `#[bind_group_data(VoxelExtKey)]`，其中 `#[repr(C)] #[derive(Eq, PartialEq, Hash, Copy, Clone)] pub struct VoxelExtKey { debug: DebugView }`，并实现 `From<&VoxelExt>`；
  - 系统 `VoxelMaterials::cycle_debug_view(materials: Res<'_, VoxelMaterials>, assets: ResMut<'_, Assets<VoxelMaterial>>, device: Res<'_, RenderDevice>)`。

- [ ] **Step 1：写失败测试。** 在 `material.rs` 的 tests 中新增：
  ```rust
  #[test]
  fn debug_view_cycles() {
      assert_eq!(DebugView::Off.next(), DebugView::Lines);
      assert_eq!(DebugView::Lines.next(), DebugView::XRay);
      assert_eq!(DebugView::XRay.next(), DebugView::Off);
  }
  ```
- [ ] **Step 2：确认测试失败。** 运行 `cargo test -p voxel-render debug_view`，预期编译失败。
- [ ] **Step 3：实现。**
  - **特化**：仅主 pass 生效（vertex defs 中不包含 `PREPASS_PIPELINE`）。
    - `Lines`：设置 `descriptor.primitive.polygon_mode = PolygonMode::Line`；
    - `XRay`：在 `Lines` 的基础上，把 `depth_stencil` 设为 `depth_compare = CompareFunction::Always`、`depth_write_enabled = false`。
  - **切换系统**：
    - 设备不支持 `WgpuFeatures::POLYGON_MODE_LINE` 时，只记一条 `tracing::warn!` 并返回，用 `Local<bool>` 保证只警告一次；
    - 否则把 `solid`、`cutout`、`translucent` 三个材质的 `extension.debug` 都设为同一个 `next()` 值，并记录 `tracing::info!("voxel debug view {:?}", view)`。
  - **voxel-game**：删除 `WireframePlugin`、`cycle_wireframe` 和相关 import，改为挂载 `VoxelMaterials::cycle_debug_view.run_if(input_just_pressed(KeyCode::F6).and(resource_exists::<VoxelMaterials>))`。
- [ ] **Step 4：验证。** 运行 `cargo test -p voxel-render -p voxel-game`，预期全部通过。然后手动启动游戏 `cargo run --release -p voxel-game`，按 F6 三次：
  - 第一下：只显示三角形线条；
  - 第二下：x-ray，被遮挡的三角形也能看到；
  - 第三下：恢复正常。

  每一档各截一张图，阴影始终保持正常。

### Task 7: 性能验收与收尾

**Files:** 无代码改动（除非验收失败，需要回到对应任务修复）。

- [ ] **Step 1：静止场景。** 运行 `for i in 1 2 3; do ./target/release/examples/spawn faces-on; done`，预期中位帧时间 ≤ 5.56 ms（即 5.4 ms 的 +3%）。
- [ ] **Step 2：移动场景。** 运行 `for i in 1 2 3; do ./target/release/examples/spawn faces-on travel; done`，预期 3 次的 P95 都 ≤ 8 ms。
- [ ] **Step 3：上传耗时。** 先构建带追踪的版本：
  ```bash
  CARGO_TARGET_DIR=target/trace cargo build --release -p voxel-game --example spawn --features bevy/trace_chrome
  mkdir -p /tmp/vh-trace && cd /tmp/vh-trace && rm -f trace-*.json \
    && /home/isbest/Documents/WorkSpace/voxel-horizon/target/trace/release/examples/spawn faces-on travel > /dev/null 2>&1
  ```
  然后用下面的脚本统计（脚本可以存在 `/tmp/trace_tools/upload.py`，不放进仓库），运行 `python3 -I /tmp/trace_tools/upload.py /tmp/vh-trace/trace-*.json packed`，预期每帧 P95 ≤ 2 ms：
  ```python
  # Summarizes allocate_and_free_meshes over the final 180 frames of a travel trace.
  import json, sys, collections
  stacks = collections.defaultdict(list); durs = []
  with open(sys.argv[1]) as f:
      for line in f:
          line = line.strip().rstrip(',')
          if not line.startswith('{'): continue
          e = json.loads(line)
          if e['ph'] == 'B': stacks[e['tid']].append(e)
          elif e['ph'] == 'E' and stacks[e['tid']]:
              b = stacks[e['tid']].pop()
              if b['name'].startswith('system') and 'allocate_and_free_meshes' in b['name']:
                  durs.append((e['ts'] - b['ts']) / 1000)
  d = durs[-182:-2]; s = sorted(d)
  print(f"{sys.argv[2]} total {sum(d):.1f} ms | P95 {s[int(len(s)*0.95)]:.2f} ms | max {s[-1]:.2f} ms")
  ```
- [ ] **Step 4：收尾检查。** 运行：
  ```bash
  pre-commit run --files $(git diff --name-only) $(git ls-files --others --exclude-standard)
  cargo test --release --workspace --no-fail-fast
  ```
  预期 fmt、clippy、WESL 检查全部 Passed，测试全部通过。
- [ ] **Step 5：汇报。** 向用户汇报以下数据（与基线对比），**不要提交**：
  - 静止场景的 FPS 和中位帧时间；
  - travel 的 P95；
  - 上传系统的 P95；
  - 截图对比结论。
