# 压缩顶点格式设计（显存优化第一步）

- 日期：2026-11-29
- 状态：待审阅
- 前置：`2026-11-28-voxel-engine-phase1-design.md`（第一期引擎）
- 范围：两步走中的第一步。第二步（自定义 8 B 打包格式、自写顶点着色器）不在本文范围内。

## 1. 背景与目标

第一期每个顶点使用 56 B 的标准属性：
- POSITION 12 B；
- NORMAL 12 B；
- UV_0 8 B；
- UV_1 8 B，内容是纹理层号和打包后的动画参数；
- COLOR 16 B，存 AO 亮度。

加载半径为 12 时，游戏自身的显存峰值约 3.5 GB，在 8 GB 显卡上会间歇性触发 wgpu 的 Out of Memory，所以默认半径临时降到了 8。

**目标**
1. 默认加载半径恢复为 12。在 RTX 4060 Laptop（8 GB）上连续运行 tour 3 次，都不出现 Out of Memory。
2. 用 `nvidia-smi` 测量，游戏自身的显存峰值（游戏峰值减去基线）≤ 1.5 GB。
3. 画面不退化：贴图层、AO、动画贴图、树叶镂空阴影、玻璃和水的半透明都与改动前一致。
4. 网格生成的耗时不增加（与 `cargo bench -p voxel-mesh` 的基线相比，波动在 ±15% 以内）。

**非目标**：不改面剔除、AO 算法、区块流式加载和材质的光照模型。

## 2. 方案

采用 Bevy 0.20 自带的网格属性压缩（`Mesh::compress_*`，`MeshAttributeCompressionFlags`）：
- 标准顶点着色器、预处理着色器和阴影管线都会通过 `decompress_vertex` 自动解压；
- 不需要自定义顶点着色器，也不需要接管 specialize。

| 属性 | 第一期 | 本次 |
|---|---|---|
| POSITION | Float32x3，12 B | `compress_positions` → Snorm16x4，8 B；量化范围是网格包围盒（`final_aabb`），视锥剔除仍使用真实包围盒 |
| NORMAL | Float32x3，12 B | `compress_normals` → 八面体编码 Snorm16x2，4 B |
| UV_0 | Float32x2，8 B | `compress_uv0` → Unorm16x2，4 B，按网格自身的 UV 取值范围量化 |
| UV_1 | (层号, 打包的动画参数)，8 B | (起始层号, AO 亮度)，`compress_uv1` → Unorm16x2，4 B |
| COLOR | Float32x4，16 B | 删除 |
| 合计 | 56 B | 20 B |
| 索引 | U32，每顶点约 6 B | 顶点数 ≤ 65535 时用 U16（绝大多数区块），每顶点约 3 B |
| 每顶点总计 | 约 62 B | 约 23 B（约为原来的 0.37 倍） |

**精度**
- 位置：每个网格按自己的包围盒做 16 位量化，在 32 格的跨度上，步长 ≤ 0.0005 格。区块边界上的顶点坐标是 0 或 32，恰好位于包围盒端点，能被精确量化，相邻区块之间不会出现裂缝。
- UV1：层号是小范围整数，量化误差远小于 0.5，着色器用"加 0.5 后取整"还原。AO 直接存亮度值（0.45–1.0），量化误差约 1e-5，着色器直接乘到底色上，所以不需要在 WGSL 里再写一份亮度表。
- 退化范围：当一个网格的某个分量只有一个取值（例如整块网格只用一个纹理层，或网格在某个轴上完全平坦）时，Bevy 用 `0 × ∞ = NaN` 量化为 0，解码结果正好是最小值或中心点，结果正确。这个行为用测试固定下来，防止以后 Bevy 升级时改变。
- 已知局限：同一区块的 solid 网格和 translucent 网格包围盒不同，相同的内部坐标会被量化成相差 ≤ 0.0005 格的值。例如水面边缘和石壁之间理论上可能出现亚像素级的缝隙，肉眼验证时要专门检查。

## 3. 动画参数移出顶点

- `TextureArrayBuilder::finish` 在生成纹理数组的同时，生成一张按层号索引的动画表 `Vec<[u32; 2]>`，内容是 `(帧数, 每帧毫秒数)`。静态贴图的层记为 `(1, 1)`，动画的每一帧都记成该动画的参数。
- `BlockTextures` 改为 `{ array: Handle<Image>, animations: Handle<ShaderBuffer> }`（`bevy::render::storage::ShaderBuffer`），由 voxel-assets 在内容组装时创建。
- `VoxelExt` 新增 `#[storage(102, read_only)] animations: Handle<ShaderBuffer>`。
- `voxel.wesl` 改为：
  1. `layer = round(uv_b.x)`；
  2. 用 `animations[layer]` 查出 `(frames, frame_ms)`，按时间算出当前帧；
  3. 把 `uv_b.y`（AO 亮度）乘到底色上。
- `voxel_prepass.wesl` 只用到 `uv_b.x`，不需要改。

## 4. 代码改动

- **voxel-mesh**
  - `MeshBuffers` 删除 `colors` 字段；`uv1` 的含义改为 `[base_layer, ao_brightness]`。
  - `push_face` 写入层号和 AO 亮度（从 `MeshBuffers::AO_BRIGHTNESS` 查表得到）。三角形对角线的选择规则不变。
- **voxel-render**
  - `MeshBuffersExt::into_mesh` 先写入 4 个属性和索引（顶点数 ≤ 65535 时用 `Indices::U16`，否则用 U32），再调用 4 个 `compress_*`。
  - 空网格不会调用 `into_mesh`，调用方已经提前判断过；万一压缩失败，退回未压缩的网格，并 `tracing::warn!` 记录一次。
  - `VoxelExt` 新增动画表绑定；`VoxelMaterials::create` 传入它。
- **voxel-assets**：`TextureArrayBuilder::finish` 额外返回动画表；内容组装时用 `ShaderBuffer::new(table, RenderAssetUsages::RENDER_WORLD)` 创建资产，写入 `BlockTextures`。
- **voxel-world**：`StreamingConfig` 的默认半径改为 12，删除关于"半径 8"的那条 `ponytail:` 注释，换成新的显存说明。
- **网格构建移到工作线程**：`Mesh` 的组装和压缩是逐顶点的 CPU 工作，每帧最多替换 32 个网格，如果放在主线程会拖慢帧率。所以 `MeshContext::task` 在后台任务里直接调用 `into_mesh`，任务结果包含两个已组装好的 `Mesh`，以及供重排用的半透明索引和四边形中心。主线程的 `MeshAssets::install` 只负责 `meshes.add` 和挂接子实体。
- 半透明网格仍然同时保留在主世界和渲染世界（`MAIN_WORLD | RENDER_WORLD`）。重排只替换索引缓冲，与顶点压缩互不影响。`SortTask::apply` 写回索引时，要沿用网格原来的索引宽度（U16 或 U32），这个规则和 `into_mesh` 共用同一个方法。

所有改动遵守 AGENTS.md 第 1–13 条，新增逻辑都写在所属类型的 `impl` 里。

## 5. 测试与验证

**自动化测试**（TDD，先写失败的测试）：

| crate | 测试 |
|---|---|
| voxel-mesh | `uv1_holds_layer_and_ao`：在角落被遮挡的场景里，UV1 是 `[层号, AO 亮度]`，不再有 colors 字段 |
| voxel-assets | `animation_table_covers_every_layer`：静态层为 `(1, 1)`，帧条的每一层都是 `(8, 150)`，表长等于层数 |
| voxel-render | `small_mesh_uses_u16_indices`：顶点数 ≤ 65535 时索引是 U16，超过时是 U32；`degenerate_ranges_round_trip`：只用一个纹理层、只有一个面的网格，压缩后层号和位置都能精确还原；`into_mesh_compresses_all_attributes`：位置、法线、UV0、UV1 的属性格式依次为 Snorm16x4、Snorm16x2、Unorm16x2、Unorm16x2（压缩标记字段是私有的，所以检查格式），没有 COLOR；`compressed_uv1_round_trips`：取出压缩后的 UV1，按 `final_uv_ranges` 还原，层号精确恢复，AO 亮度误差 < 1e-4 |
| voxel-world | 扩展现有的 `translucent_faces_resort_when_camera_moves`：重排后半透明网格的索引仍是 U16，数量不变；`chunks_get_mesh_children`：子实体上的网格位置属性是 Snorm16x4（确认后台任务交回的就是压缩后的网格） |

**手动验证**：
1. `static_chunk` 截图，与第一期的截图对比：贴图层、AO、镂空阴影、半透明、水动画都一致；另外放大检查水和玻璃与相邻石块的接缝处有没有漏光。
2. `tour` 在半径 12 下跑 3 次：不出现 Out of Memory，记录初始加载耗时和帧率；运行期间每秒采样一次 `nvidia-smi`，算出游戏自身的显存峰值。
3. `cargo bench -p voxel-mesh --bench mesh -- --quick` 与基线对比。

**收尾检查**：`cargo fmt --all --check`、`cargo clippy --workspace --tests --examples --benches -- -D warnings`、`cargo test --workspace`。

## 6. 第二步（仅记录，不在本次范围）

改用自定义的 8 B 打包顶点：位置 30 位加 AO 2 位，法线索引、UV 和层号再占一个 u32。这需要自定义顶点着色器和预处理顶点着色器，在 `specialize` 里设置顶点布局和着色器宏定义，并手动插入 `Aabb`。本次之后网格生成器的分层输出不变，第二步只需要替换 `into_mesh` 和着色器。
