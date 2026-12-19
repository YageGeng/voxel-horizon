# 紧凑世界高度 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把世界 Y 收为 0…1023，天然内容限制在 0…512，海平面 128，山顶约 384。

**Architecture:** 不改算法，只在源头一次性改写常量和内容包数值：地上按 k=0.6 换算，地下按 u=0.5 换算。引擎边界常量 `ChunkPos::MIN_Y/MAX_Y` 改为 0/32，各使用者自动跟随。先采样修订 13 的高度和群系分布作为对照，改完后再以同一采样做验收。

**Tech Stack:** Rust（Bevy 引擎）、WESL 着色器、内容包 JSON。

**Spec:** `docs/superpowers/specs/2026-12-18-compact-world-height-design.md`。所有数值以规格为准，本计划不重复规格里的表格。

## Global Constraints

- 竖直换算：绝对高度 `h' = 128 + (h − 139)·0.6`；相对海平面的高差、厚度、振幅和坡度乘 0.6；地下深度乘 0.5；水平量和无量纲量不变。
- `NATURAL_TOP = 512`，是天然方块的排他上界。陆地地面钳制上界为 `NATURAL_TOP − TREE_HEADROOM = 416`，水位上界为 511。
- 版本号：`TERRAIN_REVISION` 14、`Level::VERSION` 8、`PROTOCOL_VERSION` 21。不兼容旧版，不做迁移。
- 遵守 `AGENTS.md`：
  - 新增函数写英文函数级注释，非平凡逻辑写英文注释；改写的常量注释写明“Revision 14: scaled by k=0.6”或“by u=0.5”。
  - 测试只放在 crate 的 `tests/` 或内联 `#[cfg(test)] mod tests`。
  - tracing 宏用全路径。
- 提交：用户没有明确许可前不执行 `git commit`。每个任务结束时只暂存改动并报告。获得许可后，先读 `.gitmessage` 套用模板，再运行 `pre-commit run --all-files`（`wesl-only`、`fmt`、`clippy`）。
- 实机检查在用户当前桌面运行（用户的偏好，优先于 `AGENTS.md` 第 15 条的虚拟会话）。

## Review Focus

1. **高山区的天然内容碰到 512。** 山顶附近的树冠、挂饰和遗址必须低于 512，被钳到 416 的列应极少。由任务 1、5 的 `survey` 断言覆盖。
2. **深海下方的洞穴被世界底截断。** 海床最低约 74，深层洞网的下沿必须严格高于世界底。由任务 4 的单元测试覆盖。
3. **矿窗变窄后某种矿完全消失。** 尤其是窄带的烟煤、岩盐，以及只在深窗出现的辉铋矿和闪锌矿。由任务 4 对 `vein_distribution` 加的断言覆盖。
4. **玩家在 Y 1000 附近建筑，或越过 1023。** 1023 必须在世界内，1024 和 −1 必须在世界外。由任务 2 的单元测试覆盖。
5. **旧存档或旧客户端连入。** 必须被拒绝，并且保留原文件。由任务 5 中更新的既有版本测试覆盖。

---

### Task 1: 修订 13 对照采样与性能基线

**Files:**
- Create: `crates/voxel-worldgen/tests/regional/survey.rs`
- Modify: `crates/voxel-worldgen/tests/regional/main.rs`（声明 `mod survey;`）
- Modify: `docs/superpowers/specs/2026-12-18-compact-world-height-design.md`（新增附录 A“修订 13 对照”）

**Interfaces:**
- Produces:
  - `#[test] #[ignore] fn height_and_biome_survey()`：打印报告。从任务 3 起附加断言。
  - 常量 `SEEDS: [i32; 8]`，与 `crates/voxel-world/tests/worldgen_stats/main.rs` 的 `SEEDS` 相同。
  - 常量 `REV13_SHARES: [(Biome, f64); 24]`：八个种子汇总的群系占比，任务 3 用它做比较。

- [ ] **Step 1: 编写采样测试。**
  - 采样方式：对每个种子用 `voxel_worldgen::TerrainGenerator`，在 `x, z ∈ [-6144, 6144)`、步长 48 的网格上调用 `habitat_at(x, z)`，每个种子 65,536 个点。
  - 每个种子打印一行：`seed=… min p01 p10 p50 p90 p99 p999 max ground_ge_416=<比例>`。
  - 八个种子汇总后，按 `Biome::ALL` 的顺序打印各群系占比。
  - 加载内容包的方式与 `tests/regional/main.rs::pack()` 相同。
- [ ] **Step 2: 运行并记录。**
  - 命令：`cargo test --locked --release -p voxel-worldgen --test regional survey:: -- --ignored --nocapture`
  - 预期：八行高度数据，max 约在 550–580。参考值：种子 20261128 的 max 为 561，p99 为 467。另有 24 个群系的占比。
- [ ] **Step 3: 写入对照数据。**
  - 把 24 个群系的占比写进 `REV13_SHARES`，保留 4 位小数。
  - 把八行高度数据和占比表写入规格的附录 A。
- [ ] **Step 4: 记录性能基线。**
  - 命令：`cargo bench --locked -p voxel-worldgen --bench worldgen`
  - 把各基准的中位数写入附录 A。
- [ ] **Step 5: 暂存。**
  - 命令：`git add crates/voxel-worldgen/tests/regional docs/superpowers/specs/2026-12-18-compact-world-height-design.md`
  - 提交前须获得用户许可，建议标题：`test(worldgen): record revision 13 height and biome survey`。

### Task 2: 世界边界与天然上限

**Files:**
- Modify: `crates/voxel-chunk/src/coords.rs:29-31`（`MIN_Y = 0`、`MAX_Y = 32`，同步更新注释中的 −128）及其 `mod tests`
- Modify: `crates/voxel-worldgen/src/lib.rs`（新增 `pub const NATURAL_TOP: i32 = 512;`）
- Modify: `crates/voxel-worldgen/src/regional/surface.rs:344-354`（地面钳制上界 `NATURAL_TOP − TREE_HEADROOM`，水位上界 `NATURAL_TOP − 1`）
- Modify: `crates/voxel-worldgen/src/regional/ruins/mod.rs:406`（`high + plot.layout.height >= NATURAL_TOP`）
- Modify: `crates/voxel-worldgen/src/regional/veins/shape.rs:259`（`-128..=3583` 改为由 `MIN_Y`、`MAX_Y` 推导）
- Modify: `assets/shaders/terrain_shadow.wesl:44`（`MAX_ALTITUDE = 1111.0`）
- Modify: 工作区内所有写死负区块层或高于 1023 坐标的测试和示例

**Interfaces:**
- Produces: `voxel_worldgen::NATURAL_TOP: i32 = 512`；`ChunkPos::MIN_Y == 0`；`ChunkPos::MAX_Y == 32`。

- [ ] **Step 1: 在 `coords.rs` 的 `mod tests` 中写失败测试 `world_spans_zero_to_1023`。**

```rust
assert!(ChunkPos::from_world(IVec3::new(0, 1023, 0)).0.in_world());
assert!(!ChunkPos::from_world(IVec3::new(0, 1024, 0)).0.in_world());
assert!(!ChunkPos::from_world(IVec3::new(0, -1, 0)).0.in_world());
assert_eq!(ChunkPos(IVec3::new(0, 31, 0)).layer_bit(), 1u128 << 31);
```

- [ ] **Step 2: 确认失败。**
  - 命令：`cargo test --locked -p voxel-chunk world_spans_zero_to_1023`
  - 预期：FAIL，因为 Y −1 仍在世界内。
- [ ] **Step 3: 修改常量和上面列出的使用处。**
- [ ] **Step 4: 确认通过。**
  - 命令：`cargo test --locked -p voxel-chunk`
  - 预期：PASS。
- [ ] **Step 5: 在 `survey.rs` 新增 `#[test] #[ignore] fn natural_content_stays_below_natural_top()`。**
  - 对每个种子，从任务 1 的网格中每隔 64 个点取一列，共 1024 列。
  - 对每列生成区块层 `NATURAL_TOP / 32 .. ChunkPos::MAX_Y`，断言每个区块都是 `Chunk::Uniform(BlockId::AIR)`。
  - 命令：`cargo test --locked --release -p voxel-worldgen --test regional natural_content_stays_below_natural_top -- --ignored`
  - 预期：PASS。此时地形还没压缩，但地面已被钳在 416，所以也应通过。
- [ ] **Step 6: 编译并运行全工作区。**
  - 命令：`cargo test --locked --workspace --no-run`，然后 `cargo test --locked --workspace`。
  - 修复所有因负区块层（例如 `ChunkPos(IVec3::new(_, -1.., _))`、`(-128..…)`）或 Y > 1023 的固定坐标而失败的测试：
    - 能由常量推导的坐标，改为由常量推导；
    - 其余平移到新范围内，例如 `-128` 改为 `0`。
  - 仅因地形数值变化而失败的地形固定点，留到任务 5 统一重新定点；本步只记下名单。
  - 预期：除记下的地形固定点外全部 PASS。
- [ ] **Step 7: 暂存，并报告待任务 5 处理的测试名单。**
  - 建议提交标题：`feat(world): shrink world height to 0..1024 with a 512 natural ceiling`。

### Task 3: 地上地形与群系重调

**Files:**
- Modify: `assets/content/data/horizon/worldgen/settings.json`（`sea_level`、`snow_line`、`height_spline`，见规格第 2.2 节）
- Modify: `crates/voxel-worldgen/src/regional/landform.rs`（规格第 2.3 节全部常量）
- Modify: `crates/voxel-worldgen/src/regional/erosion.rs:135,154`（`lift = rock.uplift * 0.6`；蠕移阈值 `0.384`）
- Modify: `crates/voxel-worldgen/src/regional/climate.rs:47-82`（规格第 2.5 节）
- Modify: `crates/voxel-worldgen/src/regional/surface.rs`（气温递减率 `0.0016 / 0.6`）
- Modify: `crates/voxel-worldgen/src/regional/groundcover/habitat.rs:136,141,165`（`elevation(44.6, 300.)`、`elevation(404.6, 240.)`、离岸 `7.2`）
- Modify: `crates/voxel-worldgen/src/regional/geology.rs:67,70`（`altitude >= 54.`、`altitude >= 4.8`）及其 `mod tests` 中的对应表格行
- Test: `crates/voxel-worldgen/tests/regional/survey.rs`

**Interfaces:**
- Consumes: 任务 1 的 `REV13_SHARES`、`SEEDS`；任务 2 的 `NATURAL_TOP`。

- [ ] **Step 1: 给 `height_and_biome_survey` 加断言。**
  - 每个种子：`max <= NATURAL_TOP - 96`（416）；`p999 <= 400`；地面 ≥ 416 的比例 `< 0.001`。
  - 汇总后，对 `REV13_SHARES` 中占比 ≥ 0.01 的群系，断言 `(new / old − 1).abs() <= 0.30`。
  - 对占比 < 0.01 的群系，断言 `new > 0`。
- [ ] **Step 2: 确认失败。**
  - 命令：`cargo test --locked --release -p voxel-worldgen --test regional height_and_biome_survey -- --ignored --nocapture`
  - 预期：FAIL，因为 p999 约 517，大于 400。
- [ ] **Step 3: 按规格第 2.2–2.6 节逐项改写常量和内容包数值。**
  - 不新增运行时缩放因子。
  - `uplift` 只在 `erode` 中乘 0.6，`Geology::sample` 的 `uplift` 场不变。
- [ ] **Step 4: 确认通过。**
  - 命令同 Step 2，预期：PASS。
  - 如果群系占比超出范围，只微调规格第 2 节列出的常量，并把最终取值回写到规格的对应表格。
- [ ] **Step 5: 跑 crate 内的单元测试。**
  - 命令：`cargo test --locked -p voxel-worldgen --lib`
  - 修复使用海平面 139 等合成输入、并因新常量失效的单元测试。断言要表达同样的意图，例如 `climate.rs` 中的珊瑚礁测试按新的水深带取点。
  - 预期：PASS。
- [ ] **Step 6: 暂存。**
  - 建议提交标题：`feat(worldgen): compress surface relief and biome bands by 0.6`。

### Task 4: 洞穴、岩层与矿窗重调

**Files:**
- Modify: `crates/voxel-worldgen/src/regional/ecology.rs:97-101,107`：
  - 三元组改为 `(19., 0.31, 0.42, 5., 71)`、`(46., 0.13, 0.28, 8., 117)`、`(80., 0.04, 0.21, 10., 121)`；
  - 竖直振幅 `26.`；半径噪声振幅 `3.`。
- Modify: `assets/content/data/horizon/worldgen/settings.json`：
  - `geology.top_thickness` `[10, 25]`、`middle_thickness` `[20, 50]`、`mountain_above_sea` `81`、`indicators.depth` `16`；
  - `ores` 的 30 个窗口按规格第 3.3 节的表格修改。
- Modify: `crates/voxel-worldgen/src/regional/veins/mod.rs`（`vein_distribution` 加断言）

**Interfaces:**
- Consumes: 任务 2 的 `ChunkPos::MIN_Y == 0`。

- [ ] **Step 1: 在 `ecology.rs` 的 `mod tests` 写失败测试 `deepest_tunnels_clear_the_world_floor`。**
  - 用真实内容包和种子 20261128，在 `[-2048, 2048)²`、步长 16 的网格上取 `Column` 的 `passages`。
  - 断言每个 `Some((floor, _))` 都满足 `floor > ChunkPos::MIN_Y * Chunk::SIZE + 1`，即没有被底部钳制。
  - 地面取法沿用该模块已有测试里构造 `Column` 的方式。
- [ ] **Step 2: 确认失败。**
  - 命令：`cargo test --locked -p voxel-worldgen --lib deepest_tunnels_clear_the_world_floor`
  - 预期：FAIL。旧深层中心在海平面下 161 格，大量被钳到 1。
- [ ] **Step 3: 修改洞穴常量。**
  - 重跑 Step 2 的命令，预期：PASS。
- [ ] **Step 4: 给 `vein_distribution` 加断言。**
  - 断言八个种子汇总后，22 种矿都有至少一条非空矿脉。
  - 命令：`cargo test --locked -p voxel-worldgen --release --lib vein_distribution -- --ignored --nocapture`
  - 预期：在旧数值下通常 PASS。若已有矿为零（世界底抬高后，深窗可能被截空），记下矿名，在 Step 6 一并处理。
- [ ] **Step 5: 修改内容包里的地质和矿窗数值。**
  - 半格一律远离零取整；`half_height` 乘 0.75 后最小为 2；盘的 `thickness` 不变。
  - 规格表格里的值已经算好，直接照抄。
- [ ] **Step 6: 重跑 Step 4 的命令。**
  - 预期：PASS。
  - 某种矿为零时，只调它的 `rarity`，并把新值回写到规格第 3.3 节的表格。
- [ ] **Step 7: 验证内容包与线索。**
  - 命令：`cargo test --locked -p voxel-worldgen --lib`，以及 `cargo test --locked -p voxel-worldgen --test regional ore_config::`
  - 预期：PASS。内容包校验接受新的厚度和窗口。
- [ ] **Step 8: 暂存。**
  - 建议提交标题：`feat(worldgen): rescale caves, strata and ore windows for the shallower crust`。

### Task 5: 版本号、地形固定点、基线与文档

**Files:**
- Modify: `crates/voxel-worldgen/src/lib.rs:33`（`TERRAIN_REVISION = 14`，注释改为说明修订 14 的内容）
- Modify: `crates/voxel-world/src/save/level.rs:48`（`VERSION = 8`）
- Modify: `crates/voxel-protocol/src/lib.rs:27`（`PROTOCOL_VERSION = 21`）
- Modify: `crates/voxel-world/tests/worldgen_stats/baseline.txt`
- Modify: `crates/voxel-scene/tests/worldgen_content.rs`（四个参考指纹）
- Modify: `crates/voxel-worldgen/tests/biomes.rs`（24 个群系坐标）
- Modify: 任务 2 记下的、以及任务 3–4 之后新增失败的全部地形固定点，例如：
  - `tests/regional/main.rs` 的湖泊溢口；
  - `tests/regional/geology.rs`、`ruins.rs`、`indicators.rs`、`veins.rs`；
  - `voxel-world/tests/river_overflow.rs`、`regional.rs`；
  - `voxel-server/tests/multiplayer/geology.rs`、`ruins.rs`。
- Modify:
  - `docs/superpowers/specs/2026-12-18-compact-world-height-design.md`（附录 B：遗址复验坐标、性能前后对比）
  - `docs/superpowers/specs/2026-12-16-geology-and-ore-veins-design.md`、`docs/superpowers/specs/2026-12-13-infinite-landscape-design.md`（顶部的取代说明）
  - `docs/superpowers/README.md`（当前基线、两份旧规格的行、本文行备注改为“已实施”）
  - `README.md`、`README.en.md`（版本表、修订号说明、Y 范围、海平面）

**Interfaces:**
- Consumes: 任务 2–4 的全部改动。

- [ ] **Step 1: 修改三个版本常量。**
  - 运行 `cargo test --locked --workspace`，修复写死旧版本号的既有测试，例如存档拒开和握手拒绝。
  - 这些测试必须仍然断言：旧版本存档被拒绝且原文件保留，旧协议在握手阶段被拒绝。
- [ ] **Step 2: 重新定点地形固定测试。**
  - 对每个仍失败的固定点，用同一测试的意图重新搜索坐标，例如“一处湖泊溢口”“一处海滩砂砾”“某布局的遗址”。
  - 搜索可以借用 `tests/regional/ruins.rs` 已有的分布扫描，或临时写一个 `#[ignore]` 扫描。临时扫描用完删除。
  - 把新坐标和期望值写回测试，测试的意图注释改为 `TERRAIN_REVISION 14 fixture`。
  - `biomes.rs` 的 24 个点要逐一满足 `g.biome(x, z) == biome`。
- [ ] **Step 3: 重生成统计基线。**
  - 运行 `cargo test --locked -p voxel-world --test worldgen_stats -- --nocapture`，用输出的 `+++ generated` 替换 `baseline.txt` 中的八段。
  - 检查新基线：每个种子的出生点 Y 在 129…416；不出现五种旧方块；九种散石中，板岩或花岗岩为零的种子要列在报告里。
  - 重跑，预期：PASS。
- [ ] **Step 4: 更新双端场景指纹。**
  - 运行 `cargo test --locked -p voxel-scene --test worldgen_content regional_generation_reproduces_the_reference_chunks -- --nocapture`。
  - 先确认客户端与无窗口服务端逐格一致（该测试会先比较双端），再把四个参考指纹更新为新值。
  - 重跑，预期：PASS。
- [ ] **Step 5: 复测遗址分布。**
  - 命令：`cargo test --locked --release -p voxel-worldgen --test regional ruins:: -- --ignored --nocapture`
  - 预期：十种布局各有分布。把每种布局的新复验坐标写入规格附录 B。
- [ ] **Step 6: 跑全部检查。**
  - 命令：`cargo test --locked --workspace`、`cargo clippy --locked --workspace --all-targets`、`cargo test --locked --release -p voxel-worldgen --test regional survey:: -- --ignored`
  - 预期：全部 PASS。
- [ ] **Step 7: 更新文档。**
  - 按规格第 4.3 节和 `AGENTS.md` 的文档规则修改上面列出的文档。
  - 运行 `python3 tools/check_docs_index.py`，预期：无错误。
- [ ] **Step 8: 暂存。**
  - 建议提交标题：`feat(world): ship terrain revision 14 with save format 8 and protocol 21`。

### Task 6: 性能复测与实机验收

**Files:**
- Modify: `docs/superpowers/specs/2026-12-18-compact-world-height-design.md`（附录 B 补充性能数字和实机结论）

- [ ] **Step 1: 性能复测。**
  - 运行 `cargo bench --locked -p voxel-worldgen --bench worldgen`，与附录 A 比较。
  - 预期：整列生成明显变快，单图块求解的中位数不比附录 A 差 5% 以上。结果记入附录 B。
- [ ] **Step 2: 实机检查。**
  - 在用户当前桌面用种子 20261128 新建世界并启动游戏，逐项检查规格第 4.2 节第 6 条：
    - 出生点与海岸；
    - 最高山与雪线；
    - 洞穴入口；
    - 远景交接；
    - 地形阴影；
    - 在 Y 1000 附近能放置方块，在 Y 1024 被拒绝。
  - 记录截图路径和结论，写入附录 B。
- [ ] **Step 3: 暂存并汇报。**
  - 请用户决定是否提交。获得许可后，按 Global Constraints 中的提交流程，对各任务分别提交，或按用户要求合并提交。
