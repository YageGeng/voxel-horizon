# 打包顶点格式设计（显存优化第二步）

> 部分现行。16 B 布局仍有效。第 127 位按水面、地形接缝、体积物品复用，实例标签新增群系行。扩展位定义见[采集外观与放置朝向](2026-12-15-harvested-block-appearance-design.md)。

- 日期：2026-12-02
- 状态：待审阅
- 前置：`2026-11-29-compressed-vertices-design.md`（第一步，使用 Bevy 自带的属性压缩）。本文就是那份文档第 6 节里记下的"第二步"。
- 分支：`perf/packed-vertices`，从 `perf/opaque-terrain` 分出
- 参考：Sodium `0.9.4-beta.2`，`CompactChunkVertex` 和 `chunk_vertex.glsl`

## 1. 背景与目标

**问题。** `travel` 场景里相机连续飞行，每跨过一个区块边界，就要上传一整列新区块网格。这时会连续几帧卡到 13–19 ms。用 `trace_chrome` 查下来，慢帧里 `bevy_render::mesh::allocator::allocate_and_free_meshes` 平均耗时约 14 ms，正常帧约 0 ms。

**原因（已用实验证实）。** Bevy 的 `Mesh::write_packed_vertex_buffer_data` 往 wgpu 映射的暂存内存里写数据时，是逐个属性、按顶点间隔跳着写的。这块内存一般是写合并（write-combined）类型，零碎的跳跃写入很慢，所以属性越多，上传越慢。

实验方法：几何体保持不变，只改变地形网格的属性布局，统计 `travel` 最后 180 帧里上传系统的耗时。

| 布局 | 180 帧上传总耗时 | 每帧 P95 |
|---|---|---|
| 现状：4 个属性，24 B | 369 ms | 13.9 ms |
| 照搬 Sodium：4 个属性，20 B | 334 ms | 12.3 ms |
| 2 个属性（16 + 4 B，共 20 B） | 239 ms | 8.8 ms |
| `POSITION` + 1 个打包属性（12 + 12 B，共 24 B） | 303 ms | 11.0 ms |
| **1 个打包属性，16 B** | **44 ms** | **1.2 ms** |

还试过给 Bevy 打补丁：先在普通内存里交错排好，再一次性整块复制。这样任何布局都能快 2.5–3 倍，但仍然比单属性慢约 3 倍，而且需要长期维护一份 Bevy 补丁，所以不采用。

Sodium 用 4 个属性也不慢，是因为它不经过 Bevy 这种逐属性写入：工作线程直接写出最终的交错字节，再整块复制上传。在 Bevy 里要达到同样效果，最直接的办法就是只用一个属性。单个属性最大 16 B，所以本方案把 Sodium 格式里的内容压进 16 B。

**目标**

1. 每帧网格替换上限保持不变（`mesh_swaps_per_frame = 32`）的前提下：
   - `spawn faces-on travel` 的帧间隔 P95，从约 19.5 ms 降到 **≤ 8 ms**；
   - trace 中 `allocate_and_free_meshes` 的每帧 P95 **≤ 2 ms**。
2. 静止的 spawn 场景（`spawn faces-on`）中位帧时间不比现在差（约 5.4 ms，允许 ±3% 波动）。
3. 位置精度与 Sodium 同一量级：每轴 20 位，步长 1/16384 格。1/16 格网格上的模型坐标能精确还原。
4. 画面不变：贴图层、AO、天空光和方块光、动画贴图、树叶镂空和镂空阴影、染色、不受光照的面、水和玻璃、掉落物光照，全部与改动前一致。
5. F6 线框调试可用，有关闭 / 线条 / x-ray 三档。

**非目标**

- 不改面剔除、排序、光照模型和区块流式加载。
- 不绕开 Bevy 的网格分配器。
- 不改每帧上传的预算策略。Sodium 按字节限额，我们目前按网格个数，这个等本次实测后再决定是否需要调整。

## 2. 顶点格式

新增自定义属性 `VOXEL_VERTEX`，格式为 `VertexFormat::Uint32x4`，每个顶点 16 B。它是所有体素网格唯一的顶点属性。索引沿用现有规则：顶点数 ≤ 65535 时用 U16。

| 字段 | 位数 | 编码 |
|---|---|---|
| 位置 x、y、z | 3 × 20 | 区块内坐标 p，存 `round((p + 8) × 16384)`。范围 [-8, 56)，步长 1/16384 格。整数格和 1/16 格的坐标都能精确还原 |
| UV u、v | 2 × 14 | 存 `round(uv × 256)`。范围 [0, 64)，步长 1/256 个贴图单元 |
| 贴图层号 | 12 | 起始层号，0–4095 |
| 面朝向 | 3 | 0–5 表示 ±X、±Y、±Z；6 表示"非轴向"，由片元着色器用导数求法线；7 保留不用 |
| 水面标记 | 1 | 1 表示水，解码后 `uv_b.y` 取负值，和现在的约定一致 |
| 物品光照标记 | 1 | 1 表示使用每个实例自己的光照（掉落物），解码后 `uv_b.y = 0`，和现在的约定一致 |
| 光照 + AO | 10 | 就是 `push_quad` 里的 `level`：`(LightLevels 的 8 位) << 2 | AO`，原样保存 |
| 调色板索引 | 12 | 指向全局调色板中的一项，每项记录染色 RGB 和是否受光照（见第 3 节） |
| 保留 | 1 | 恒为 0 |
| **合计** | **128** | |

**按位排布。** 把 4 个 u32 看成一条 128 位的位流，第 0 位是 `w[0]` 的最低位。字段依次排列：

| 起始位 | 字段 | 位数 | 所在的字 |
|---|---|---|---|
| 0 | x | 20 | w0 |
| 20 | y | 20 | 跨 w0、w1 |
| 40 | z | 20 | w1 |
| 60 | u | 14 | 跨 w1、w2 |
| 74 | v | 14 | w2 |
| 88 | 层号 | 12 | 跨 w2、w3 |
| 100 | 面朝向 | 3 | w3 |
| 103 | 水面标记 | 1 | w3 |
| 104 | 物品光照标记 | 1 | w3 |
| 105 | 光照 + AO | 10 | w3 |
| 115 | 调色板索引 | 12 | w3 |
| 127 | 保留 | 1 | w3 |

Rust 端和 WGSL 端各有一个通用的位读写函数：读写"从第 offset 位开始的 count 位"，并能处理跨越两个字的字段。起始位都是常量，编译器可以把分支折叠掉。

Sodium 是把 x、y、z 各拆成高 10 位和低 10 位，分别放进两个字。我们统一用位流读写，所以不需要这样拆。

**和 Sodium 的差异**

| 方面 | Sodium（20 B，4 个属性） | 本方案（16 B，1 个属性） |
|---|---|---|
| 位置 | 3 × 20 位，相对 16³ 的 section，范围 [-8, 24)，步长 1/32768 | 3 × 20 位，相对 32³ 的区块，范围 [-8, 56)，步长 1/16384。位数相同，步长大一倍只是因为区块宽一倍 |
| 颜色和 AO | RGBA8 存 染色 × AO × 各面明暗 | AO 放在 `level` 里；染色和是否受光照放进调色板，顶点里只存 12 位索引 |
| 法线 | 没有，原版光照是预先烘焙好的 | 用 3 位面朝向表示，非轴向面用导数求。因为我们用 PBR 光照和实时阴影，必须有法线 |
| 贴图坐标 | 图集坐标 15 位，外加防渗色偏移位 | 纹理数组：14 位 UV + 12 位层号。每张贴图独占一层，不会渗色，合并后的大面靠 repeat 平铺 |
| 光照 | 天空光和方块光各 8 位，作为光照贴图的采样坐标 | 各 4 位等级，加 AO 2 位，与现有编码一致 |
| 材质位、section 编号 | 各 8 位 | 不需要：三种渲染层是分开的网格和材质，每个区块网格是一个独立实体 |

**解码结果与现状一致。** 顶点着色器解码后输出：
- `uv`；
- `uv_b.x`：层号；
- `uv_b.y`：±(2 × level + AO 亮度)，AO 亮度从 `[0.45, 0.6, 0.8, 1.0]` 查表；
- `color`：(调色板中的染色，在顶点阶段转成线性颜色, 受光照 ? 1 : 0)。同一个面的染色是常量，所以逐顶点转换和原来逐片元转换结果相同；
- 世界坐标和世界法线。

也就是说，片元着色器拿到的输入和插值方式都不变。

**越界处理。** 坐标、UV、层号超出可表示范围时会被截断。`MeshBuffers` 统计截断的顶点数，转成 Bevy 网格时用 `tracing::warn!` 记录一条日志。层号上限在加载内容时就检查（纹理数组最多 4096 层），按现有内容和网格生成器的规则，正常数据不会走到这一步。

## 3. 代码改动

**voxel-block：调色板**
- 注册表在烘焙阶段用 `PaintPalette` 把每个面的 `Paint { tint, shade }` 去重，结果 `Vec<Paint>` 保存在 `BlockRegistry` 中。
  - 默认项（白色、受光照）固定为索引 0。
  - `FacePaint` 只是调色板索引（`u16` 新类型），只能由 `PaintPalette::intern` 生成，所以不会出现索引和染色不一致。合并面时直接用索引作键。
  - 调色板超过 4096 项时，注册表构建返回错误（属于内容错误）。
- 对外提供 `BlockRegistry::paints() -> &[Paint]` 和 `BlockRegistry::paint(FacePaint) -> Paint`（物品图标用它取染色）。

**voxel-mesh**
- 打包格式定义在 `voxel_mesh::PackedVertex`（解码后的字段 + `encode` / `From<[u32; 4]>`）。
- `MeshBuffers` 直接存打包好的 `vertices: Vec<[u32; 4]>`，不再有位置、法线、UV 等浮点数组。`push_quad` 从整数输入（光照字、层号、调色板索引）直接编码，每个面只算一次面朝向。
- `MeshBuffers::push` 编码时顺便更新包围盒 `bounds` 和截断计数 `clamped`，不需要第二遍遍历。

**voxel-assets**
- 组装内容时，用注册表调色板生成 `ShaderBuffer`。每项一个 u32：低 24 位是 RGB，第 24 位是是否受光照。
- 这个缓冲放进 `BlockTextures`，和动画表并列。

**voxel-render：网格组装**
- `MeshBuffersExt::into_mesh`、`SortableMesh::from` 和 `TerrainFaces` 目前都会调用 `compressed_vertices`。换成直接移交打包数据：
  - 输出只有 `PACKED_VERTEX` 一个属性，顶点数组原样移入，不再编码；
  - 同时设置 `mesh.final_aabb`，取自 `MeshBuffers::bounds`。Bevy 的 `calculate_bounds` 会据此生成视锥剔除用的 `Aabb`。
- 删除不再使用的压缩代码。
- 这些函数本来就在工作线程里调用（`BuiltMeshes::new` 和掉落物的模型缓存），主线程不会增加工作量。

**voxel-render：材质**
- `VoxelExt` 新增：
  - `#[storage(104, read_only)] paints`：调色板，在顶点阶段读取；
  - `vertex_shader()`，返回 `shaders/voxel_vertex.wesl`；
  - `prepass_vertex_shader()`，返回 `shaders/voxel_prepass_vertex.wesl`。
- `specialize` 的处理：
  - 网格布局中有 `VOXEL_VERTEX` 时，把 `descriptor.vertex.buffers` 设为只含这一个属性的布局，并补上 Bevy 需要的着色器宏。主 pass 补 `VERTEX_UVS_A`、`VERTEX_UVS_B`、`VERTEX_NORMALS`、`VERTEX_COLORS`；预处理和阴影 pass 只补需要的宏，比如镂空所需的 UV 宏。
  - 网格缺少 `VOXEL_VERTEX` 时，返回 `SpecializedMeshPipelineError`，明确报错。

**着色器（全部用 WESL，符合 AGENTS.md 第 14 条）**
- `voxel_packed.wesl`：共享的解码模块，包含位读取函数、位置 / UV / 层号 / 光照 / 法线的解码、调色板查询和 AO 亮度表。
- `voxel_vertex.wesl`：主 pass 的顶点入口。用 `mesh_functions` 完成局部到世界、世界到裁剪空间的变换，输出 `forward_io::VertexOutput`。
- `voxel_prepass_vertex.wesl`：预处理和阴影 pass 的顶点入口，输出 `prepass_io::VertexOutput`，并照常支持 `UNCLIPPED_DEPTH_ORTHO_EMULATION` 等 Bevy 宏。
- `voxel.wesl`：当世界法线长度为 0（即"非轴向"）时，用 `cross(dpdx(world_position), dpdy(world_position))` 算出朝向相机的法线；如果是背面就先取反，抵消 Bevy 对双面材质的再次翻转。导数要在统一控制流中计算。其他逻辑不变。
- `voxel_prepass.wesl` 的片元部分不变。

**voxel-world、voxel-player、示例**
- 掉落物模型走 `MeshBuffers::from(state).into_mesh`，自动使用新格式。
- `static_chunk` 示例和各处测试里构造网格的代码，跟着 `into_mesh` 一起改。
- 测试里手写 `VoxelMaterials`、`BlockTextures` 的地方，补上调色板。

**F6 材质线框**
- `VoxelExt` 新增调试档位 `DebugView { Off, Lines, XRay }`，作为管线特化的键（`#[bind_group_data]`）。
  - `Lines`：设置 `primitive.polygon_mode = PolygonMode::Line`。
  - `XRay`：在 `Lines` 的基础上关闭深度测试和深度写入，即 `depth_compare = Always`、`depth_write_enabled = false`。
  - 两档都只作用于主 pass，预处理和阴影 pass 通过 `PREPASS_PIPELINE` 宏识别后跳过。
- F6 系统依次切换三个体素材质的档位。如果显卡不支持 `POLYGON_MODE_LINE`，只记录一次警告，不做切换。
- 从 `GamePlugin` 中移除 `WireframePlugin`，同时去掉它给所有网格缓冲区加的 STORAGE 用途。

## 4. 测试与验证

**自动化测试**（先写出会失败的测试）

| crate | 测试 |
|---|---|
| voxel-block | `paint_palette_deduplicates_and_reserves_default`：默认的白色、受光照为索引 0；相同的 (tint, shade) 只占一项；栅栏的染色有自己的索引，烘焙出的面带有对应的索引 |
| voxel-block | `paint_palette_overflow_is_an_error`：超过 4096 种组合时，注册表构建报错 |
| voxel-render | `packed_vertex_round_trips`：整数格和 1/16 格的位置精确还原，UV 误差 ≤ 1/256，层号、level、水面标记、物品光照标记、调色板索引都能还原。测试用的 Rust 解码函数只放在 `#[cfg(test)] mod tests` 里 |
| voxel-render | `fields_crossing_word_boundaries`：跨字的字段（y、u、层号）取最大值和最小值时都能还原，相邻字段不受影响 |
| voxel-render | `axial_normals_and_tilted_faces`：6 个轴向法线编码为对应的值，倾斜面编码为 6 |
| voxel-render | `out_of_range_values_clamp`：越界的坐标、UV、层号被截断到可表示范围的边界 |
| voxel-render | `packed_mesh_has_single_attribute_and_bounds`：网格只有一个 `VOXEL_VERTEX` 属性，`final_aabb` 与 positions 的范围一致 |
| voxel-render | 改写现有的 `index_ranges_keep_vertex_bytes_...`、`into_mesh_compresses_all_attributes` 等测试，让它们针对新格式 |
| voxel-mesh / voxel-world / voxel-player | 现有测试全部通过；凡是读取 `colors` 或网格属性的测试，改为检查 `paints` 或 `VOXEL_VERTEX` |

**画面验证**
- 在 spawn 场景截取改动前后的截图并对比。重点看：树叶镂空、草地染色、栅栏染色、AO、水面和玻璃、动画贴图、方块阴影和镂空阴影、掉落物。
- F6 的三个档位各截一张图。

**性能验收**：使用 `spawn faces-on`、`spawn faces-on travel` 以及 `trace_chrome` 构建，结果要满足第 1 节的目标 1 和目标 2。

**收尾检查**：`pre-commit run`（fmt、clippy `-D warnings`、WESL 检查），以及 `cargo test --workspace`。

## 5. 风险

- **Bevy 预处理阶段的宏不全。** 阴影 pass 依赖的宏很多，比如正交深度模拟、运动向量，漏补会导致管线编译失败。缓解办法：自定义顶点入口只使用 Bevy 本身也会按宏决定是否存在的字段；主 pass 和阴影 pass 都用截图验证。
- **顶点阶段读取存储缓冲区。** 这需要适配器支持在顶点阶段使用存储缓冲区。本项目只面向原生后端，现有的动画表已经要求片元阶段支持存储缓冲区，所以不额外增加平台限制。
- **导数求法线的质量。** 斜视角下可能有轻微噪点。只有非轴向的面（交叉植物等）会走这条路径，而这类面大多不受光照。
- **线框档位切换需要重新编译管线。** 第一次切换时会卡一下，作为调试功能可以接受。
