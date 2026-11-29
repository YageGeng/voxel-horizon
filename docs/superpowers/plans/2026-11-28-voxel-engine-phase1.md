# Voxel Engine Phase 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用 Bevy 0.20.1 搭建原创类 MC 体素引擎第一期：数据驱动方块/模型、纹理数组材质、噪声地形、异步流式区块、玩家移动与挖放。

**Architecture:** Cargo 工作区，5 个不依赖 Bevy 的纯 Rust crate（block / chunk / mesh / physics / worldgen）承载算法，5 个 Bevy crate（assets / render / world / player / game）各导出一个 Plugin 负责调度、资产与显示。区块数据以 `Arc<Chunk>` 快照交给 `AsyncComputeTaskPool`，结果带序号，过期即丢弃。

**Tech Stack:** Rust stable（edition 2024）、bevy 0.20.1、glam 0.33、ron 0.12、serde 1、fastnoise-lite 1.1、thiserror 2、tracing 0.1、typed-builder 0.23、criterion 0.8（仅 bench）。

**Spec:** `docs/superpowers/specs/2026-11-28-voxel-engine-phase1-design.md`（执行者必须同时阅读 spec；本计划中的 §x 均指 spec 章节）。

## Global Constraints

- 版本：`bevy = "0.20.1"`、`glam = "0.33"`、`ron = "0.12"`、`serde = { version = "1", features = ["derive"] }`、`fastnoise-lite = "1.1"`、`thiserror = "2"`、`tracing = "0.1"`、`typed-builder = "0.23"`、`criterion = "0.8"`。不得新增其他依赖，除非在任务中写明原因并征得用户同意。
- 所有依赖写在根 `[workspace.dependencies]`，按分组排列：内部 crate、引擎、数学、序列化、地形、基础设施、开发；组间空一行，组首写分类注释，组内按字母序（AGENTS.md 第 8、9 条）。子 crate 一律写 `{ workspace = true }`。
- 根 `Cargo.toml` 里用户定义的 `[workspace.lints.rust]` 和 `[workspace.lints.clippy]` 原样保留；每个 crate 都要写 `[lints] workspace = true`。pre-commit 以 `clippy --tests --examples -- -Dwarnings` 运行，所有 warn 级 lint 都按错误对待：
  - 非测试代码中禁用 `unwrap`、`expect`、`panic!`。确实需要依赖编译期不变量时，用 `#[expect(clippy::..., reason = "...")]` 并写清原因。
  - `indexing_slicing`：优先使用 `get` 和迭代器。热路径里下标"由构造保证在界内"的，在**最小的函数**上加 `#[expect(clippy::indexing_slicing, reason = "<为何在界内>")]`。
  - `cast_sign_loss`：有符号转无符号用 `i32::cast_unsigned()` 或 `u32::try_from`，不写 `as`。
  - `float_cmp`：测试中的浮点比较用 `(a - b).abs() < 1e-5`。
- `elided_lifetimes_in_paths = "deny"`：类型路径中的生命周期必须显式写出，例如 `Res<'_, T>`、`ResMut<'_, T>`、`Query<'_, '_, D, F>`、`Commands<'_, '_>`、`LoadContext<'_>`、`fmt::Formatter<'_>`。
- `unsafe_code = "deny"`：任何地方都不写 `unsafe`。
- rustfmt：`max_width = 80`，每个任务结束前运行 `cargo fmt --all`。
- AGENTS.md：
  - 新增函数写英文文档注释，非平凡逻辑写英文注释；
  - 超过 3 个字段的结构体使用 `#[derive(TypedBuilder)]`，`Option` 字段加 `#[builder(default)]`；
  - 克隆 `Arc` 写 `Arc::clone(&x)`；
  - 单参数且参数为项目类型的辅助逻辑，写成该类型的方法；
  - 共享上下文放进结构体，用方法操作；
  - 测试只能放在 `#[cfg(test)] mod tests` 或 crate 的 `tests/` 目录；
  - tracing 宏写全路径，如 `tracing::info!("...", x)`，不用结构化字段。
- 坐标约定：Y 轴向上；North = −Z、South = +Z、East = +X、West = −X。区块内索引为 `x + z * 32 + y * 1024`。
- 提交：AGENTS.md 规定，没有用户明确许可**不得 commit**。每个任务末尾的 Commit 步骤是：先征求许可；获准后运行 `pre-commit run --all-files`，再按 `.gitmessage` 写单行标题 `<type>(<scope>): <summary>`。仓库里 `scripts/check-rig-boundary.py` 不存在，这个 hook 会失败。遇到时停下来问用户，不要自行修改 hook 配置。

## Review Focus

1. **负坐标与区块边界**：世界坐标 −1、−32、−33 处的区块换算、编辑和射线命中都必须落在正确的区块和格子上。测试放在 Task 4 和 Task 7。
2. **在区块边界上编辑**：挖掉 x=31 或 x=0 的方块后，相邻区块的网格也要重建，不能留下透视洞。测试放在 Task 14。
3. **锚点快速移动**（F4 旁观相机飞行、传送）：在途任务数不超过上限；超出范围的区块被卸载，其任务被取消；被编辑过的区块数据保留。测试放在 Task 13 和 Task 14。
4. **未加载区块**：碰撞查询把未加载区块当作实心，玩家不会掉进未加载区域；出生点所在区块的数据就绪前不运行物理。测试放在 Task 7 和 Task 15。
5. **内容错误要指出具体文件**：贴图缺失、尺寸不一致、variants 未覆盖某个状态、`when` 里写了未知的属性值，报错信息都要包含文件名。测试放在 Task 3 和 Task 11。

---

### Task 1: 工作区骨架与 voxel-game 空窗口

**Files:**
- Modify: `Cargo.toml`
- Delete: `src/main.rs`
- Create: `crates/voxel-game/Cargo.toml`、`crates/voxel-game/src/main.rs`

**Interfaces:**
- Produces: 二进制 `voxel-game`，打开一个窗口；后续任务往根 `members` 和 `[workspace.dependencies]` 追加自己的 crate。

- [ ] **Step 1: 把根 `Cargo.toml` 改成虚拟清单**

  删掉 `[package]` 和 `[dependencies]`；保留用户的两张 lint 表；新增以下内容：
  - `[workspace]`：`resolver = "3"`，`members = ["crates/voxel-game"]`；
  - `[workspace.package]`：`edition = "2024"`，`version = "0.1.0"`；
  - `[workspace.dependencies]`：按 Global Constraints 的分组，先写入 `bevy`、`tracing`；
  - `[profile.dev]`：`opt-level = 1`；
  - `[profile.dev.package."*"]`：`opt-level = 3`。

- [ ] **Step 2: 创建 `crates/voxel-game/Cargo.toml`**

  `[package]` 继承 workspace 的 edition 和 version；`[lints] workspace = true`；依赖 `bevy`、`tracing`。
  features：`dev = ["bevy/dynamic_linking"]`，`trace = ["bevy/trace_tracy"]`。

- [ ] **Step 3: 实现 `main()`（`crates/voxel-game/src/main.rs`）**

  - 插件：`DefaultPlugins.set(LogPlugin { filter: "info,wgpu=error,naga=warn".into(), ..default() })`，并设置窗口标题为 `"Voxel Horizon"`；
  - 在 `Startup` 里打一条日志：`tracing::info!("voxel-horizon {} starting with {} compute threads", env!("CARGO_PKG_VERSION"), …)`，线程数用 `std::thread::available_parallelism`。

- [ ] **Step 4: 验证**

  Run: `cargo build -p voxel-game && cargo clippy --workspace --tests --examples -- -D warnings`
  Expected: 编译通过，零警告。

  Run: `timeout 20 cargo run -p voxel-game --features dev`
  Expected: 弹出窗口，日志中出现 `voxel-horizon 0.1.0 starting`。

- [ ] **Step 5: Commit**（需用户许可）：`build(workspace): convert to cargo workspace with voxel-game binary`

---

### Task 2: voxel-block 基础类型与资产文件格式

**Files:**
- Create: `crates/voxel-block/Cargo.toml`（依赖 glam、serde、thiserror、typed-builder；dev 依赖 ron）
- Create: `crates/voxel-block/src/lib.rs`、`id.rs`、`face.rs`、`aabb.rs`、`def.rs`、`texture.rs`
- Modify: 根 `Cargo.toml`（加入 members 和依赖）

**Interfaces:**
- Produces:
  - `BlockId(pub u16)`：`BlockId::AIR = BlockId(0)`，派生 `Copy, Eq, Hash, Ord, Debug, Default`；
  - `Face { Up, Down, North, South, East, West }`，提供：
    - `Face::ALL: [Face; 6]`；
    - `normal(self) -> IVec3`；
    - `opposite(self) -> Face`；
    - `index(self) -> usize`（按 ALL 中的顺序）；
    - `rotated(self, rotate_x: Quarter, rotate_y: Quarter) -> Face`；
  - `Quarter { R0, R90, R180, R270 }`，`impl TryFrom<u16> for Quarter`（只接受 0、90、180、270），提供 `rotate_point(self, axis: Axis, p: Vec3, center: Vec3) -> Vec3`；
  - `Axis { X, Y, Z }`；
  - `Aabb { min: Vec3, max: Vec3 }`：`FULL`（0..1）、`translated(self, by: Vec3)`、`intersects(&self, other: &Aabb) -> bool`（边界相接不算相交）、`union(&self, other: &Aabb) -> Aabb`；
  - 文件格式（serde `Deserialize`，`#[serde(deny_unknown_fields)]`）：
    - `BlockFile { properties: BTreeMap<String, Vec<String>> (default), variants: Vec<VariantFile> (default), model: Option<String>, textures: BTreeMap<String, String>, solid: bool, layer: Layer, cull_same: bool (default) }`；
    - `VariantFile { when: BTreeMap<String, String>, model: String, rotate_x: u16 (default 0), rotate_y: u16 (default 0) }`；
    - `ModelFile { shape: Shape }`；
    - `Shape::Cuboid { from: [u8; 3], to: [u8; 3], faces: BTreeMap<Face, FaceFile> }` 和 `Shape::Cross { texture: String }`；
    - `FaceFile { texture: String, cull: bool }`；
    - `Layer { Opaque, Cutout, Translucent }`；
    - `AnimFile { frame_time: f32 }`；
  - `TextureRef { base_layer: u16, frames: u8, frame_ms: u16 }` 和 `TextureTable(HashMap<String, TextureRef>)`，提供 `get(&self, name) -> Option<TextureRef>`。

- [ ] **Step 1: 写失败测试（`face.rs`、`def.rs` 的 `mod tests`）**

```rust
#[test] fn face_opposite_and_normals() {
    assert_eq!(Face::North.normal(), IVec3::NEG_Z);
    assert_eq!(Face::East.opposite(), Face::West);
}
#[test] fn rotate_y_90_maps_north_to_east() {
    assert_eq!(Face::North.rotated(Quarter::R0, Quarter::R90), Face::East);
    assert_eq!(Face::Up.rotated(Quarter::R0, Quarter::R90), Face::Up);
}
#[test] fn rotate_x_90_maps_up_to_north() {
    assert_eq!(Face::Up.rotated(Quarter::R90, Quarter::R0), Face::North);
}
#[test] fn quarter_rejects_non_right_angles() {
    assert!(Quarter::try_from(45).is_err());
}
#[test] fn parses_block_file_with_variants() {
    let src = r#"(properties: {"axis": ["y","x","z"]},
      variants: [(when: {"axis": "x"}, model: "column", rotate_x: 90, rotate_y: 90)],
      textures: {"end": "trunk_top", "side": "trunk_side"},
      solid: true, layer: Opaque)"#;
    let f: BlockFile = ron::from_str(src).unwrap();
    assert_eq!(f.variants[0].rotate_y, 90);
    assert!(!f.cull_same);
}
#[test] fn parses_cross_and_cuboid_models() { /* Cross(texture:"plant") 和 slab Cuboid to:(16,8,16) 都能解析 */ }
#[test] fn aabb_touching_is_not_intersecting() {
    let a = Aabb::FULL; let b = Aabb::FULL.translated(Vec3::X);
    assert!(!a.intersects(&b));
}
```

  旋转约定：`rotate_x` 绕 +X 轴按右手系旋转，`rotate_y` 绕 +Y 轴、从上往下看顺时针；先应用 x，再应用 y。上面的测试就是这套约定的定义。

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-block`
  Expected: 编译失败（类型尚未定义）。

- [ ] **Step 3: 实现上述类型**

  `Quarter::rotate_point` 绕 `center` 做 90° 倍数旋转，实现方式是对整数分量换位和变号，不用三角函数，避免浮点误差。

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-block && cargo clippy -p voxel-block --tests -- -D warnings`
  Expected: PASS，零警告。

- [ ] **Step 5: Commit**（需用户许可）：`feat(block): add block id, faces, aabb and content file formats`

---

### Task 3: voxel-block 注册表构建与烘焙

**Files:**
- Create: `crates/voxel-block/src/registry.rs`、`state.rs`、`bake.rs`、`error.rs`

**Interfaces:**
- Consumes: Task 2 的全部类型。
- Produces:
  - `BakedFace`（TypedBuilder）：
    - `corners: [Vec3; 4]`：格内 0..1 坐标，逆时针（从面外看）；
    - `uvs: [Vec2; 4]`；
    - `normal: Vec3`；
    - `cull: Option<Face>`；
    - `ao_face: Option<Face>`：只有轴对齐且贴在格子边界上的面才是 `Some`；
    - `texture: TextureRef`。
  - `BlockState`（TypedBuilder）：`block: u16`（在 `blocks` 中的下标）、`faces: Vec<BakedFace>`、`occludes: [bool; 6]`、`collision: Vec<Aabb>`、`selection: Vec<Aabb>`、`layer: Layer`、`solid: bool`。
  - `BlockDef`（TypedBuilder）：`name: String`、`first_state: BlockId`、`state_count: u16`、`properties: Vec<(String, Vec<String>)>`、`cull_same: bool`。
  - `BlockRegistry`，提供：
    - `state(&self, id: BlockId) -> &BlockState`：越界时返回空气的状态，不 panic；
    - `block_of(&self, id: BlockId) -> &BlockDef`；
    - `block_by_name(&self, name: &str) -> Option<u16>`；
    - `default_state(&self, block: u16) -> BlockId`；
    - `property(&self, id: BlockId, name: &str) -> Option<&str>`；
    - `with_property(&self, id: BlockId, name: &str, value: &str) -> Option<BlockId>`；
    - `placement_state(&self, block: u16, hit_normal: Face, look: Vec3) -> BlockId`；
    - `same_block(&self, a: BlockId, b: BlockId) -> bool`；
    - `state_count(&self) -> usize`。
  - `RegistryBuilder<'a> { blocks: &'a BTreeMap<String, BlockFile>, models: &'a HashMap<String, ModelFile>, textures: &'a TextureTable }`，提供 `build(self) -> Result<BlockRegistry, RegistryError>`。
  - `RegistryError`（thiserror），每个变体都带 `block: String`（文件名 stem）：
    - `MissingModel { block, model }`；
    - `MissingTextureSlot { block, slot }`；
    - `MissingTexture { block, texture }`；
    - `UncoveredState { block, state: String }`：state 写成 `"axis=x,half=top"` 这样的字符串；
    - `UnknownPropertyValue { block, property, value }`；
    - `BadRotation { block, value: u16 }`；
    - `ModelAndVariants { block }`：`model` 与 `variants` 同时给出或同时缺失时报此错；
    - `TooManyStates`：状态总数超过 u16 时报此错。

**算法要点**
- 状态 ID：0 为空气（内置，不对应文件）。方块按名字排序，从 1 开始依次分配连续区间。区间内的偏移量按属性做混合进制：属性按 BTreeMap 的键序排列，**第一个属性变化最快**；值的下标就是它在列表中的位置。
- 匹配 variant：取第一个 `when` 中的所有键值都与该状态相等的 variant。
- 烘焙 `Cuboid`：格内坐标除以 16。UV 规则：
  - Up、Down 面取 (x, z)；
  - North、South 面取 (x, 16−y)；
  - East、West 面取 (z, 16−y)；
  - UV 也除以 16。
- 先旋转顶点和面朝向，再计算 `cull`（旋转后的面）、`ao_face` 和 `occludes`。某侧的 `occludes` 为真，需要同时满足三点：layer 为 Opaque；该面贴在格子边界上；该面铺满整个 0..1 方形。
- `Cross`：两个对角面片，每个面片双面共 4 个面，`ao_face = None`，`collision` 为空，`selection = [Aabb { min: (0.15,0,0.15), max: (0.85,1,0.85) }]`。
- `Cuboid` 的 `collision` 是旋转后的盒子（`solid == false` 时为空）；`selection` 始终是旋转后的盒子。
- 放置规则：
  - 有 `axis` 属性的方块，取 `hit_normal` 所在的轴；
  - 有 `facing` 属性的方块，取 `-look` 在水平面上分量最大的方向，值为 `"north"`、`"south"`、`"east"`、`"west"` 之一；
  - 名为 `half` 的属性：`hit_normal` 为 Down，或者命中点在格子上半部时取 `top`（由调用方把判断结果作为 `hit_normal` 传入，第一期只按 `hit_normal` 判定）；
  - 其他属性取默认值。

- [ ] **Step 1: 写失败测试（`bake.rs` 的 `mod tests`，用内联 RON 构造 blocks、models 和 TextureTable）**

```rust
#[test] fn air_is_state_zero_and_blocks_follow_name_order() {
    // 输入方块 "stone"、"dirt" → dirt 的默认状态为 BlockId(1)，stone 为 BlockId(2)
}
#[test] fn properties_expand_to_contiguous_states() {
    // log 有 axis:[y,x,z] → state_count == 3；property(BlockId(first+1), "axis") == Some("x")
}
#[test] fn first_matching_variant_wins() { /* 两个 variant 都能匹配时，用第一个的 model */ }
#[test] fn uncovered_state_names_block_and_state() {
    let err = build_with(/* axis 只覆盖了 y */).unwrap_err();
    assert_eq!(err.to_string(), "block `log`: no variant matches state `axis=x`");
}
#[test] fn unknown_property_value_in_when_is_error() { /* when: {"axis":"w"} → UnknownPropertyValue */ }
#[test] fn missing_texture_names_block() { /* MissingTexture { block: "grass", texture: "grass_top" } */ }
#[test] fn full_cube_occludes_all_sides_slab_only_bottom() {
    // cube_all 的状态 occludes == [true; 6]；slab_bottom 只有 Down 为 true
}
#[test] fn cutout_cube_occludes_nothing() { /* layer: Cutout → occludes == [false; 6] */ }
#[test] fn column_rotated_for_axis_x_has_end_texture_on_east() {
    // axis=x 状态里 cull==Some(East) 的面使用 "trunk_top" 对应的 TextureRef
}
#[test] fn slab_collision_is_half_height() { /* collision == [Aabb{min:(0,0,0),max:(1,0.5,1)}] */ }
#[test] fn cross_has_no_collision_and_no_ao() {}
#[test] fn placement_axis_follows_hit_normal() {
    // placement_state(log, Face::East, look) 的 axis 为 "x"
}
#[test] fn placement_facing_opposes_look() {
    // look = (0,0,-1)，即朝北看 → facing == "south"
}
```

  错误文本格式统一为 `` block `<name>`: <描述> ``，用 thiserror 的 `#[error(...)]` 实现。各变体的描述依次为：
  - `no variant matches state \`{state}\``
  - `model \`{model}\` not found`
  - `texture slot \`{slot}\` not defined`
  - `texture \`{texture}\` not found`
  - `unknown value \`{value}\` for property \`{property}\``
  - `rotation {value} is not a multiple of 90`
  - `exactly one of \`model\` or \`variants\` is required`

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-block`
  Expected: 编译失败。

- [ ] **Step 3: 按上面的算法实现 `RegistryBuilder::build`**

  烘焙由 `RegistryBuilder` 的方法分步完成（展开状态 → 匹配 variant → 烘焙模型），不要写成一串自由函数。

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-block && cargo clippy -p voxel-block --tests -- -D warnings`
  Expected: PASS。

- [ ] **Step 5: Commit**（需用户许可）：`feat(block): build block registry with states, variants and baked faces`

---

### Task 4: voxel-chunk 坐标、存储与邻居快照

**Files:**
- Create: `crates/voxel-chunk/Cargo.toml`（依赖 voxel-block、glam）
- Create: `crates/voxel-chunk/src/lib.rs`、`coords.rs`、`chunk.rs`、`neighborhood.rs`

**Interfaces:**
- Produces:
  - 常量：`CHUNK_SIZE: i32 = 32`、`CHUNK_VOLUME: usize = 32768`、`WORLD_MIN_CHUNK_Y: i32 = -4`、`WORLD_MAX_CHUNK_Y: i32 = 8`（不含）、`PADDED: i32 = 34`。
  - `ChunkPos(pub IVec3)`，提供：
    - `from_world(cell: IVec3) -> (ChunkPos, LocalPos)`；
    - `origin(self) -> IVec3`；
    - `in_world(self) -> bool`；
    - `neighbors(self) -> impl Iterator<Item = (IVec3, ChunkPos)>`：26 个邻居，附带偏移；
    - `distance_sq(self, other: ChunkPos) -> i32`。
  - `LocalPos(UVec3)`：`new(x, y, z) -> Option<LocalPos>`，`index(self) -> usize`。
  - `Chunk { Uniform(BlockId), Dense(Box<[BlockId; CHUNK_VOLUME]>) }`，提供：
    - `get(&self, p: LocalPos) -> BlockId`；
    - `set(&mut self, p: LocalPos, id: BlockId) -> BlockId`：返回旧值；
    - `uniform(&self) -> Option<BlockId>`；
    - `from_fn(f: impl FnMut(LocalPos) -> BlockId) -> Chunk`：结果全部相同时返回 `Uniform`。
  - `Chunk` 派生 `Clone, PartialEq, Eq, Debug`（`Arc::make_mut` 与确定性测试需要）。
  - `ChunkNeighborhood { chunks: [Option<Arc<Chunk>>; 27] }`，提供：
    - `new(center: Arc<Chunk>) -> Self`；
    - `insert(&mut self, offset: IVec3, chunk: Arc<Chunk>)`；
    - `center(&self) -> &Chunk`；
    - `materialize(&self, out: &mut PaddedBlocks)`。
  - `PaddedBlocks(Box<[BlockId; 34*34*34]>)`，提供：
    - `new() -> Self`；
    - `get(&self, x: i32, y: i32, z: i32) -> BlockId`：坐标范围为 −1..=32，越界返回 AIR；
    - `stride() -> (usize, usize, usize)`：返回 `(1, 34, 34*34)`。

- [ ] **Step 1: 写失败测试**

```rust
#[test] fn negative_world_coords_map_to_previous_chunk() {
    let (c, l) = ChunkPos::from_world(IVec3::new(-1, -33, 32));
    assert_eq!(c, ChunkPos(IVec3::new(-1, -2, 1)));
    assert_eq!(l, LocalPos::new(31, 31, 0).unwrap());
}
#[test] fn uniform_expands_on_first_different_write() {
    let mut c = Chunk::Uniform(BlockId::AIR);
    let p = LocalPos::new(1, 2, 3).unwrap();
    assert_eq!(c.set(p, BlockId(5)), BlockId::AIR);
    assert!(matches!(c, Chunk::Dense(_)));
    assert_eq!(c.get(p), BlockId(5));
}
#[test] fn writing_same_value_keeps_uniform() {}
#[test] fn make_mut_does_not_affect_snapshot() {
    let mut a = Arc::new(Chunk::Uniform(BlockId(1)));
    let snap = Arc::clone(&a);
    Arc::make_mut(&mut a).set(LocalPos::new(0,0,0).unwrap(), BlockId(2));
    assert_eq!(snap.get(LocalPos::new(0,0,0).unwrap()), BlockId(1));
}
#[test] fn materialize_copies_neighbor_border() {
    // East 邻居（+X）在本地 x=0 处为 BlockId(7) → padded.get(32, y, z) == BlockId(7)
    // 缺失的邻居 → padded.get(-1, 0, 0) == AIR
}
#[test] fn from_fn_collapses_to_uniform() {}
#[test] fn chunk_y_outside_world_is_not_in_world() {
    assert!(!ChunkPos(IVec3::new(0, 8, 0)).in_world());
    assert!(ChunkPos(IVec3::new(0, -4, 0)).in_world());
}
```

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-chunk`
  Expected: 编译失败。

- [ ] **Step 3: 实现**

  - `Chunk` 派生 `Clone`（`Arc::make_mut` 需要）。
  - `materialize` 按 x 行复制：Dense 邻居用 `copy_from_slice` 拷贝相应的行段，Uniform 邻居用 `fill`。
  - 下标保证在界内的最小函数上加 `#[expect(clippy::indexing_slicing, reason = ...)]`。

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-chunk && cargo clippy -p voxel-chunk --tests -- -D warnings`
  Expected: PASS。

- [ ] **Step 5: Commit**（需用户许可）：`feat(chunk): add chunk storage, coordinates and neighbourhood snapshot`

---

### Task 5: voxel-mesh 面剔除与 AO 网格生成

**Files:**
- Create: `crates/voxel-mesh/Cargo.toml`（依赖 voxel-block、voxel-chunk、glam；dev 依赖 criterion，并配置 `[[bench]] name = "mesh" harness = false`）
- Create: `crates/voxel-mesh/src/lib.rs`、`buffers.rs`、`mesher.rs`、`ao.rs`、`benches/mesh.rs`

**Interfaces:**
- Consumes: `BlockRegistry::state`、`BakedFace`、`ChunkNeighborhood::materialize`、`PaddedBlocks::get`。
- Produces:
  - `MeshBuffers`，字段均为 `pub`：
    - `positions: Vec<[f32; 3]>`、`normals: Vec<[f32; 3]>`、`uv0: Vec<[f32; 2]>`、`uv1: Vec<[f32; 2]>`、`colors: Vec<[f32; 4]>`、`indices: Vec<u32>`；
    - `quad_centers: Vec<Vec3>`：只在 translucent 中填写；
    - 方法 `is_empty(&self) -> bool`、`quad_count(&self) -> usize`。
  - `ChunkMeshData { solid: MeshBuffers, translucent: MeshBuffers }`，提供 `is_empty(&self) -> bool`。
  - `MeshScratch { padded: PaddedBlocks }`，提供：
    - `new() -> Self`；
    - `with_thread_local<R>(f: impl FnOnce(&mut MeshScratch) -> R) -> R`：内部用 `thread_local!` 加 `RefCell`。
  - `ChunkMesher<'a> { registry: &'a BlockRegistry, neighborhood: &'a ChunkNeighborhood, scratch: &'a mut MeshScratch }`，提供 `build(self) -> ChunkMeshData`。
  - 常量 `AO_BRIGHTNESS: [f32; 4] = [0.45, 0.6, 0.8, 1.0]`（按 AO 等级 0..=3 索引）。
  - `UV_1` 编码：`[base_layer as f32, (frames as u32 | (frame_ms as u32) << 8) as f32]`。

**算法要点**
- **快速跳过**：中心区块是 Uniform 空气时，返回空数据。中心区块是 Uniform，且该状态 `occludes == [true; 6]`，且 6 个面邻居都是同样"全遮挡"的 Uniform 时，也返回空数据。
- **剔除**：面的 `cull = Some(d)` 时，取邻格 n = `padded.get(p + d.normal())`：
  - `registry.state(n).occludes[d.opposite().index()]` 为真，剔除；
  - 方块设置了 `cull_same` 且 `same_block(self, n)`，剔除。
- **AO**：只处理 `ao_face = Some(f)` 的面。对每个角，在面外侧那一层上取两个侧邻格 s1、s2 和一个角邻格 c，判定标准是"该格状态的 `occludes` 全为真"。

```rust
let level = if s1 && s2 { 0 } else { 3 - (s1 as u8 + s2 as u8 + c as u8) };
```

  四个角的 AO 满足 `ao[0] + ao[2] < ao[1] + ao[3]` 时，三角形改用另一条对角线划分（0-1-3、1-2-3）。
- **分层**：Opaque 和 Cutout 写入 solid，Translucent 写入 translucent，同时记录四边形中心（区块内坐标）。
- 顶点位置 = 格子坐标 + `corners`；COLOR = `[b, b, b, 1.0]`，其中 b 是 AO 对应的亮度；没有 AO 的面 b = 1.0。

- [ ] **Step 1: 写失败测试**

  测试里手写一个小注册表：stone（cube_all，Opaque）、leaves（Cutout）、glass（Translucent，`cull_same`）。

```rust
#[test] fn single_block_has_six_quads() { assert_eq!(mesh(&[(p0, stone)]).solid.quad_count(), 6); }
#[test] fn adjacent_blocks_share_hidden_faces() { /* 两块相邻的石头 → 10 个四边形 */ }
#[test] fn cutout_face_is_culled_by_opaque_only() {
    // 石头挨着树叶：石头朝向树叶的面保留，树叶朝向石头的面剔除 → solid 共 11 个四边形
}
#[test] fn glass_culls_same_block() { /* 两块相邻玻璃 → translucent 共 10 个，solid 为 0 */ }
#[test] fn translucent_records_quad_centers() { /* quad_centers.len() == quad_count() */ }
#[test] fn ao_corner_fully_occluded_is_level_zero() {
    // 方块在 (1,0,1)，上方有 (0,1,1) 和 (1,1,0) 两块石头
    // → 该方块 Up 面在 (1,1,1) 角处的亮度为 AO_BRIGHTNESS[0]
}
#[test] fn open_face_has_full_brightness() {}
#[test] fn neighbor_chunk_blocks_cull_border_face() {
    // 中心区块 (31,0,0) 处有石头，East 邻居区块 (0,0,0) 处也有石头 → 中心区块的石头只有 5 个面
}
#[test] fn uniform_air_chunk_is_empty() {}
#[test] fn uv1_packs_animation() {
    // TextureRef{base_layer:3, frames:4, frame_ms:150} → uv1 == [3.0, (4 | 150 << 8) as f32]
}
```

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-mesh`
  Expected: 编译失败。

- [ ] **Step 3: 实现**

  - `ChunkMesher::build`：先 `materialize` 到 `scratch.padded`，再在三重循环中查询状态的面表。热循环里不做分配；预留容量的规则是 `Vec::with_capacity(上一次的长度)`。
  - `benches/mesh.rs`：分别测量一个"上半是空气、下半是石头、中间平面上散布树叶和玻璃"的区块，以及一个全随机的区块。

- [ ] **Step 4: 运行测试与基准**

  Run: `cargo test -p voxel-mesh && cargo bench -p voxel-mesh -- --quick`
  Expected: 测试 PASS；记录基准耗时，目标为平均 ≤ 1 ms（§2.3）。超出目标时在任务报告里写明，不阻塞后续任务。

- [ ] **Step 5: Commit**（需用户许可）：`feat(mesh): add face-culling mesher with ambient occlusion`

---

### Task 6: voxel-mesh 半透明排序

**Files:**
- Modify: `crates/voxel-mesh/src/buffers.rs`

**Interfaces:**
- Produces: `MeshBuffers::sort_back_to_front(&mut self, eye: Vec3)`。`eye` 为区块内坐标；按四边形中心到 `eye` 的距离平方从大到小重写 `indices`。每个四边形占 6 个索引，并且保持它原来的对角线划分方向。

- [ ] **Step 1: 写失败测试**

```rust
#[test] fn sorts_far_quads_first() {
    // 两个四边形中心分别在 (0,0,0) 和 (10,0,0)，eye=(12,0,0) → 排序后前 6 个索引属于中心 (0,0,0) 的四边形
}
#[test] fn sorting_preserves_triangle_split() { /* 排序后每个四边形的 6 个索引仍是原来那一组，只是整体换了位置 */ }
```

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-mesh sort`
  Expected: FAIL。

- [ ] **Step 3: 实现**

  先生成四边形顺序，用 `sort_unstable_by` 加 `f32::total_cmp`；再按新顺序重建 `indices` 和 `quad_centers`。

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-mesh`
  Expected: PASS。

- [ ] **Step 5: Commit**（需用户许可）：`feat(mesh): sort translucent quads back to front`

---

### Task 7: voxel-physics 碰撞扫掠与 DDA 射线

**Files:**
- Create: `crates/voxel-physics/Cargo.toml`（依赖 voxel-block、glam）
- Create: `crates/voxel-physics/src/lib.rs`、`query.rs`、`sweep.rs`、`raycast.rs`

**Interfaces:**
- Consumes: `Aabb`、`Face`。
- Produces:
  - `trait SolidQuery`：
    - `fn collision_boxes(&self, cell: IVec3) -> &[Aabb]`：格内 0..1 坐标；
    - `fn selection_boxes(&self, cell: IVec3) -> &[Aabb]`。
  - `VoxelCollider<'a, Q: SolidQuery> { query: &'a Q }`，提供：
    - `new(query: &'a Q) -> Self`；
    - `sweep(&self, body: Aabb, delta: Vec3) -> Sweep`；
    - `raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<RayHit>`。
  - `Sweep { delta: Vec3, blocked: BVec3 }`。
  - `RayHit { cell: IVec3, face: Face, point: Vec3 }`。
  - 常量 `SKIN: f32 = 1e-4`：分轴移动时与碰撞面保持的间隙。

**算法要点**
- `sweep`：按 Y、X、Z 的顺序逐轴处理。对每个轴，收集"移动前盒子 ∪ 移动后盒子"覆盖到的格子里的碰撞盒，把该轴位移裁剪到最近的碰撞面减去 SKIN。被裁剪的轴在 `blocked` 里置真，然后移动盒子，再处理下一个轴。
- `raycast`：Amanatides–Woo DDA 逐格前进。对每个格子的 `selection_boxes` 做 slab 求交，取 t 最小的命中；`face` 是进入面的法线方向。超过 `max_dist` 时返回 `None`。

- [ ] **Step 1: 写失败测试**

  测试实现一个 `FlatWorld`：y < 0 的格子是 FULL 方块；`(3,0,0)` 处是 FULL 方块（墙）；`(5,0,0)` 处是下半砖。

```rust
#[test] fn falls_and_lands_on_ground() {
    let s = c.sweep(player_at(0.5, 2.0, 0.5), Vec3::new(0.0, -5.0, 0.0));
    assert!(s.blocked.y);
    assert!((s.delta.y + 2.0).abs() < 1e-3);
}
#[test] fn wall_stops_horizontal_motion() { /* 从 x=1.5 向 +x 移动 5 → 停在 x_max ≈ 3.0 - SKIN */ }
#[test] fn stands_on_bottom_slab() { /* 在 (5.5, 2, 0.5) 下落 → 脚底停在 y ≈ 0.5 */ }
#[test] fn unloaded_world_blocks_everything() { /* 所有格子都返回 [Aabb::FULL] 的 query → 任何方向的位移都被阻挡 */ }
#[test] fn ray_hits_wall_face_west() {
    let hit = c.raycast(Vec3::new(1.5, 0.5, 0.5), Vec3::X, 5.0).unwrap();
    assert_eq!(hit.cell, IVec3::new(3, 0, 0)); assert_eq!(hit.face, Face::West);
}
#[test] fn ray_with_negative_coords_hits_correct_cell() {
    // 世界里只有 (-33, -1, -2) 一个方块，从 (-30.5, -0.5, -1.5) 沿 -X 发射 → 命中 cell (-33,-1,-2)，face East
}
#[test] fn ray_ignores_space_above_slab() { /* 从 (5.5, 0.9, -1) 沿 +Z 发射，命中点在半砖上方 → None（最远 3） */ }
#[test] fn ray_out_of_range_is_none() {}
```

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-physics`
  Expected: 编译失败。

- [ ] **Step 3: 按上面的算法实现**

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-physics && cargo clippy -p voxel-physics --tests -- -D warnings`
  Expected: PASS。

- [ ] **Step 5: Commit**（需用户许可）：`feat(physics): add aabb sweep collision and dda raycast`

---

### Task 8: voxel-worldgen 配置、高度与地表

**Files:**
- Create: `crates/voxel-worldgen/Cargo.toml`（依赖 voxel-block、voxel-chunk、glam、serde、thiserror、fastnoise-lite、typed-builder；dev 依赖 ron、criterion；`[[bench]] name = "worldgen" harness = false`）
- Create: `crates/voxel-worldgen/src/lib.rs`、`config.rs`、`ids.rs`、`noise.rs`、`surface.rs`、`generator.rs`

**Interfaces:**
- Consumes: `BlockRegistry::block_by_name`、`default_state`、`Chunk::from_fn`、`ChunkPos`。
- Produces:
  - `WorldgenConfig`（serde，TypedBuilder）：
    - `seed: i32`、`continent_frequency: f32`、`detail_frequency: f32`、`mountain_frequency: f32`、`biome_frequency: f32`；
    - `height_spline: Vec<[f32; 2]>`：(噪声值 −1..1, 高度) 的点列，按噪声值升序；
    - `snow_line: i32`、`dirt_depth: i32`；
    - `cave_frequency: f32`、`cave_threshold: f32`、`cave_min_depth: i32`；
    - `tree_chance: f32`；
    - `ores: Vec<OreConfig>`；
    - `blocks: WorldgenBlocks`。
  - `OreConfig { block: String, min_y: i32, max_y: i32, chance: f32 }`。
  - `WorldgenBlocks { grass, snowy_grass, dirt, stone, sand, snow, log, leaves: String }`。
  - `WorldgenIds::resolve(blocks: &WorldgenBlocks, ores: &[OreConfig], registry: &BlockRegistry) -> Result<WorldgenIds, WorldgenError>`；`WorldgenError::UnknownBlock { field: String, name: String }`。
  - `Biome { Plains, Desert, Snowy }`。
  - `TerrainGenerator { config: Arc<WorldgenConfig>, ids: WorldgenIds, noise: TerrainNoise }`，提供：
    - `new(config: Arc<WorldgenConfig>, ids: WorldgenIds) -> Self`；
    - `surface_height(&self, x: i32, z: i32) -> i32`；
    - `biome(&self, x: i32, z: i32) -> Biome`；
    - `generate(&self, pos: ChunkPos) -> Chunk`。

**算法要点**
- `surface_height`：
  - 大陆噪声 c（OpenSimplex2，FBm 4 个八度）先经过 `height_spline` 分段线性映射；
  - 映射值超过 60 后叠加 `ridged(mountain) * (h - 60) * 0.8`；
  - 细节噪声先做 domain warp，再乘 6 后叠加。
- `biome`：温度噪声 t 和湿度噪声 m 的规则为：`t < -0.3` 为 Snowy；`t > 0.35 && m < 0` 为 Desert；其余为 Plains。
- 列填充（`surface.rs`）：设该列地表高度为 h。
  - y > h：空气；
  - y == h：Plains 取 grass（h ≥ snow_line 时取 snowy_grass），Desert 取 sand，Snowy 取 snowy_grass；
  - h − dirt_depth < y < h：沙漠取 sand，其他取 dirt；
  - 更低：stone。
- 32×32 列的高度和生物群系先一次性算好，存进栈上数组，再用 `Chunk::from_fn` 填充。

- [ ] **Step 1: 写失败测试**

```rust
#[test] fn same_seed_same_chunk() { assert_eq!(g.generate(p), g.generate(p)); }
#[test] fn different_seed_differs() {}
#[test] fn column_layers_follow_surface() {
    let h = g.surface_height(10, 10);
    // 取出该格所在区块：h 处是 grass/sand/snowy_grass 之一，h+1 处是空气，h-dirt_depth-1 处是 stone
}
#[test] fn chunk_above_terrain_is_uniform_air() { assert_eq!(g.generate(ChunkPos(IVec3::new(0, 7, 0))).uniform(), Some(BlockId::AIR)); }
#[test] fn unknown_block_name_reports_field() {
    // blocks.sand = "sandd" → WorldgenError::UnknownBlock { field: "sand", name: "sandd" }
}
#[test] fn config_parses_from_ron() { /* 解析 assets/worldgen.ron 的内联副本 */ }
```

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-worldgen`
  Expected: 编译失败。

- [ ] **Step 3: 实现**

  `TerrainNoise` 持有各张 `FastNoiseLite` 实例，种子分别为 `seed`、`seed+1`、`seed+2`……；它提供 `continent`、`detail`、`mountain`、`temperature`、`humidity`、`cave_a`、`cave_b` 这些方法。

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-worldgen`
  Expected: PASS。

- [ ] **Step 5: Commit**（需用户许可）：`feat(worldgen): add heightmap, biomes and surface layering`

---

### Task 9: voxel-worldgen 洞穴、矿石与树

**Files:**
- Create: `crates/voxel-worldgen/src/caves.rs`、`ores.rs`、`trees.rs`、`hash.rs`、`benches/worldgen.rs`
- Modify: `crates/voxel-worldgen/src/generator.rs`

**Interfaces:**
- Produces（均为 crate 内部）：
  - `CaveField::sample(&self, origin: IVec3) -> CaveField`：5×5×5 粗网格，覆盖 0..=32、步长 8（spec 写的是 4×4×4 网格单元，即 5 个格点）；
  - `CaveField::is_cave(&self, local: UVec3) -> bool`：三线性插值；
  - `column_hash(seed: i32, x: i32, z: i32, salt: u32) -> u64`：SplitMix64 风格，叶子级算法；
  - `TreePlacer::place_into(&self, pos: ChunkPos, chunk: &mut Chunk)`。

**算法要点**
- 洞穴：插值得到的 |a| 和 |b| 同时小于 `cave_threshold`，并且 y < h − `cave_min_depth` 时，把该格挖空。
- 矿石：位于石头内、y 在 [min_y, max_y] 之间、并且 `column_hash(seed, x, z, salt = y ^ ore_index) / u64::MAX < chance` 时替换为矿石。
- 树：
  - 扫描区块范围向外扩 2 格的所有列，满足以下条件就长一棵树：生物群系为 Plains、地表是 grass、`hash < tree_chance`、且地表 y 落在本区块高度范围往下 7 格之内（树冠可能伸进本区块）；
  - 树干高 4–6 格（由 hash 决定）；树冠是树干顶部的 5×5×2 加 3×3×2 层，四个角由 hash 决定是否去掉；
  - 树叶只覆盖空气，树干覆盖任意方块；只写入落在本区块内的格子。

- [ ] **Step 1: 写失败测试**

```rust
#[test] fn caves_never_breach_top_layers() {
    // 在 16 个区块里检查：任一列的 y ∈ (h - cave_min_depth, h] 范围内都没有被挖空
}
#[test] fn trees_match_across_chunk_border() {
    // 找一个树根在区块 x=31 列的种子和位置（测试内遍历种子，直到 surface 列的 hash 满足条件），
    // 分别生成该区块和东侧邻居：邻居 x=0..=1 处的树叶，与"把两个区块拼成一个虚拟区域"时的预期一致
    // （直接在两个 Chunk 上检查：邻居 (0, y, z) 有树叶，当且仅当树冠模型在世界坐标该点有树叶）
}
#[test] fn ores_only_replace_stone_in_range() {}
#[test] fn generation_remains_deterministic_with_features() {}
```

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-worldgen`
  Expected: FAIL。

- [ ] **Step 3: 实现并接入 `TerrainGenerator::generate`**

  顺序：列填充 → 洞穴 → 矿石 → 树。`benches/worldgen.rs` 测量地表区块 `(0,0,0)` 和山地区块。

- [ ] **Step 4: 运行测试与基准**

  Run: `cargo test -p voxel-worldgen && cargo bench -p voxel-worldgen -- --quick`
  Expected: PASS；生成耗时目标平均 ≤ 2 ms，记录结果。

- [ ] **Step 5: Commit**（需用户许可）：`feat(worldgen): add caves, ores and cross-chunk trees`

---

### Task 10: 内容资产（Kenney 贴图与 RON 定义）

**Files:**
- Create: `assets/textures/blocks/*.png`、`assets/textures/LICENSE-kenney.txt`
- Create: `assets/textures/blocks/water.png`（帧条）和 `water.anim.ron`
- Create: `assets/models/{cube_all,cube_top_bottom,column,orientable,slab_bottom,slab_top,cross}.model.ron`
- Create: `assets/blocks/{grass,snowy_grass,dirt,stone,sand,snow,log,planks,leaves,glass,water,coal_ore,iron_ore,stone_slab,carved_log,tall_grass}.block.ron`
- Create: `assets/worldgen.ron`、`assets/hotbar.ron`

**Interfaces:**
- Produces: 以下贴图名，即 `textures/blocks/` 下的文件 stem：`grass_top`、`dirt_grass`、`dirt`、`dirt_snow`、`snow`、`stone`、`sand`、`trunk_top`、`trunk_side`、`wood`、`leaves`、`glass`、`water`、`stone_coal`、`stone_iron`、`grass_plant`。

- [ ] **Step 1: 获取素材**

  请用户从 https://kenney.nl/assets/voxel-pack 手动下载 Voxel Pack，解压到 `/tmp/kenney-voxel/`（不要放进仓库）。
  按上面的名字把对应的 PNG 复制到 `assets/textures/blocks/`；Kenney 原文件名与此不同时就重命名（例如植物贴图改名为 `grass_plant`）。
  把包内的 License 文本复制为 `assets/textures/LICENSE-kenney.txt`。

- [ ] **Step 2: 生成水的动画帧条**

  用 ImageMagick（`magick`）把 `water.png` 每次纵向循环平移 16 px，生成 8 帧，竖向拼接成 128×1024，覆盖写回 `water.png`。`water.anim.ron` 内容为 `(frame_time: 0.15)`。生成命令只记录在任务报告里，仓库里不保留脚本。

- [ ] **Step 3: 编写模型**

  - `cube_all`：槽位 `all`；
  - `cube_top_bottom`：槽位 `top`、`bottom`、`side`；
  - `column`：槽位 `end`、`side`；
  - `orientable`：North 面用 `front`，Up、Down 面用 `end`，其余面用 `side`；
  - `slab_bottom`：from (0,0,0) 到 (16,8,16)，Up 面 `cull: false`，其余面 `cull: true`；
  - `slab_top`：from (0,8,0) 到 (16,16,16)，Down 面 `cull: false`；
  - `cross`：槽位 `plant`。

- [ ] **Step 4: 编写方块**

  按 spec §4.3 的格式：
  - `log`：属性 `axis`，用 `column` 模型；
  - `carved_log`：属性 `facing: ["north", "south", "east", "west"]`，用 `orientable` 模型，rotate_y 依次为 0、180、90、270；
  - `stone_slab`：属性 `half: ["bottom", "top"]`；
  - `leaves`、`tall_grass`：Cutout；
  - `glass`、`water`：Translucent，`cull_same: true`；
  - `water`：`solid: false`；
  - `tall_grass`：`solid: false`。

- [ ] **Step 5: 编写 `worldgen.ron` 与 `hotbar.ron`**

  - `worldgen.ron`：seed 为 `20261128`；`height_spline` 为 `[[-1.0, 10.0], [-0.2, 40.0], [0.3, 70.0], [1.0, 180.0]]`；snow_line 为 140，dirt_depth 为 3；cave_threshold 为 0.08，cave_min_depth 为 4；tree_chance 为 0.02；矿石为 coal_ore（y −128..120，chance 0.012）和 iron_ore（y −128..60，chance 0.006）。
  - `hotbar.ron`：`["grass", "dirt", "stone", "planks", "log", "carved_log", "glass", "water", "stone_slab"]`。

- [ ] **Step 6: 验证**

  Run: `cargo test -p voxel-worldgen config_parses_from_ron`
  Expected: PASS。如果 Task 8 的测试用的是内联副本，就把它改为 `include_str!("../../../assets/worldgen.ron")`，确保测试的是真实文件。

- [ ] **Step 7: Commit**（需用户许可）：`feat(assets): add cc0 block textures and content definitions`

---

### Task 11: voxel-assets 资产加载与内容组装

**Files:**
- Create: `crates/voxel-assets/Cargo.toml`（依赖 voxel-block、voxel-worldgen、bevy、ron、serde、thiserror、tracing）
- Create: `crates/voxel-assets/src/lib.rs`、`state.rs`、`loader.rs`、`handles.rs`、`texture_array.rs`、`assemble.rs`、`error.rs`
- Test: `crates/voxel-assets/tests/load_content.rs`

**Interfaces:**
- Consumes: `BlockFile`、`ModelFile`、`AnimFile`、`TextureTable`、`TextureRef`、`RegistryBuilder`、`WorldgenConfig`。
- Produces:
  - `GameState { #[default] Loading, InGame }`（派生 `States`）。
  - 资产类型（派生 `Asset, TypePath`）：`BlockAsset(pub BlockFile)`、`ModelAsset(pub ModelFile)`、`AnimAsset(pub AnimFile)`、`WorldgenAsset(pub WorldgenConfig)`、`HotbarAsset(pub Vec<String>)`。
  - `RonLoader<A>`：泛型 `AssetLoader`，按扩展名注册，分别是 `block.ron`、`model.ron`、`anim.ron`、`worldgen.ron`、`hotbar.ron`。错误类型 `RonLoadError`，包装 IO 错误和带行列号的 `ron::error::SpannedError`。
  - Bevy 资源：
    - `Blocks(pub Arc<BlockRegistry>)`；
    - `BlockTextures(pub Handle<Image>)`；
    - `WorldgenSettings(pub Arc<WorldgenConfig>)`；
    - `Hotbar(pub Vec<u16>)`：方块下标。
  - `TextureArrayBuilder`：`push(&mut self, name: &str, image: &Image, anim: Option<&AnimFile>) -> Result<(), ContentError>`；`finish(self) -> (Image, TextureTable)`。
  - `ContentError`（thiserror）：
    - `TextureSize { texture, expected: UVec2, actual: UVec2 }`；
    - `BadAnimStrip { texture }`：高度不是宽度的整数倍；
    - `Registry(#[from] RegistryError)`；
    - `UnknownHotbarBlock { name }`；
    - `Load { path }`。
  - `VoxelAssetsPlugin`。

**流程**
- `OnEnter(Loading)`：`load_folder("blocks")`、`load_folder("models")`、`load_folder("textures/blocks")`，以及 `load("worldgen.ron")`、`load("hotbar.ron")`，句柄存进 `LoadingHandles` 资源；记录开始时间；`tracing::info!` 加载开始。
- `Update`，`run_if(in_state(Loading))`：
  - 有任一句柄的 `LoadState::Failed` → `tracing::error!` 写出路径和错误，然后写 `AppExit::error()`；
  - 全部 `is_loaded_with_dependencies` → 调用 `ContentAssembler` 组装。
- `ContentAssembler<'a>`：持有 `Res<Assets<…>>` 的引用和 `LoadedFolder` 的引用，提供方法 `assemble(self, images: &mut Assets<Image>) -> Result<Content, ContentError>`。资产名取路径的文件 stem，即去掉第一个 `.` 之后的所有部分。
  - 成功：插入四个资源；`tracing::info!` 写出方块数、状态数、纹理层数、动画贴图数和耗时；切换到 `InGame`；
  - 失败：`tracing::error!("content assembly failed: {}", err)`，然后 `AppExit::error()`。
- 纹理数组：
  - 校验所有图片尺寸都等于第一张图片的宽 × 宽（动画帧条的高度是宽的整数倍），按名字排序后依次追加层；
  - 用 `Image::new` 创建 `TextureDimension::D2`，`depth_or_array_layers = 层数`，格式为 `Rgba8UnormSrgb`（源图不是这个格式就先 `convert`）；
  - 采样器：mag 为 Nearest，min 和 mipmap 为 Linear；
  - mipmap 使用 Bevy 0.20 的自动生成功能（见发布说明 "Automatic Mipmap Generation"）。它不支持数组纹理时，`mip_level_count = 1`，并加 `ponytail:` 注释。
  - 实现可参考 Bevy 0.20.1 的 `examples/shader/array_texture.rs`。

- [ ] **Step 1: 写失败测试**

  `texture_array.rs` 的 `mod tests`：

```rust
#[test] fn rejects_mismatched_texture_size() {
    // 先 push 一张 128x128，再 push 一张 64x64 → Err(TextureSize{texture:"b",..})，错误文本包含 "b"
}
#[test] fn anim_strip_occupies_consecutive_layers() {
    // push "a"（128x128），再 push "water"（128x1024，frame_time 0.15）
    // → table["water"] == TextureRef{base_layer:1, frames:8, frame_ms:150}，总层数 9
}
#[test] fn rejects_strip_with_partial_frame() { /* 128x200 → BadAnimStrip */ }
```

  `tests/load_content.rs`（无窗口）：

```rust
#[test] fn real_content_reaches_in_game() {
    // App：MinimalPlugins、AssetPlugin{file_path: "<CARGO_MANIFEST_DIR>/../../assets"}、ImagePlugin、StatesPlugin、VoxelAssetsPlugin
    // 最多 update 500 次，直到 State<GameState> == InGame
    // 断言：Blocks 的方块数 == 16；Hotbar 的长度 == 9
}
```

  如果 `ImagePlugin` 在无渲染环境下无法初始化，就改用 `app.init_asset::<Image>()` 并手动注册 PNG loader（`ImageLoader`），并在任务报告里说明。

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-assets`
  Expected: 编译失败。

- [ ] **Step 3: 按上述流程实现**

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-assets && cargo clippy -p voxel-assets --tests -- -D warnings`
  Expected: PASS。

- [ ] **Step 5: Commit**（需用户许可）：`feat(assets): load ron content and build block texture array`

---

### Task 12: voxel-render 材质、WESL 着色器与静态区块示例

**Files:**
- Create: `crates/voxel-render/Cargo.toml`（依赖 voxel-assets、voxel-mesh、bevy；dev 依赖 voxel-chunk、voxel-block，供示例使用）
- Create: `crates/voxel-render/src/lib.rs`、`material.rs`、`mesh.rs`、`environment.rs`
- Create: `assets/shaders/voxel.wesl`
- Create: `crates/voxel-render/examples/static_chunk.rs`

**Interfaces:**
- Consumes: `BlockTextures`、`GameState`、`MeshBuffers`。
- Produces:
  - `VoxelExt`（`Asset, AsBindGroup, Reflect, Clone`）：
    - `#[texture(100, dimension = "2d_array")] #[sampler(101)] pub array: Handle<Image>`；
  - `pub type VoxelMaterial = ExtendedMaterial<StandardMaterial, VoxelExt>`；
  - `VoxelMaterials { pub solid: Handle<VoxelMaterial>, pub translucent: Handle<VoxelMaterial> }`：在 `OnEnter(InGame)` 时创建。solid 使用 `AlphaMode::Mask(0.5)`、`perceptual_roughness: 1.0`；translucent 使用 `AlphaMode::Blend`。
  - `trait MeshBuffersExt { fn into_mesh(self, usage: RenderAssetUsages) -> Mesh; }`，为 `MeshBuffers` 实现：写入 POSITION、NORMAL、UV_0、UV_1、COLOR 和 `Indices::U32`。
  - `CameraEnvironment::bundle(view_distance: f32) -> impl Bundle`：返回 `Atmosphere`（earthlike）与 `DistanceFog`（falloff 从 `view_distance * 0.6` 到 `view_distance`）。
  - `VoxelRenderPlugin`：注册 `MaterialPlugin::<VoxelMaterial>`；在 `OnEnter(InGame)` 创建材质，并生成 `DirectionalLight`（`shadows_enabled: true`，配置 cascade）。
  - `RenderSet::Materials`：放在 `OnEnter(InGame)` 中执行的系统集。

**着色器**（`assets/shaders/voxel.wesl`）

以 Bevy 0.20.1 的 `assets/shaders/extended_material.wesl` 为模板，`@if(PREPASS_PIPELINE)` 分支保持不变。在 `pbr_input_from_standard_material` 之后加入以下处理：

```wesl
// UV_1.x holds the base array layer, UV_1.y packs frames | frame_ms << 8.
let packed = u32(in.uv_b.y);
let frames = max(packed & 0xffu, 1u);
let frame_ms = max(packed >> 8u, 1u);
let frame = (u32(globals.time * 1000.0) / frame_ms) % frames;
let layer = i32(u32(in.uv_b.x) + frame);
let texel = textureSample(block_array, block_sampler, in.uv, layer);
pbr_input.material.base_color = texel * in.color;
```

上面之后再执行 `alpha_discard`、光照和后处理。`globals` 的导入路径以 0.20.1 的 `bevy_render` view bindings 为准。prepass 与 deferred 的 fragment 也指向同一个文件，`MaterialExtension` 中设置 `fragment_shader`、`prepass_fragment_shader`、`deferred_fragment_shader` 三项。

- [ ] **Step 1: 写失败测试**

  `mesh.rs` 的 `mod tests`：

```rust
#[test] fn into_mesh_sets_all_voxel_attributes() {
    // 单个四边形的 MeshBuffers → mesh 含有 ATTRIBUTE_POSITION、ATTRIBUTE_NORMAL、ATTRIBUTE_UV_0、ATTRIBUTE_UV_1、ATTRIBUTE_COLOR
    // indices 的数量 == 6
}
```

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-render`
  Expected: 编译失败。

- [ ] **Step 3: 实现插件、材质、着色器和示例**

  `static_chunk.rs` 示例：`DefaultPlugins`、`VoxelAssetsPlugin`、`VoxelRenderPlugin`、`FreeCameraPlugin`。在 `OnEnter(InGame)` 中手工构造一个区块并分别生成 solid 和 translucent 网格实体，区块内容包括：
  - 一层草地；
  - 一个 3×3 的石头台阶；
  - 一根 axis=x 的原木；
  - 一个 carved_log；
  - 一块下半砖；
  - 树叶、玻璃、水各一格；
  - 一株高草。

  相机挂 `FreeCamera` 和 `CameraEnvironment::bundle(64.0)`。

- [ ] **Step 4: 验证**

  Run: `cargo test -p voxel-render && cargo clippy -p voxel-render --tests --examples -- -D warnings`
  Expected: PASS。

  Run: `cargo run -p voxel-render --example static_chunk --features bevy/dynamic_linking`
  Expected（截图记录）：
  - 方块贴图正确，相邻处有 AO 暗角；
  - 树叶镂空，并且投下镂空阴影；
  - 玻璃和水半透明，水有动画；
  - 原木横置，半砖只有半格高；
  - 有天空大气和远处的雾。

- [ ] **Step 5: Commit**（需用户许可）：`feat(render): add voxel array-texture material and wesl shader`

---

### Task 13: voxel-world 区块生成、流式加载与卸载

**Files:**
- Create: `crates/voxel-world/Cargo.toml`（依赖 voxel-assets、voxel-block、voxel-chunk、voxel-mesh、voxel-physics、voxel-render、voxel-worldgen、bevy、thiserror、tracing、typed-builder）
- Create: `crates/voxel-world/src/lib.rs`、`components.rs`、`config.rs`、`map.rs`、`planner.rs`、`generate.rs`、`unload.rs`、`stats.rs`、`task.rs`
- Test: `crates/voxel-world/tests/streaming.rs`

**Interfaces:**
- Consumes: `Blocks`、`WorldgenSettings`、`GameState`、`TerrainGenerator`、`WorldgenIds::resolve`、`ChunkPos`。
- Produces:
  - `StreamingSet { Plan, Dispatch, Collect, Apply }`（`SystemSet`）。
  - `StreamingConfig`（TypedBuilder）：`radius: i32 = 12`、`unload_margin: i32 = 3`、`max_in_flight: usize`（默认为线程数 × 2）、`mesh_swaps_per_frame: usize = 32`。
  - 组件：
    - `StreamingAnchor`；
    - `ChunkEntity`（`#[require(Transform, Visibility)]`）；
    - `ChunkCoord(pub ChunkPos)`；
    - `ChunkData(pub Arc<Chunk>)`；
    - `GenTask(pub Task<TaskOutcome<Chunk>>)`；
    - `NeedsMesh`；
    - `Retries(pub u8)`。
  - 资源：
    - `ChunkMap(pub HashMap<ChunkPos, Entity>)`；
    - `EditedChunks(pub HashMap<ChunkPos, Arc<Chunk>>)`；
    - `Generator(pub Arc<TerrainGenerator>)`；
    - `ChunkPlanner { anchor: Option<ChunkPos>, queue: BinaryHeap<Reverse<(i32, IVec3)>> }`；
    - `StreamingStats`（TypedBuilder 或 `Default`）：loaded、in_flight、queued、generated、meshed、gen_ms_total、gen_ms_max、mesh_ms_total、mesh_ms_max、stale_dropped、unloaded、initial_load_started、initial_load_done。
  - `TaskOutcome<T> { value: Result<T, String>, elapsed: Duration }`，以及 `spawn_timed<T: Send + 'static>(pool: &AsyncComputeTaskPool, f: impl FnOnce() -> T + Send + 'static) -> Task<TaskOutcome<T>>`：用 `catch_unwind(AssertUnwindSafe(f))` 把 panic 转成 `Err(消息)`。这是叶子级函数，可以作为自由函数。调用方传入的闭包体外层包一个 span：生成任务用 `tracing::debug_span!("generate", chunk = ?pos)`，网格任务用 `tracing::debug_span!("mesh", chunk = ?pos)`。只保留这一个字段，这是 AGENTS.md 第 11 条对 span 的例外。
  - `VoxelWorldPlugin`：注册以上资源与系统；系统加 `run_if(in_state(GameState::InGame))`。`OnEnter(InGame)` 时 resolve ids、创建 `Generator`，并记录日志 `tracing::info!("world created: seed {}, radius {}", …)`。

**系统**（spec §7.2 的 1、2、3、6 项）
- `plan_chunks`（Plan）：锚点（`Query<&GlobalTransform, With<StreamingAnchor>>`）所在区块发生变化时，重建 queue。目标是水平半径 r+1 圆柱内、y 在世界范围内的区块，排除已经在 `ChunkMap` 中的；按 `distance_sq` 排序。打 `tracing::debug!` 日志（新锚点、新增目标数）。
- `dispatch_generation`（Dispatch）：while `in_flight < max_in_flight`：弹出最近的区块，跳过已存在或已超出 r+1 的。
  - `EditedChunks` 中有该区块：直接 spawn 实体，挂 `ChunkData`；
  - 否则 spawn 实体，挂 `GenTask(spawn_timed(...))`。
- `collect_generation`（Collect）：对 `GenTask` 调用 `check_ready`。
  - `Ok`：插入 `ChunkData`，移除 `GenTask`；给自己和已有 `ChunkData` 的 26 个邻居插入 `NeedsMesh`；累计统计；耗时超过 16 ms 时 `tracing::warn!("chunk {:?} generation took {} ms", …)`。
  - `Err`：`Retries` 小于 1 时重新派发并 `tracing::warn!`；否则 `tracing::warn!` 后放弃，despawn 实体并从 map 中移除。
- `unload_chunks`（Plan 之后）：对超出 r + unload_margin 的区块，如果 `EditedChunks` 中已有它，就用当前数据覆盖更新；然后 despawn（递归删除子实体）并从 map 中移除。累计统计。
- `log_stats`：每 5 秒打一次 `tracing::debug!`，内容见 spec §8.1。

- [ ] **Step 1: 写失败测试**

  `tests/streaming.rs` 中定义 `test_app(radius)` 辅助函数：
  - 插件：`MinimalPlugins`、`StatesPlugin`、`AssetPlugin::default()`、`VoxelWorldPlugin`；
  - `init_asset::<Mesh>()`、`init_asset::<VoxelMaterial>()`；
  - 插入 `VoxelMaterials`（默认句柄）；
  - 插入由内联 RON 构建的 `Blocks`（stone、dirt、grass、sand、snowy_grass、snow、log、leaves）和 `WorldgenSettings`；其中 `TextureTable` 给每个贴图名填 `TextureRef { base_layer: 0, frames: 1, frame_ms: 0 }`；
  - `insert_state(GameState::InGame)`；
  - spawn 一个位于原点、带 `StreamingAnchor` 的实体。

```rust
#[test] fn chunks_around_anchor_become_ready() {
    // radius 2 → 反复 update，直到原点所在列 y∈[-4,8) 的所有区块都有 ChunkData（最多 2000 次）
}
#[test] fn in_flight_never_exceeds_limit() { /* 每次 update 后，GenTask 的数量 ≤ max_in_flight */ }
#[test] fn moving_anchor_far_unloads_old_chunks() {
    // radius 2，等原点就绪 → 锚点移到 x=10_000 → update 若干次
    // → ChunkMap 中没有 |x| < 100 的区块，原点区域的 GenTask 实体都已不存在
}
```

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-world --test streaming`
  Expected: 编译失败。

- [ ] **Step 3: 按上述系统实现**

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-world && cargo clippy -p voxel-world --tests -- -D warnings`
  Expected: PASS。

- [ ] **Step 5: Commit**（需用户许可）：`feat(world): stream chunk generation around anchor on async task pool`

---

### Task 14: voxel-world 网格任务、编辑接口与半透明重排

**Files:**
- Create: `crates/voxel-world/src/mesh.rs`、`edit.rs`、`translucent.rs`
- Modify: `crates/voxel-world/src/lib.rs`、`components.rs`、`stats.rs`
- Test: `crates/voxel-world/tests/edit.rs`

**Interfaces:**
- Consumes: Task 13 的全部类型；`ChunkMesher`、`MeshScratch::with_thread_local`、`MeshBuffersExt::into_mesh`、`VoxelMaterials`、`MeshBuffers::sort_back_to_front`。
- Produces:
  - 组件：
    - `MeshTask { seq: u32, task: Task<TaskOutcome<ChunkMeshData>> }`；
    - `MeshSeq(pub u32)`；
    - `ChunkMeshes { solid: Option<Entity>, translucent: Option<Entity> }`；
    - `TranslucentQuads { buffers: MeshBuffers }`：保存半透明网格的 CPU 侧原始数据，用于重排；
    - `SortTask { seq: u32, task: Task<TaskOutcome<MeshBuffers>> }`。
  - `VoxelWorld<'w, 's>`（`#[derive(SystemParam)]`），内含 `ChunkMap`、`Query<'w, 's, &'static mut ChunkData>`、`Commands<'w, 's>`、`ResMut<EditedChunks>`、`Res<Blocks>`，提供：
    - `block(&self, cell: IVec3) -> Option<BlockId>`；
    - `set_block(&mut self, cell: IVec3, id: BlockId) -> Result<BlockId, EditError>`：返回旧值；
    - `view(&self) -> WorldView<'_>`。
  - `EditError { NotLoaded(IVec3), OutOfWorld(IVec3) }`。
  - `VoxelReader<'w, 's>`（`#[derive(SystemParam)]`，只读）：内含 `Res<ChunkMap>`、`Query<'w, 's, &'static ChunkData>`、`Res<Blocks>`，提供 `block(&self, cell: IVec3) -> Option<BlockId>` 和 `view(&self) -> WorldView<'_>`。物理和瞄准这类只读系统用它，不占用写权限，可以与其他系统并行。
  - `WorldView<'a>`：持有 `&ChunkMap`、只读的 ChunkData 查询（`VoxelWorld` 侧通过 `Query::as_readonly()` 获得）和 `&BlockRegistry`，实现 `SolidQuery`。未加载的格子返回 `&[Aabb::FULL]`；世界范围外的格子返回 `&[]`（空气）。

**系统**（spec §7.2 的 4、5 项与 §5.4）
- `dispatch_meshing`（Dispatch）：对 `With<NeedsMesh>, With<ChunkData>, Without<MeshTask>` 的区块：
  - 26 个邻居都满足"有 `ChunkData`，或位于世界范围外"时：`MeshSeq += 1`，组装 `ChunkNeighborhood`，派发任务（任务内执行 `MeshScratch::with_thread_local(|s| ChunkMesher{..}.build())`，然后对 translucent 部分以当前相机的区块内坐标做一次排序），并移除 `NeedsMesh`；
  - 已有 `MeshTask` 时保留 `NeedsMesh`，等它完成后再派发。
- `apply_meshes`（Apply）：本帧最多处理 `mesh_swaps_per_frame` 个就绪的任务。
  - `seq != MeshSeq` 时丢弃，`stale_dropped += 1`；
  - `Err`（任务 panic）：`Retries` 小于 1 时重新插入 `NeedsMesh` 并 `tracing::warn!`；否则 `tracing::warn!` 后放弃，该区块保持无网格；
  - 网格耗时超过 16 ms 时 `tracing::warn!("chunk {:?} meshing took {} ms", …)`；
  - 否则：solid 网格用 `RenderAssetUsages::RENDER_WORLD` 生成 `Mesh`，translucent 网格用 `MAIN_WORLD | RENDER_WORLD`；生成或复用子实体，挂 `Mesh3d` 和 `MeshMaterial3d(VoxelMaterials.*)`；空网格则 despawn 对应子实体。
  - 半径 r 内所有区块第一次全部建好网格时，打一次 `tracing::info!("initial load complete: {} chunks in {} ms, avg gen {} ms, avg mesh {} ms", …)`。
- `resort_translucent`（Apply 之后）：锚点所在格子变化时，对锚点 2 个区块半径内带 `TranslucentQuads` 的区块派发 `SortTask`；完成后，如果序号仍有效就替换 mesh 的索引。
- `VoxelWorld::set_block`：用 `ChunkPos::from_world` 定位区块；`Arc::make_mut` 修改数据；本区块插入 `NeedsMesh`；该格的本地坐标位于 0 或 31 的每一个轴上，对应方向的邻居（包括棱和角上的邻居）也插入 `NeedsMesh`；把 `Arc::clone(&data.0)` 写入 `EditedChunks`；最后 `tracing::debug!("block {:?}: {:?} -> {:?}", …)`。

- [ ] **Step 1: 写失败测试**

  `tests/edit.rs` 复用 Task 13 的 `test_app` 辅助函数（把它移到 `tests/common/mod.rs`）：

```rust
#[test] fn editing_border_cell_remeshes_neighbor() {
    // 就绪后，在 cell (31, y, 0) 上 set_block(AIR) → 区块 (0,_,0) 和 (1,_,0) 都带 NeedsMesh 或新的 MeshTask
}
#[test] fn editing_corner_cell_marks_three_axes() { /* cell (0,0,0) 的本地坐标三轴都为 0 → 7 个邻居被标记 */ }
#[test] fn stale_mesh_result_is_dropped() {
    // 连续两次编辑同一区块 → 最终 MeshSeq == 第二次派发时的序号，并且 stats.stale_dropped ≥ 1 或第一次任务被跳过
}
#[test] fn edits_survive_unload_and_reload() {
    // 编辑 → 锚点移远 → 再移回 → block(cell) 等于编辑后的值
}
#[test] fn world_view_treats_unloaded_as_solid() {
    // WorldView.collision_boxes(远处 cell) == [Aabb::FULL]
}
#[test] fn editing_unloaded_cell_errors() { /* EditError::NotLoaded */ }
```

  调用 `VoxelWorld` 的方式：注册一个一次性系统 `app.world_mut().run_system_once(...)`。

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-world --test edit`
  Expected: 编译失败。

- [ ] **Step 3: 按上述系统实现**

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-world && cargo clippy -p voxel-world --tests -- -D warnings`
  Expected: PASS。

- [ ] **Step 5: Commit**（需用户许可）：`feat(world): mesh chunks asynchronously and support block edits`

---

### Task 15: voxel-player 玩家物理、相机与出生

**Files:**
- Create: `crates/voxel-player/Cargo.toml`（依赖 voxel-assets、voxel-block、voxel-physics、voxel-render、voxel-world、voxel-chunk、bevy、tracing）
- Create: `crates/voxel-player/src/lib.rs`、`components.rs`、`tuning.rs`、`input.rs`、`physics.rs`、`camera.rs`、`spawn.rs`
- Test: `crates/voxel-player/tests/physics.rs`

**Interfaces:**
- Consumes: `VoxelReader::view`、`VoxelCollider::sweep`、`Generator`（用于 `surface_height`）、`StreamingAnchor`、`StreamingConfig::radius`、`CameraEnvironment::bundle`。
- Produces:
  - 组件：
    - `Player`；
    - `Velocity(pub Vec3)`；
    - `OnGround(pub bool)`；
    - `PhysicsPos { prev: Vec3, curr: Vec3 }`；
    - `MoveIntent { wish: Vec2, jump: bool, sprint: bool }`；
    - `Look { yaw: f32, pitch: f32 }`；
    - `PlayerCamera`；
    - `SpectatorCamera`。
  - `CameraMode { Player, Spectator }`（Resource）。
  - `tuning.rs` 中的常量：`GRAVITY = 32.0`、`JUMP_SPEED = 9.0`、`WALK_SPEED = 4.3`、`SPRINT_SPEED = 5.6`、`GROUND_ACCEL = 40.0`、`AIR_ACCEL = 8.0`、`EYE_HEIGHT = 1.62`、`HALF_EXTENTS = Vec3::new(0.3, 0.9, 0.3)`、`MOUSE_SENSITIVITY = 0.002`。
  - `PlayerSet { Input, Physics, Camera }`。
  - `VoxelPlayerPlugin`。

**行为**
- `spawn_player`（`OnEnter(InGame)`）：
  - 玩家位置为 `(0.5, surface_height(0,0) + 1, 0.5)`；
  - 子实体 `Camera3d` 位于 `EYE_HEIGHT` 处，挂 `PlayerCamera`、`StreamingAnchor`、`CameraEnvironment::bundle(radius * 32.0)`；
  - 另外 spawn 一个 `Camera3d`，挂 `SpectatorCamera`、`FreeCamera`、`Camera { is_active: false, .. }`；
  - 打日志 `tracing::info!("player spawned at {:?}", pos)`。
- `read_input`（Update，Input）：键盘、鼠标移动和滚轮更新 `MoveIntent` 和 `Look`。只有光标处于锁定状态时才读取视角输入。
- `grab_cursor`：左键点击窗口时锁定并隐藏光标（`CursorOptions` 组件，`CursorGrabMode::Locked`）；按 Esc 释放。
- `step_physics`（FixedUpdate）：
  - 脚下所在区块没有 `ChunkData` 时直接返回（物理冻结）；
  - 否则：按 `Look.yaw` 旋转 wish 方向，计算目标水平速度，按地面或空中的加速度逼近；
  - 施加重力；落地状态下按了跳跃，就令 `vel.y = JUMP_SPEED`；
  - 对以 `curr + (0, 0.9, 0)` 为中心的盒子调用 `VoxelCollider::sweep`；`blocked` 的分量把对应速度清零；`OnGround = blocked.y && vel.y <= 0`；
  - 更新 prev 和 curr。
- `interpolate_transform`（Update，Camera）：`Transform.translation = prev.lerp(curr, Time<Fixed>::overstep_fraction())`；相机的旋转取自 `Look`。
- `toggle_spectator`（F4）：切换两个相机的 `is_active`；把 `StreamingAnchor` 移到当前激活的相机上；切到旁观时把旁观相机的 Transform 设为玩家相机的 GlobalTransform；打 `tracing::info!` 日志。

- [ ] **Step 1: 写失败测试**

  `tests/physics.rs`：使用 `MinimalPlugins`，`TimeUpdateStrategy::ManualDuration(1/64 s)`，复用 voxel-world 的测试注册表。测试插入用测试配置构建的 `Generator`（`spawn_player` 需要它），不加 `VoxelWorldPlugin`；直接插入 `ChunkMap`，以及一个区块 (0,-1,0) 全为石头、区块 (0,0,0) 全为空气的世界数据；玩家生成后，在测试里覆盖它的 `PhysicsPos`。

```rust
#[test] fn player_falls_and_lands() {
    // 玩家脚底在 y=5 → update 200 次 → curr.y ≈ 0.0，并且 OnGround(true)
}
#[test] fn physics_frozen_without_chunk_data() {
    // ChunkMap 为空 → update 100 次 → curr 不变
}
#[test] fn jump_reaches_about_one_and_a_quarter_blocks() {
    // 落地后设置 jump=true，记录最大高度 → 1.1 < max_y < 1.4
}
```

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-player`
  Expected: 编译失败。

- [ ] **Step 3: 按上述行为实现**

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-player && cargo clippy -p voxel-player --tests -- -D warnings`
  Expected: PASS。

- [ ] **Step 5: Commit**（需用户许可）：`feat(player): add fixed-step player controller and spectator camera`

---

### Task 16: voxel-player 交互、快捷栏与界面

**Files:**
- Create: `crates/voxel-player/src/interaction.rs`、`hotbar.rs`、`hud.rs`
- Modify: `crates/voxel-player/src/lib.rs`
- Test: `crates/voxel-player/tests/interaction.rs`

**Interfaces:**
- Consumes: `VoxelCollider::raycast`、`RayHit`、`BlockRegistry::placement_state`、`VoxelWorld::set_block`、`Hotbar`、`Aabb::intersects`。
- Produces:
  - `Target(pub Option<RayHit>)`（Resource）；
  - `HotbarSelection(pub usize)`（Resource）；
  - `REACH: f32 = 5.0`；
  - `PlayerSet::Interact`（放在 Camera 之后）。

**行为**
- `update_target`（使用 `VoxelReader`）：在玩家相机处于激活状态时，从相机的 GlobalTransform 沿前方向做 raycast，结果写入 `Target`。
- `draw_target`：对 `Target` 所指格子的每个 selection 盒子，用 `Gizmos::cuboid` 画线框，四周各外扩 0.002。
- `break_block`：鼠标左键 `just_pressed`，并且有 `Target` 时，`set_block(cell, AIR)`；出错时打 `tracing::debug!`。
- `place_block`：鼠标右键 `just_pressed` 时：
  - 放置格 = `hit.cell + hit.face.normal()`；
  - 方块状态 = `placement_state(hotbar[sel], hit.face, look_dir)`；
  - 该状态的任一碰撞盒平移到放置格后与玩家的 Aabb 相交时，拒绝放置，打 `tracing::debug!("placement at {:?} blocked by player", cell)`；
  - 否则 `set_block`。
- `select_hotbar`：数字键 1–9 直接选择；滚轮循环切换。
- `hud`（`OnEnter(InGame)` 时 spawn）：屏幕中心 2×12 和 12×2 两个 `Node` 组成准星；左下角 `Text` 显示当前方块名，由 `Changed<HotbarSelection>` 触发更新。

- [ ] **Step 1: 写失败测试**

```rust
#[test] fn placing_inside_player_is_rejected() {
    // 玩家站在 (0.5, 0, 0.5)，目标为地面 (0,-1,0) 的 Up 面 → 放置格 (0,0,0) 与玩家重叠 → 方块保持为空气
}
#[test] fn placing_log_on_east_face_sets_axis_x() {}
#[test] fn breaking_sets_air() {}
```

  这些测试通过直接设置 `Target` 资源和 `ButtonInput<MouseButton>` 状态来驱动。

- [ ] **Step 2: 运行测试，确认失败**

  Run: `cargo test -p voxel-player --test interaction`
  Expected: 编译失败。

- [ ] **Step 3: 按上述行为实现**

- [ ] **Step 4: 运行测试，确认通过**

  Run: `cargo test -p voxel-player && cargo clippy -p voxel-player --tests -- -D warnings`
  Expected: PASS。

- [ ] **Step 5: Commit**（需用户许可）：`feat(player): add block targeting, break/place and hotbar hud`

---

### Task 17: voxel-game 组装、调度顺序与整体验证

**Files:**
- Modify: `crates/voxel-game/Cargo.toml`、`crates/voxel-game/src/main.rs`

**Interfaces:**
- Consumes: 所有 Plugin 与 SystemSet。

- [ ] **Step 1: 组装 App**

  - 依次加入 `VoxelAssetsPlugin`、`VoxelRenderPlugin`、`VoxelWorldPlugin`、`VoxelPlayerPlugin`、`FreeCameraPlugin`。
  - `configure_sets(Update, (PlayerSet::Input, PlayerSet::Camera, PlayerSet::Interact, StreamingSet::Plan, StreamingSet::Dispatch, StreamingSet::Collect, StreamingSet::Apply).chain())`。顺序的含义是：玩家输入和编辑先完成，同一帧内的流式加载就能看到最新的锚点位置和 `NeedsMesh` 标记。
  - `FixedUpdate` 中只有 `PlayerSet::Physics`。
  - 日志：在 `OnEnter`/`OnExit` 中记录 `GameState` 的切换，格式为 `tracing::info!("game state: {:?} -> {:?}", …)`，使用 `StateTransitionEvent` 消息。

- [ ] **Step 2: 全量检查**

  Run: `cargo fmt --all --check && cargo clippy --workspace --tests --examples -- -D warnings && cargo test --workspace`
  Expected: 全部通过。

- [ ] **Step 3: 手动验证**

  Run: `cargo run -p voxel-game --release`

  逐项检查并截图：
  - [ ] 启动日志：资产统计、`game state: Loading -> InGame`、`world created`、`player spawned`，以及在 3 秒内出现的 `initial load complete`；
  - [ ] 地形有平原、丘陵、山地，草原、沙漠、雪原三种地表，有洞穴口、树，树在区块边界上没有被截断；
  - [ ] 行走、跳跃、疾跑都正常，不会穿墙，能站上半砖；
  - [ ] 左键挖、右键放，在区块边界上挖也没有透视洞；原木和 carved_log 的朝向随放置面或视线变化；不能放进自己身体所在的格子；
  - [ ] 玻璃和水半透明，绕着走排序正确，水有动画；树叶镂空且投下镂空阴影；
  - [ ] 按 F4 切到旁观相机飞远，新区块持续加载、旧区块卸载；飞回来后，之前的编辑仍然保留；
  - [ ] 开启 `RUST_LOG=info,voxel_world=debug` 时，每 5 秒有一行统计；
  - [ ] release 构建下帧率 ≥ 60。

- [ ] **Step 4: 汇报**

  在任务报告中列出：基准结果（Task 5、Task 9）、初始加载耗时、平均帧率；与 §2.3 的目标有差距的地方，附上原因分析。

- [ ] **Step 5: Commit**（需用户许可）：`feat(game): assemble voxel plugins into playable sandbox`
