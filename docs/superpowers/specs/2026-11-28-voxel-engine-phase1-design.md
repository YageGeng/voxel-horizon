# Voxel Horizon 第一期设计：区块、资产、渲染、地形、玩家

> 历史。第 5.3 节的预通道首帧规则已由[地质分区、岩层与矿脉](2026-12-16-geology-and-ore-veins-design.md)第 2.3 节取代。预通道和主渲染按同一动画帧采样。

- 日期：2026-11-28
- 状态：待审阅
- 引擎：Bevy 0.20.1（glam 0.33、ron 0.12）、Rust stable（edition 2024）
- 参考：horizon（wgpu 自研引擎）的架构思路，不复制其代码（LGPL-3.0、原版移植）。

## 1. 目标与范围

做一个原创的类 MC 体素沙盒的引擎底座，第一期完成后可以：在无限的噪声地形里行走、跳跃、碰撞，
挖掘和放置方块（包括带朝向的方块、半透明方块、动画贴图），并通过 F4 切到旁观相机飞行查看。

**包含**：立方区块存储；RON 方块/模型/地形配置资产；方块状态（任意属性 + 变体 + 90° 旋转）；
纹理数组 + 贴图动画；Opaque / Cutout / Translucent 三层渲染与区块内半透明排序；面剔除 + 顶点 AO
网格生成；噪声地形（三种地表、洞穴、矿石、跨区块的树）；按距离优先的异步流式加载与卸载；
玩家控制器（AABB 碰撞、重力、跳跃、疾跑）；DDA 射线挖放；快捷栏；关键路径日志与统计。

**第一期之后已实现**

- 自然生成的静态水面，详见[静态水设计](2026-11-30-static-water-design.md)。
- 天空光从世界顶端沿开放的竖列以 15 级直达，拐入洞穴后每格衰减一级。开顶和封顶会更新竖井及附近隧道，跨区块的编辑和重新加载使用相同的遮挡数据。
- 方块光按六个方向逐格衰减，可穿过玻璃和水。相邻方块的不透明表面合起来封闭接缝时会挡光。快捷栏第 4 格可放置亮度为 15 的灯。
- 玩家着地行走时可自动跨上最高 0.6 格的台阶，头顶需要留出相应空间。
- 区块按内容采用单一状态、4 位局部调色板或完整状态数组。编辑过的稠密区块卸载后按帧分批压缩。

**后续子项目**包括存档到磁盘、LOD、游泳、多人联机和调试 UI（egui）。

**素材**：Kenney Voxel Pack（CC0，128×128）。官网仅提供手动下载，解压到 `assets/textures/blocks/`，
并附 `assets/textures/LICENSE-kenney.txt`。动画测试贴图由水贴图平移生成，同为 CC0。

## 2. 工程原则

### 2.1 原生 Rust

- 标准库优先；依赖只用 §3.3 列出的，新增依赖需说明标准库为何不够。
- 不写 `unsafe`。库 crate 用 `thiserror` 定义具体错误类型，不用 `anyhow`，不在库代码里 `unwrap`/`expect`
  （编译期不变量除外，需注释说明）。
- 用 newtype 表达领域概念：`BlockId(u16)`、`ChunkPos(IVec3)`、`LocalPos`、`LayerIndex(u16)`；
  类型转换用 `From`/`TryFrom`，集合构建用 `FromIterator`。
- 可见性默认 `pub(crate)`，`lib.rs` 只做模块声明和 `pub use` 导出；不建 `utils.rs` / `common.rs` 这类杂物模块，
  一个模块对应一个概念。
- 共享上下文放在结构体上，用方法操作（AGENTS.md 第 12 条），例如：
  ```rust
  /// Builds one chunk's mesh from a neighbourhood snapshot.
  pub struct ChunkMesher<'a> {
      registry: &'a BlockRegistry,
      neighborhood: &'a ChunkNeighborhood,
      scratch: &'a mut MeshScratch,
  }
  impl ChunkMesher<'_> { pub fn build(self) -> ChunkMeshData { … } }
  ```
- 超过 3 个字段的结构体用 `typed-builder`（第 4 条）；克隆 `Arc` 写 `Arc::clone(&x)`（第 5 条）。
- 新增函数都有英文文档注释，非平凡逻辑写英文注释（第 1 条）。

### 2.2 原生 Bevy

- **每个 Bevy crate 只导出一个 `XxxPlugin`**，插件自行注册它的资源、资产类型、消息和系统；
  `voxel-game` 只负责组装插件与 App 级配置。
- **调度顺序用 `SystemSet`**：每个插件公开自己的 set 枚举（如 `StreamingSet::{Plan, Dispatch, Collect, Apply}`），
  跨插件顺序在 `voxel-game` 里用 `configure_sets` 声明，不在系统间硬编码 `.after(某个函数)`。
- **流程用 `States`**：`GameState::{Loading, InGame}`，定义在 `voxel-assets`（它负责这次状态切换）；
  游戏系统统一 `run_if(in_state(GameState::InGame))`，初始化放在 `OnEnter(GameState::InGame)`。
- **状态用组件表达**：区块的生命周期是组件的有无（`GenTask`、`ChunkData`、`NeedsMesh`、`MeshTask`），
  系统用 `With`/`Without`/`Added` 过滤，不维护平行的状态枚举；必带组件用 `#[require(...)]`。
- **后台计算用 `AsyncComputeTaskPool`**，任务句柄 `Task<T>` 作为组件挂在实体上，用
  `bevy::tasks::futures::check_ready` 轮询；实体被删除时任务随之 drop 取消。
- **资产走 Asset 管线**：自定义 `AssetLoader` + `LoadedFolder`；解析与校验在 loader 里完成。
- **跨插件通知用 `Message`**（只在确有消费者时添加），不用共享可变资源做信号。
- 不写独占系统（`&mut World`），结构变更走 `Commands`；只读访问用 `Res`，避免不必要的 `ResMut`
  以免破坏并行与变更检测。
- 时间相关逻辑：物理在 `FixedUpdate`，渲染插值和输入在 `Update`。

### 2.3 效率

热路径与对应手段：

| 热路径 | 手段 |
|---|---|
| 网格生成 | 34³ 平铺数组 + 步长索引；每个状态预烘焙面表 `&[BakedFace]`，循环内无哈希查询、无分配；`MeshScratch` 通过 `thread_local!` 在工作线程复用；全空气区块直接跳过；内部全不透明且六面邻居也全不透明的区块跳过 |
| 邻居快照 | 按 x 行用 `copy_from_slice` 复制，`Uniform` 邻居用 `fill` |
| 地形生成 | 二维噪声每列只算一次（32×32），再按列填充；洞穴三维噪声在 4×4×4 粗网格上采样再三线性插值 |
| 区块存储 | `Uniform` 变体让空气和整块石头只占一个值；`Arc` 写时复制，派发任务时只增加引用计数，不复制数据 |
| 流式规划 | 只在锚点跨区块时重算目标集合；在途任务上限为线程数 × 2；每帧最多替换 32 个网格，避免卡顿尖峰 |
| GPU 资源 | solid 网格设置 `RenderAssetUsages::RENDER_WORLD`，释放 CPU 侧副本；只有半透明网格保留 CPU 副本用于重排 |
| 半透明排序 | 相机跨格时只重排相机周围 2 个区块半径内的区块，在工作线程完成 |

**性能目标**（release 构建、8 线程 CPU，通过 §8 的统计日志与 criterion 基准验证）：
地表区块生成平均 ≤ 2 ms，网格生成平均 ≤ 1 ms；半径 12 的初始加载 ≤ 3 s；游戏稳定 60 FPS 以上。

**构建配置**：`[profile.dev] opt-level = 1`，`[profile.dev.package."*"] opt-level = 3`；
`voxel-game` 提供 `dev` feature 打开 `bevy/dynamic_linking`。

## 3. 工作区与 crate 划分

### 3.1 目录

```
voxel-horizon/
├─ Cargo.toml          # [workspace] + [workspace.dependencies]，无 [package]
├─ assets/             # blocks/ models/ textures/ worldgen.ron hotbar.ron
└─ crates/
   ├─ voxel-block      纯 Rust：BlockId、方块定义、状态展开、模型烘焙、BlockRegistry
   ├─ voxel-chunk      纯 Rust：坐标、Chunk 存储、ChunkNeighborhood
   ├─ voxel-worldgen   纯 Rust：TerrainGenerator
   ├─ voxel-mesh       纯 Rust：ChunkMesher、半透明排序
   ├─ voxel-physics    纯 Rust：SolidQuery trait、AABB 扫掠、DDA 射线
   ├─ voxel-assets     Bevy：RON loader、注册表与纹理数组组装、GameState
   ├─ voxel-render     Bevy：VoxelMaterial（ExtendedMaterial）+ WESL、MeshData → Mesh
   ├─ voxel-world      Bevy：区块实体、流式加载、VoxelWorld 编辑接口、统计
   ├─ voxel-player     Bevy：玩家物理、相机、交互、快捷栏、准星
   └─ voxel-game       Bevy bin：组装、日志过滤、窗口
```

现有的 `src/main.rs` 迁移为 `crates/voxel-game/src/main.rs`，根 `Cargo.toml` 改为纯工作区清单。

### 3.2 依赖方向

```
voxel-block ← voxel-chunk ← { voxel-worldgen, voxel-mesh, voxel-physics }
voxel-assets → voxel-render → voxel-world → voxel-player → voxel-game
```

纯 Rust crate 不依赖 Bevy，只依赖 `glam`（与 Bevy 的 `Vec3`/`IVec3` 是同一类型）。

### 3.3 依赖（全部在根 `[workspace.dependencies]` 声明，子 crate `{ workspace = true }`）

| 分组 | 依赖 |
|---|---|
| 内部 crate | 上述 10 个 crate（相对路径） |
| 引擎 | `bevy = "0.20.1"` |
| 数学 | `glam = "0.33"` |
| 序列化 | `ron = "0.12"`、`serde = { version = "1", features = ["derive"] }` |
| 地形 | `fastnoise-lite = "1.1"` |
| 基础设施 | `thiserror = "2"`、`tracing = "0.1"`、`typed-builder = "0.23"` |
| 开发 | `criterion = "0.8"`（仅 `voxel-mesh`、`voxel-worldgen` 的 bench） |

## 4. 数据模型

### 4.1 区块（voxel-chunk）

- 立方区块，边长 `CHUNK_SIZE = 32`。`ChunkPos(IVec3)`；世界坐标与区块坐标的换算用 `div_euclid`/`rem_euclid`。
- 世界纵向范围 `y ∈ [-128, 256)`，即区块 `y ∈ [-4, 8)`；范围外视为空气，且视为已就绪。
- 单一状态用 `Uniform` 表示。出现第二种状态时转为 4 位局部调色板，超过 16 种同时存在的状态时转为完整的 `u16` 数组。
- 卸载已编辑区块时先缓存原快照，随后的帧默认各检查最多 8 个稠密区块。重新加载会立即取走缓存中的快照。
- 索引顺序 `x + z*32 + y*32*32`，保证 x 行连续，便于复制。
- `ChunkNeighborhood`：持有中心及 26 个邻居的 `Option<Arc<Chunk>>`，`materialize()` 生成 34³ 带边数组；
  缺失邻居按空气处理。

### 4.2 方块与状态（voxel-block）

- `BlockId(u16)` 即**状态 ID**，0 = 空气。每个方块的所有状态占一段连续 ID。
- 方块按文件名排序后依次分配 ID，结果确定。
- `BlockDef`：名称、属性表、状态区间、`solid`、`layer`、`cull_same`。
- `BlockState`：每个状态预烘焙好的数据：
  - `faces: Vec<BakedFace>`：已旋转的面，包括顶点、UV、纹理层、动画参数、剔除方向；
  - `occludes: [bool; 6]`：Opaque 层且该侧铺满整格时为 true；
  - `collision: Vec<Aabb>` 与 `selection: Vec<Aabb>`：已旋转；`Cross` 形状没有碰撞，选择框取其外包盒。
- `BlockRegistry { blocks, states, by_name }`，提供 `state(BlockId) -> &BlockState`、
  `default_state(name)`、`placement_state(block, hit_normal, look_dir)`。

### 4.3 资产格式（voxel-assets）

方块 `assets/blocks/<name>.block.ron`：

```ron
(
    properties: { "axis": ["y", "x", "z"] },   // 可选；第一个值为默认
    variants: [                                 // 顺序匹配，首个命中生效；when 可部分匹配
        (when: { "axis": "y" }, model: "column"),
        (when: { "axis": "x" }, model: "column", rotate_x: 90, rotate_y: 90),
        (when: { "axis": "z" }, model: "column", rotate_x: 90),
    ],
    textures: { "end": "trunk_top", "side": "trunk_side" }, // 模型槽位 → 贴图名
    solid: true,
    layer: Opaque,         // Opaque | Cutout | Translucent
    cull_same: false,      // 可选，默认 false
)
```

没有属性的方块可以直接写 `model: "cube"`，省略 `variants`。

模型 `assets/models/<name>.model.ron`：

```ron
(
    shape: Cuboid(
        from: (0, 0, 0), to: (16, 16, 16),       // 0–16 格内坐标
        faces: {
            Up: (texture: "top", cull: true),
            Down: (texture: "bottom", cull: true),
            North: (texture: "side", cull: true),
            South: (texture: "side", cull: true),
            East: (texture: "side", cull: true),
            West: (texture: "side", cull: true),
        },
    ),
)
// 或：shape: Cross(texture: "plant")
```

贴图 `assets/textures/blocks/<name>.png`；动画贴图是竖排帧条（高 = 宽 × N），另配
`<name>.anim.ron`，内容为 `(frame_time: 0.15)`。

地形配置 `assets/worldgen.ron`：种子、噪声参数、地表分层与方块名映射。快捷栏 `assets/hotbar.ron`：
方块名列表，最多 9 个。

**放置规则**：名为 `axis` 的属性取命中面法线所在的轴；名为 `facing` 的属性取玩家水平朝向的反方向；
其他属性取默认值。旋转只支持 90° 的倍数，面法线、剔除方向和 AO 采样方向随旋转一起变换。

### 4.4 加载流程

1. `Loading` 状态：`load_folder` 加载 `blocks/`、`models/`、`textures/blocks/`，并加载 `worldgen.ron`、`hotbar.ron`。
2. 全部 `Loaded` 后执行一次组装：
   1. 解析引用：缺失的模型、贴图槽位、贴图或属性值，以及 variants 没有覆盖到的状态，都会报错，
      `RegistryError` 携带文件名和具体缺失项；
   2. 展开状态并烘焙面表；
   3. 校验贴图尺寸一致，把贴图和动画帧拼成二维纹理数组 `Image`，用 Bevy 0.20 自动生成 mipmap；
   4. 插入 `BlockRegistry`、`BlockTextures`、`WorldgenConfig`、`Hotbar` 资源，切换到 `InGame`。
3. 任一步失败：`tracing::error!` 记录后发送 `AppExit::error()` 退出。

## 5. 渲染（voxel-mesh / voxel-render）

### 5.1 网格生成

- 输入：`ChunkNeighborhood` 与 `BlockRegistry`；输出 `ChunkMeshData { solid: MeshBuffers, translucent: MeshBuffers }`。
- **剔除**：面带剔除方向 `d` 时，若邻格状态的 `occludes[-d]` 为真则跳过该面。
  Cutout 和 Translucent 面同样只会被 occludes 剔除；设置了 `cull_same` 的方块，还会被同一方块的任意状态剔除。
- **AO**：只对贴在格子边界上的轴对齐面计算。每个顶点采样两个侧邻格和一个角邻格，
  `ao = if s1 && s2 { 0 } else { 3 - (s1 + s2 + c) }`；只有"不透明且铺满整格"的方块参与遮挡。
  两条对角线的 AO 之和不同时翻转三角形划分。`Cross` 形状不算 AO。
- Opaque 和 Cutout 合并进 solid；Translucent 单独输出，同时记录每个四边形的中心点供排序使用。

### 5.2 顶点格式

只使用 Bevy 标准属性，Bevy 原生的深度预处理、阴影与视锥剔除可以直接用：

| 属性 | 内容 |
|---|---|
| `POSITION` / `NORMAL` / `UV_0` | 区块内坐标、法线、贴图 UV |
| `UV_1` | x 为起始纹理层，y 的绝对值为 `32 × (15 − 天空光) + 2 × 方块光 + AO 亮度`，负号标记水面 |
| `COLOR` | 可选的染色和面着色标记 |

普通顶点压缩后为 24 字节，带染色属性的顶点为 28 字节。网格只合并两路光照与 AO 均一致的面。

世界层为每个加载完整的区块柱缓存 32 × 32 个直射光下界。生成队列优先补齐玩家周围九根区块柱的十二层数据。主线程为每帧的天空光扫描预留约 2 ms，每处理一小批垂直界面便检查时间。区块柱发布或卸载高度表时更新相邻柱的网格就绪状态，同一根柱的所有垂直层共享此状态。扫描过程中编辑已读过的竖列会立即刷新该列。网格任务读取高度表的只读快照，只有明暗交界可透光时才建立三维散射光场。编辑只重查对应的竖列，重建范围包含受影响的高度区间、散射半径及网格边缘采样。

### 5.3 材质与着色器

- `VoxelMaterial = ExtendedMaterial<StandardMaterial, VoxelExt>`。`VoxelExt` 绑定纹理数组、采样器与动画表。贴图放大用最近邻，缩小用线性 mipmap。
- 石块和树叶共用 `AlphaMode::Mask(0.5)` 材质，玻璃和水共用 `AlphaMode::Blend` 材质。
- `voxel.wesl` 在主渲染中选择动画帧，并使用 Bevy PBR 处理光照、阴影和雾。`voxel_prepass.wesl` 在 Bevy 启用 `MAY_DISCARD` 的管线中采样首帧并裁剪透明像素。需要模拟正交深度时，片段着色器写回顶点阶段传来的深度。

#### 为什么纯石块也用遮罩材质

在 Intel Graphics (PTL) 核显、Mesa 26.3.1、Vulkan 下，对比了两种跳过不透明面阴影采样的方式。分辨率为 1280 × 720，方向光使用四级 2048² 阴影。每种方案都与共享遮罩材质单独对照，八轮的顺序为 A B B A B A A B。每轮预热 80 帧，记录 120 帧，每个场景每种模式共 480 个 GPU 时间戳样本。

把纯不透明区块改用独立的 `Opaque` 材质后，得到下列 GPU 耗时中位数，单位为毫秒。箭头左侧为共享遮罩基线，合计按同一帧的两项耗时相加后取中位数。

| 固定视角 | 阴影 | 主渲染（实心与裁剪面） | 两项合计 | 合计变化 |
|---|---:|---:|---:|---:|
| 裸岩，16 个纯不透明网格 | 0.735 → 0.578 | 1.679 → 1.479 | 2.416 → 2.059 | −14.8% |
| 树林，5 个纯不透明、11 个混合网格 | 1.366 → 1.309 | 3.319 → 3.493 | 4.685 → 4.807 | +2.6% |
| 默认出生点，种子 20261128 | 6.009 → 6.102 | 7.081 → 8.718 | 13.104 → 14.825 | +13.1% |

Vulkan 抓取显示，裸岩的四级阴影和主渲染分别保持 4 条和 1 条间接绘制调用，纯不透明阴影管线只运行顶点阶段。树林的网格数相同，分材质后四级阴影从 4 条增至 7 条，主渲染从 1 条增至 2 条。这里统计 `vkCmdDrawIndexedIndirectCountKHR` 调用次数，每条调用可以包含多个由 GPU 决定的子绘制。

第二种方案让所有实心网格继续共用遮罩材质，用 `MeshTag` 在阴影片段阶段跳过纯不透明网格的纹理采样。与该轮基线相比，裸岩、树林和出生点的阴影耗时分别增加 7.6%、24.5% 和 6.3%，两项合计分别变化 +2.2%、+6.9% 和 −0.8%。出生点的合计数据在各轮间重叠。三个视角的截图在所有方案中逐字节一致。

默认实现保留共享遮罩材质。出生点使用半径 12 的已加载世界，相机位于玩家眼睛 (0.5, 54.62, 0.5)，朝向 −Z。这组数据衡量上述显卡和固定视角下的阴影与主渲染耗时，其他 GPU 或镜头需要单独测量。

### 5.4 区块实体与环境

- 区块实体挂 `Transform`（区块原点）和 `Visibility`。solid 与 translucent 网格是两个子实体，
  空网格不生成对应子实体。
- 半透明排序：区块之间由 Bevy 透明通道按实体距离排序；区块内部在工作线程上按四边形中心到相机的距离，
  从远到近重写索引缓冲。相机跨格时只重排 2 个区块半径内的区块，结果带序号，过期丢弃。
  已知局限：两个半透明区块互相嵌套时可能排序错误。
- 环境：一盏 `DirectionalLight`，开启级联阴影；相机挂 `bevy::light::Atmosphere` 与 `DistanceFog`，
  雾的距离随加载半径调整。

## 6. 地形生成（voxel-worldgen）

- `TerrainGenerator::new(config, &registry)`，
  `generate(&self, pos: ChunkPos) -> Chunk` 为纯函数。同一算法版本、内容包、配置和种子在任意区块生成顺序下得到相同的方块状态。
- **算法版本**：`generator_version` 当前为 `"v1"`。省略时使用 V1，无法识别的版本在读取配置时报告错误。回归测试从内置内容包读取方块资源名及状态属性，对四个代表区块逐格计算固定摘要，并用另一个生成器逆序并行复验。
- **高度**：大陆噪声（低频 FBm）经分段样条映射出平原 / 丘陵 / 山地；山地叠加 ridged 噪声；
  细节噪声带 domain warp。高度函数 `surface_height(x, z)` 公开，供出生点计算使用。
- **地表**：温度、湿度两张低频噪声划出草原、沙漠、雪原三种地表；海拔高于阈值一律覆盖雪；
  地表下 3–4 层土，再往下是石头。
- **洞穴**：两张三维噪声的绝对值同时小于阈值处挖空；在 4×4×4 粗网格上采样后三线性插值；地表以下 4 格内不挖。
- **矿石**：仅在岩层按坐标哈希和深度区间替换。每条规则可指定固定的无符号整数 `salt`，缺省取完整方块名的 FNV-1a 32 位哈希。两条规则命中同一位置时采用列表中较早的一条。内置煤矿和铁矿分别使用 0 和 1；升级已有自定义包时，将原规则从零开始的下标填入 `salt` 即可保留原采样位置。
- **树**：只长在草原。哈希决定位置、树干高度和树冠形状；生成时扫描本区块四周 2 格边带内的树根，
  只写入落在本区块内的方块，不依赖邻居区块。
- 静态水体按配置的海平面填充地表以上的低地，默认最高一层水方块为 Y=48。[生成规则与验收](2026-11-30-static-water-design.md)

## 7. 流式加载与编辑（voxel-world）

### 7.1 资源与组件

- 资源：
  - `ChunkMap(HashMap<ChunkPos, Entity>)`；
  - `StreamingConfig { radius: 12, unload_margin: 3, max_in_flight, mesh_swaps_per_frame: 32 }`，用 builder 构造；
  - `EditedChunks(HashMap<ChunkPos, Arc<Chunk>>)`；
  - `StreamingStats`（见 §8）；
  - `Generator(Arc<TerrainGenerator>)`。
- 组件：`ChunkEntity` 标记组件（`#[require(Transform, Visibility)]`，避免与 `voxel_chunk::Chunk` 重名）、`ChunkCoord(ChunkPos)`、
  `ChunkData(Arc<Chunk>)`、`GenTask(Task<GenResult>)`、`NeedsMesh`、`MeshTask { seq, task }`、
  `MeshSeq(u32)`、`TranslucentQuads`（四边形中心点）。
- 锚点：`StreamingAnchor` 标记组件，挂在当前激活的相机上。

### 7.2 系统（`StreamingSet` 顺序：Plan → Dispatch → Collect → Apply）

1. **Plan**：锚点所在区块变化时，重算半径 r+1 的圆柱目标集合（纵向为整个世界范围），
   把缺失的区块按距离放进 `BinaryHeap`。
2. **Dispatch** 先收集已完成的生成任务，再从优先队列补满空闲槽位。命中 `EditedChunks` 的区块直接恢复 `ChunkData`。
3. **Collect** 在同一帧协调生成和恢复的区块连接，更新天空光高度表，为新到的区块和邻居标记 `NeedsMesh`。
4. **Apply** 丢弃过期网格，安装有效结果。每帧最多替换 `mesh_swaps_per_frame` 个区块的可绘制网格。空结果也会发布完成状态。
5. **Mesh dispatch** 在 Apply 中回收任务槽后，按距离为方块邻域和天光表均就绪的区块派发新的 `MeshTask`。可视半径外只保留数据。
6. **Unload**：超出 r+3 的区块整体删除，任务随之取消；如果该区块被改过，先把数据存进 `EditedChunks`。

### 7.3 编辑接口

`VoxelWorld` 是一个 `SystemParam`（包含 `ChunkMap`、`Query<&mut ChunkData>`、`Commands`），提供：
- `block(IVec3) -> Option<BlockId>`：区块未加载时返回 `None`；
- `set_block(IVec3, BlockId) -> Result<(), EditError>`：`Arc::make_mut` 写时复制，标记本区块 `NeedsMesh`；
  改的是边界格子时同时标记相邻区块；把数据写入 `EditedChunks`。

它同时实现 `voxel_physics::SolidQuery`，未加载的区块按实心处理，防止玩家掉出世界。

## 8. 日志与可观测性

遵守 AGENTS.md 第 10、11 条：事件宏写全路径（`tracing::info!`），消息用普通格式化参数，不用结构化字段；
只在生命周期、状态切换、重试和错误路径打日志，不在逐方块、逐顶点的循环里打。

### 8.1 关键路径日志点

| 级别 | 位置 | 内容 |
|---|---|---|
| info | voxel-game 启动 | 版本、日志过滤、工作线程数 |
| info | 资产加载开始 / 完成 | 文件数；方块数、状态数、纹理层数、动画贴图数、耗时 |
| error | 资产加载失败 / 注册表组装失败 | 文件路径和具体缺失项，随后退出 |
| info | `GameState` 切换 | from → to |
| info | 世界创建 | 种子、加载半径、出生点 |
| info | 初始加载完成 | 半径 r 内的区块全部建好网格时：区块数、总耗时、平均生成和网格耗时 |
| debug | 锚点跨区块 | 新锚点、新增目标数、队列长度 |
| debug | 周期统计（每 5 s） | 已加载 / 在途 / 排队数，生成和网格的平均与最大耗时，过期丢弃数，卸载数 |
| warn | 单个区块生成或网格耗时 > 16 ms | 区块坐标和耗时 |
| warn | 后台任务 panic / 结果丢失 | 区块坐标、任务类型 |
| debug | 方块编辑 | 坐标、旧状态 → 新状态（玩家操作频率低，可以记录） |
| info | 相机模式切换（F4） | 玩家 / 旁观 |
| debug | 放置被拒（与玩家重叠） | 目标坐标 |

### 8.2 Span 与性能剖析

- `generate` 和 `mesh` 任务外包一层 `tracing::debug_span!`，字段只保留区块坐标，便于在 tracy 中定位。
  `voxel-game` 提供 `trace` feature，透传 `bevy/trace_tracy`。
- 耗时统计用 `std::time::Instant` 在任务内测量，随结果返回，由主线程累计到 `StreamingStats`，不在工作线程打日志。

### 8.3 默认过滤

`LogPlugin { filter: "info,wgpu=error,naga=warn".into(), .. }`；排查时用 `RUST_LOG=info,voxel_world=debug` 打开周期统计。

## 9. 玩家与交互（voxel-player / voxel-physics）

- **实体**：`Player` 挂 `Transform`（脚底位置）、`Velocity`、`OnGround`、`PhysicsPrev`（插值用），
  碰撞盒 0.6×1.8×0.6。子实体 `Camera3d` 位于眼高 1.62，挂 `StreamingAnchor`。
- **物理**（`FixedUpdate`）：重力 32 格/s²，跳跃初速 ≈ 9 格/s（跳高约 1.25 格），步行 4.3 格/s，
  疾跑 5.6 格/s，地面 / 空中加速度分开设置。`voxel_physics::sweep_aabb` 按 Y→X→Z 分轴扫掠，
  碰撞盒来自 `BlockState::collision`。
- **插值**（`Update`）：渲染位置 = `lerp(prev, curr, overstep_fraction)`。
- **出生**：在 `surface_height(0, 0) + 1` 处生成；脚下区块数据就绪前不运行物理。
- **输入**：WASD、空格、左 Ctrl、鼠标视角（`CursorOptions` 锁定 / 隐藏，Esc 释放，点击窗口重新锁定）、
  1–9 / 滚轮切换快捷栏、F4 切换旁观相机（`FreeCameraPlugin`，`StreamingAnchor` 随之转移）。
- **射线**：`voxel_physics::raycast` 用 DDA 遍历格子，再对 `selection` 盒做 slab 求交，
  返回命中格、命中面法线和命中点，最远 5 格。
- **交互**：Gizmos 画选中框；左键设为空气；右键在命中格 + 法线处按放置规则放置，与玩家碰撞盒重叠时拒绝。
- **界面**：`bevy_ui` 准星和当前方块名称。

## 10. 错误处理

| 场景 | 处理 |
|---|---|
| 资产解析 / 引用缺失 | `RegistryError` / `AssetLoadError`（thiserror），error 日志后退出 |
| 贴图尺寸不一致 | 同上，指出贴图名和尺寸 |
| 编辑未加载区块 | `EditError::NotLoaded`，交互层忽略并记 debug |
| 后台任务 panic | Bevy 任务 panic 会在轮询时传播；用 `catch_unwind` 包裹任务体，把 panic 转成 `Err`，warn 日志后放回队列重试一次，第二次失败就放弃该区块 |

## 11. 测试与验证

单元测试放在 `#[cfg(test)] mod tests`，集成测试放在 crate 的 `tests/`（AGENTS.md 第 7 条）。

| crate | 用例 |
|---|---|
| voxel-chunk | 负数坐标换算；`Uniform` 展开为 `Dense`；`make_mut` 不影响已发出的快照；34³ 物化的边界 |
| voxel-block | 属性展开为状态；variants 顺序匹配；未覆盖状态报错；旋转后面法线和剔除方向正确；放置规则 |
| voxel-mesh | 单方块 6 个面；相邻方块 10 个面；Cutout 被不透明剔除；`cull_same`；角落 AO 取值与对角线翻转；半透明从远到近排序 |
| voxel-worldgen | 同种子结果确定；相邻区块的树在边界上拼接一致；洞穴不挖穿地表 4 格内 |
| voxel-physics | 撞墙停止；落地并置 `OnGround`；站在半砖上；负坐标下 DDA 命中正确的面 |
| voxel-assets | RON 示例解析；缺失引用报错信息含文件名 |
| voxel-world（`tests/`） | 无窗口 `App`（`MinimalPlugins` + `TaskPoolPlugin`）：原点附近区块达到就绪；边界编辑标记相邻区块；卸载后再加载时保留编辑 |

基准：`voxel-mesh`、`voxel-worldgen` 各一个 criterion bench（地表区块、山地区块）。

手动验证：运行游戏，检查地形、AO、树叶镂空阴影、水和玻璃的半透明排序、动画贴图、挖放与朝向，并截图记录。

每个阶段完成前运行：`cargo fmt --check`、`cargo clippy --workspace --tests --examples -- -D warnings`、
`cargo test --workspace`。

## 12. 实施顺序

1. 工作区骨架、依赖分组、迁移 `main.rs`。
2. voxel-block + voxel-chunk（含测试）。
3. voxel-mesh（含测试与基准）。
4. voxel-assets + voxel-render：加载示例方块，渲染一个静态区块。
5. voxel-worldgen（含测试与基准）。
6. voxel-world：流式加载、统计与日志。
7. voxel-physics + voxel-player：移动、碰撞、射线、挖放、快捷栏、旁观相机。
8. 半透明排序、贴图动画、环境光照与雾，最后手动验证。
