# 地质分区、岩层与矿脉 实施计划

> 历史记录。任务 9 的存档格式 6 和“不新增存档字段”已由[设计规格](../specs/2026-12-16-geology-and-ore-veins-design.md)第 9 节的格式 7 和整代区域清单取代，地形修订 13、联机协议 20 不变。

> 任务 4 的硫磺初值和任务 10 的深硫磺补样要求仅作调参前对照。现行窗口为喷出岩普通窗 20–60 格，见[设计规格](../specs/2026-12-16-geology-and-ore-veins-design.md)第 3.2、4.3、10.2 节。

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让玩家从散石读出脚下岩种，从地表矿粒追到真实矿体，在相邻区块、洞壁和远景看到连续的岩层。

**Architecture:** 生成器在启动时把地质、矿窗和方块状态编译成只读表，近景、遗址探针和远景共用同一列的岩层与覆盖判定。水平图块从世界坐标重放矿脉，用相同的胜者查询生成切片和验证矿粒，最终只保留相交脉、列索引、层位图与稀疏落点。客户端在完成逻辑层装配后按设备上限分页，已有权威采掘、编辑和检查点负责持久化。

**Tech Stack:** Rust 2024、Bevy 0.20.1、glam、Serde、typed-builder、WESL、Hanabi、Criterion、Python 3 标准库与 Ruff。

**Spec:** [docs/superpowers/specs/2026-12-16-geology-and-ore-veins-design.md](../specs/2026-12-16-geology-and-ore-veins-design.md)

## Global Constraints

- 先查 [状态索引](../README.md) 中本规格为“现行”。对照 `main` 的 `6d395cd9`，运行基线仍为修订 12。本计划待执行，执行选 `superpowers:executing-plans`，遵守项目禁止 SubAgent、worktree 和未经明确授权提交的规则。
- 地形修订 `TERRAIN_REVISION` **12 → 13**。岩层、矿脉、线索及调参合并发布，只递增一次。不以中间产物创建对外存档。
- 存档格式 `Level::VERSION` **6 → 6**，联机协议 `PROTOCOL_VERSION` **20 → 20**。旧世界原样保留。不迁移、删档、覆盖或手改修订号。
- **新世界的工具进度暂时止于石器。** 保留旧方块、物品、掉落和配方。默认不再自然生成 `veloren_rock`、`veloren_coal`、`veloren_iron`，也不加入 `coal_ore`、`iron_ore`。不改遗址用材，不补发开局物资，不恢复打制。
- **燃料表不变。** 开局用木料点炉，再用原木烧木炭。褐煤、烟煤原矿暂时不是燃料。制砖和放宽圆石原料是本次仅有的配方调整。
- 不新增矿物用途、冶炼、品位行为、探矿消息或持久字段，不在小地图标矿，不把已挖空的矿脉或已捡走的线索补回来。
- §2 两表为唯一命名表。`D` = `assets/content/data/horizon`，`A` = `assets/content/assets/horizon`。`{r}`、`{m}`、`{b}`、`{i}` 分别按岩种、矿种、77 个方块、41 个独立物品逐项展开。文件名不带命名空间，JSON 中的资源名都带 `horizon:` 且省略扩展名。
- 9 种岩石、22 种矿物、30 个窗口、51 个 `host` 组合。新增 106 个状态与 118 个注册物品。默认逻辑层 `272+36+51+41=400`，矿纹只作合成源。保持 12 位层号和 4096 层总上限，逐页校验设备限制。不得为省层丢掉母岩、矿种或物品图标。
- 沿用 512×512 区域、32×32 水平图块和 32³ 区块。世界方块 Y 为 −128…3583，区块层为 `[-4,112)`，共 116 层。默认海平面 139。
- 水平坐标的扩边、乘加、哈希、候选格和相对差值使用有符号 64 位地址，负坐标用 `div_euclid`、`rem_euclid`。噪声先以双精度定位格点，再用局部小量插值。真实写入只在可表示的世界内进行。
- 不取运行时方块号、数组下标、目标区块或线程顺序作为随机源。保留单向依赖 `Tile → Region → fields`。点查询不能反向请求图块，矿脉探针不调用 `generate`。
- **冷生成耗时增幅不得超过 10%。** `regional/cold_surface` 和 `regional/full_stack/cold` 的新版／旧版均须 ≤1.10。
- 按 [AGENTS.md](../../../AGENTS.md) 执行。每个新增函数和修改原因用英文注释说明。超过三个字段用 `typed-builder` 和 builder，`Option` 加 `#[builder(default)]`，具体值居多时用 `setter(strip_option)`，共享引用显式 `Arc::clone`。
- 共享上下文由已有类型或借用本次操作数据的小结构持有，单个项目类型参数优先用关联方法、`From` 或 `TryFrom`。依赖版本与路径只放根 `[workspace.dependencies]`，子包继承，按根表分组、组内字母序。
- 测试只放 crate 的 `tests/` 或父源码内联 `#[cfg(test)] mod tests`。生产代码不加测试专用字段、函数或文件。首个子文件对应父模块移到 `name/mod.rs`，目录入口用 `main.rs`。
- 日志限生命周期、重试、状态转换和错误路径，使用 `tracing::info!` 等全限定宏与格式参数。着色器只写 `.wesl`，共享模块用 WESL 导入，入口走 Bevy 资产管线。
- 贴图从 `python3 tools/texgen/texgen.py` 确定性重建，不手改 PNG，不复制参考游戏资产。无人值守窗口测试由 `agent-desktop` 在私有 `XDG_RUNTIME_DIR` 下用 `dbus-run-session -- kwin_wayland --virtual --exit-with-session` 启动，禁止回退活动桌面。

## Review Focus

1. 切片已在覆盖层以下，仍可能穿过层界、洞或只落在实心前缀的矿。任务 5 的 `prefix_and_uniform_match_reference` 对照无早退结果。
2. 负起源格的矿跨区域角与 Y=0，换顺序或淘汰缓存后不能断脉。任务 5 的 `signed_seams_replay_real_veins` 先验证两侧均有同脉真矿。
3. 图块外的竞争者、洞空或跨崖偏移可能制造假矿粒。任务 6 的 `whole_vein_cap_requires_winning_columns` 逐粒反查胜者、双埋深与全脉限额。
4. 沟谷切穿名义上层，覆盖层下可能已是板岩或花岗岩。任务 6 的 `loose_uses_first_actual_raw_rock` 验证散石和实际岩种、掉落一致。
5. 动画从逻辑层 255 播到 256，主通道、深度、裂纹、地标和碎屑须选同一帧。任务 2 的 `final_frame_crosses_page_boundary` 对比单页与分页输出。

---

路径相对仓库根。花括号表示所列每一个文件。每个检查点重跑该任务全部通过命令，筛选测试须看到具名用例实际执行。新集成测试子文件由所在 `main.rs` 声明，私有实现的断言放在所属源码内联测试中。任务 0 美术与任务 1 数据可并行准备，完整装配在两侧合齐后验收。§10.1 的“散石首层”按最新 §6.2 理解为穿过覆盖层后遇到的第一格原石。

### Task 0　交付美术与方块状态契约（§2）

**Files**
- Create（Antigravity） `tools/texgen/geology.py`、`A/textures/block/{r}_{raw,cobble,bricks,gravel}.png`、`A/textures/ore_overlay/{m}.png`、`A/textures/block/ore_{m}_{r}.json`、`A/textures/item/{i}.png`、`A/models/item/{i}.json`。
- Create（Antigravity） `A/models/block/{r}_{raw,cobble,bricks,gravel}.json`、`A/models/block/ore_{m}_{r}.json`、`A/models/block/{template_nugget,template_loose_rock,ground_{m}_nugget,loose_{r}}.json`。矿石仅合法组合，矿粒仅十金属。
- Modify（Antigravity） `tools/texgen/texgen.py`。Create（内容侧，按 §2.3） `A/blockstates/{b}.json`。任务 1 独占 `D` 的方块、物品、标签和配方及 `A/lang`。双方不互写。
- Test（内容侧） `crates/voxel-assets/tests/geology_art.rs` 和 `crates/voxel-assets/tests/fixtures/geology.json`（Create）。

**Interfaces**
- Consumes — `canvas.Image.write(self, path)`、`texgen.main()`，§2.1 两表的顺序、颜色与 §2.2 文件模板。
- Produces — `geology.write(pack: str) -> None`，另以 `geology.preview(path: str) -> None` 输出 `target/geology-preview.png`。测试清单以 `rocks`、`hosts`、`metals` 分别保存九键、矿名到有序母岩数组、十个金属键，独立于生成器。

- [ ] **写失败测试** `geology_art_contract`。逐路径解析清单并计数，`assert_eq!((stones, overlays, composites, icons), (36, 22, 51, 41)); assert_eq!((states_files, block_models, item_models), (77, 108, 41));`。检查 `host=marble` 精确映射到 `horizon:block/ore_malachite_marble`，禁止同名合成 PNG。
- [ ] **确认失败** `cargo test --locked -p voxel-assets --test geology_art`，FAIL 于缺少石材和状态文件。
- [ ] **制作纹理** 在 `geology.py` 用稳定全名种子、左上光与柔和短色阶绘制 32² 原创图，依 §2.3 区分层理、片理、脉纹、晶粒、圆石、砖和砾石。22 张透明矿纹逐矿共用轮廓，合成描述的 `layers` 固定先 `block/{r}_raw` 后 `ore_overlay/{m}`。41 张图标区分原矿、碎粒、扁石。
- [ ] **绑定模型和状态** 石材与矿石继承 `block/cube_all`。两个模板用 `#sample`，子模型的 `sample`、`particle` 分别复用矿粒图标和原石。X/Z 3…13，矿粒 2–3 个不相连元素、Y 0…3，UV 限图标中心不透明 `[12,20)²`，扁石一个元素、Y 0…2。图标用 `item/generated` 的 `layer0`。方块状态按 `host={r}` 逐一指向组合模型，其他均用 `variants[""]`。
- [ ] **确认通过** 接到 `texgen.main`，待两侧停止写入后运行下列命令，比较两次生成的文件清单与内容。重跑 `cargo test --locked -p voxel-assets --test geology_art` 应 PASS。预览并排展示 36 份石材、51 份矿石组合、两类小地物和 41 张图标，核对明暗底、近色矿、边缘透明和采样区，不放入内容包。

```sh
mkdir -p target
for n in 1 2; do
  python3 tools/texgen/texgen.py &&
  find assets -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum > "target/texgen-$n.sha256" || exit 1
done
diff -u target/texgen-1.sha256 target/texgen-2.sha256
PYTHONPATH=tools/texgen python3 -c 'import geology; geology.preview("target/geology-preview.png")'
```

- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`ruff check tools/` 全通过。

### Task 1　加载内容、验证掉落与开局（§1、§2、§6.2、§8.1）

**Files**
- Create — `D/block/{b}.json`、`D/item/{i}.json`、`D/tags/block/{needs_iron_tool,incorrect_for_stone_tool}.json`、`D/tags/item/cobblestones.json`、`D/recipe/{r}_bricks.json`。
- Modify — `D/tags/block/{mineable/pickaxe,mineable/shovel,needs_stone_tool,incorrect_for_wooden_tool}.json`、`D/item/stone_pickaxe.json`、`D/tags/item/{stone_crafting_materials,stone_tool_materials}.json`、`D/recipe/stone.json`、`A/lang/{zh_cn,en_us}.json`。
- Test — Modify `crates/voxel-assets/tests/load_content.rs`（78、190、454、878、1800、2077 行起）、`crates/voxel-player/tests/common/mod.rs:309-317`，复用任务 0 的清单。

**Interfaces**
- Consumes — `ContentRules::load_dir(content_root: &Path) -> Result<Self, ContentError>`、`Tool::breaking(registry: &BlockRegistry, state: BlockId, tool: Option<Tool>) -> (Duration, bool)`、`ItemRegistry::block_drop(&self, state: BlockId) -> Option<Item>`。
- Produces — 两路同序的 `BlockRegistry`、`ItemRegistry`、`RecipeBook`。后续用 `BlockRegistry::state_by_name(&self, name: &str) -> Option<BlockId>` 查完整状态。沿用现有 `drop` 字段和方块物品注册，不增采收接口。

- [ ] **写失败测试** `geology_catalog`、`geology_tool_matrix`、`geology_recipes`。在 `shipped_rules()` 和 `app_for("../../assets")` 各跑一份清单，逐项核对 ID、碰撞、选框、模型、双语、掉落和标签。下列增量只计清单匹配项，`gem` 取两宝石各状态，`mixed` 为两种圆石铺满的 2×2。

```rust
assert_eq!((blocks.block_count(), added_states, added_items), (232, 106, 118));
assert_eq!((host_states, independent_items, recipes.len()), (51, 41, 98));
assert!(blocks.state_by_name("horizon:ore_malachite[host=granite]").is_none());
assert!(!Tool::breaking(blocks, gem, Some(stone_pick)).1);
assert!(Tool::breaking(blocks, gem, Some(iron_pick)).1);
assert_eq!(Tool::breaking(blocks, loose, None), (Duration::ZERO, true));
assert_eq!(recipes.craft(&mixed, 2), None);
assert_eq!(recipes.burn_time(shipped(items, "raw_lignite")), None);
assert_eq!(recipes.burn_time(shipped(items, "oak_log")), Some(300));
```

- [ ] **确认失败** `cargo test --locked -p voxel-assets --test load_content geology_`，FAIL 于缺少新 ID 或仍为 155 个方块、89 条配方。
- [ ] **写数据与语言** 36 个完整实心石材、22 个实心矿石一律 opaque。矿石仅 `properties.host`，顺序照 §2.1，单母岩也保留。19 个小地物用 `solid=false`、`selectable=true`、`render_layer="cutout"`、`hardness=0`、`requires_tool=false`、`behaviors.needs_support=true`，无碰撞、不可含水、不入 `ground_cover` 或 `replaceable`。每个只掉一件对应矿粒或石子。41 份独立物品为 `{}`、堆叠 64，不可放置。每种语言新增 77 个方块键和 41 个物品键，按 §2.2 合并相邻“矿”，保留“赤铁矿原矿”和 `Halite`。
- [ ] **实现工具矩阵** 原石、圆石、砖硬度依次 1.5、2、1.5，木镐起，原石掉同岩圆石，余者掉自身。砂砾 0.6，徒手可取，锹加速。矿石硬度 3，按种各掉 `raw_{m}`。镐标签加 27＋22 项，均需工具，锹加 9 项。石门槛保留旧铁两项并加前 20 矿，铁门槛仅两宝石。木排除引用两门槛，石排除仅引用铁门槛并绑石镐，铁镐不限。逐状态覆盖徒手、错工具及三级镐。玩家小注册表改用只含旧铁两项的局部标签，真实标签在完整包测试。
- [ ] **实现配方并修正旧断言** `#horizon:cobblestones` 只收旧圆石和九种新圆石，两个石材标签及烧石头原料都引用它。十种可混制三石工具和熔炉，逐种可烧旧 `stone`。九条 `horizon:crafting_shaped` 用同种圆石 2×2 得四砖。验证所有新增独立物品无配方、烧炼或燃料用途。将原“树到铁器”拆成天然原料到石器、木料烧木炭、显式给旧煤铁验证旧链，更新全表工具、掉落、图标和计数断言。
- [ ] **确认通过** `cargo test --locked -p voxel-assets --test load_content`、`cargo test --locked -p voxel-assets --no-default-features --lib`、`cargo test --locked -p voxel-player --test mining` 应 PASS。`git diff --exit-code 6d395cd9 -- assets/content/data/horizon/data_maps/item/furnace_fuels.json` 无差异。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 2　分页上传和按最终帧采样（§2.3、§10.1）

**Files**
- Create — `crates/voxel-assets/src/texture_array/pages.rs`、`assets/shaders/block_pages.wesl`。
- Modify — `crates/voxel-assets/src/{lib,texture_array/mod,assemble/client,content}.rs`、`crates/voxel-render/src/{material/mod,mining,options/mod}.rs`、`crates/voxel-scene/src/horizon/mod.rs`、`crates/voxel-particles/src/{lib,effect,surface}.rs`、`assets/shaders/{voxel,voxel_prepass,mining_cracks,horizon,particle_surface_fragment}.wesl`。
- Test — `pages.rs` 内联，Modify `crates/voxel-assets/tests/load_content.rs`、`crates/voxel-render/tests/water_volume/main.rs`、`crates/voxel-particles/tests/particles/emission.rs`，`crates/voxel-scene/src/horizon/mod.rs` 内联，Create `crates/voxel-render/tests/water_volume/pages.rs`。

**Interfaces**
- Consumes — `TextureArrayBuilder::finish(self) -> TextureArray`、`TextureArray::check_layers(&self, device_limit: u32) -> Result<(), ContentError>`、`TextureRef::MAX_LAYERS: u32` 和 `BlockTextures.layer_animations: Vec<[u32; 2]>`。
- Produces — `TexturePages { first: Image, rest: Option<Image> }`，`TexturePages::split(image: Image, max_layers: u32, max_side: u32) -> Result<Self, ContentError>`。保留 `BlockTextures.array` 为首页，加 `extra_array: Option<Handle<Image>>` 和 `BlockTextures::extra(&self) -> &Handle<Image>`，单页复用首页句柄。WESL `page_address(layer: u32, capacity: u32, side: u32) -> vec3<u32>` 返回页内格 X/Z 与层号。

- [ ] **写失败测试** `final_frame_crosses_page_boundary`、`stock_pack_keeps_every_layer`。将两帧异色动画放在 255，逐 mip 比较重组后的原字节，`assert_eq!(layer_counts, [256, 144]); assert_eq!(full_counts, [400]); assert_eq!((256 / capacity, 256 % capacity), (1, 0));`。覆盖 257 单层尾页、4096 成功、4097 拒绝，叠图源不入表，透明处等于原石。离屏用例 `paged_frames_match_single_array` 比较颜色、深度遮罩、裂纹与手持物，在 `voxel-scene`、`voxel-particles` 分别加 `paged_landmark_frame`、`paged_debris_frame`，给首页与尾页不同颜色，验证跨页末级 mip 与碎屑像素。若适配器只有 256 层，分别强制上限 8 和 16，在 16 层小样上比较第 7→8 帧，另验真实 400 层两页。
- [ ] **确认失败** `cargo test --locked -p voxel-assets --lib final_frame_crosses_page_boundary`，FAIL 于缺 `TexturePages`。旧 `check_layers(256)` 会拒绝 400 层。
- [ ] **拆分上传** 导出 `TexturePages`。在 `assemble/client.rs:284-384` 去掉 `share_stills_if_needed`，把 `texture_array/mod.rs` 的旧回退测试改为验证全部 17 张树叶均保留独立层。先按 4096 校验逻辑总量、烘焙图标、透明掩码与材料，再移出 `image` 拆页。保持层优先的完整 mip 链、sRGB、采样器、逻辑动画与发光表，单层尾页显式用 D2Array 视图。流水 64² 的独立数组照旧校验。
- [ ] **绑定分页** `crates/voxel-game/src/lib.rs` 已禁用 `TEXTURE_BINDING_ARRAY`，用两个普通数组绑定。首页容量取 `textureNumLayers(first)`，后页按 `k=layer/capacity−1`、层 `layer%capacity` 定位。默认第二张原样 144 层。超过两页的自定义包将后页按行排进第二张数组的等大方格，格数每边取能容纳这些页的最小二次幂，逐 mip 独立复制至每格 1×1，检查边长和每页层数。用 `(格坐标+fract(uv))/side`，梯度同除 `side`，整数加载另加该 mip 格偏移。
- [ ] **接通采样** 世界和共用材质的手持物、预通道与地标增加绑定 132，补齐 `VoxelExt` 所有 builder 调用，地标另以 135 绑定逻辑动画表，裂纹用 3，Hanabi 在既有 0…5 后追加槽 6。按 `base+frame` 选页，预通道和地标也读动画表与相同时间，地标保留末级 mip，裂纹底图和阶段各自寻址，碎屑沿用顶点给出的最终层。保留草皮变体、静水过渡及负层流水分支。共享寻址模块由各入口导入，Hanabi 沿 `SurfaceModifier::apply_render` 复用同一 WESL 源。
- [ ] **确认通过** `cargo test --locked -p voxel-assets`、`cargo test --locked -p voxel-render --test water_volume paged_frames_match_single_array -- --ignored --nocapture`、`cargo test --locked -p voxel-scene --lib paged_landmark_frame -- --include-ignored`、`cargo test --locked -p voxel-particles --test particles emission -- --include-ignored` 应 PASS。记录实际适配器限制和强制拆页的回读，不能以 CPU 断言代替 GPU 结果。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 3　让同一套地层决定近景、探针和砂砾（§3、§5.3、§7）

**Files**
- Create — `crates/voxel-worldgen/src/regional/geology.rs`。Modify `D/worldgen/settings.json`、`crates/voxel-worldgen/src/{config,lib}.rs`、`crates/voxel-worldgen/src/regional/{mod,palette,profile,surface,column,horizon,groundcover/habitat,trees/mod,ruins/mod}.rs`。复用 `crates/voxel-worldgen/src/regional/field.rs`、`crates/voxel-worldgen/src/regional/erosion.rs` 的原始场和格网。
- Test — `crates/voxel-worldgen/src/regional/geology.rs`、`crates/voxel-worldgen/src/regional/column.rs` 内联，Create `crates/voxel-worldgen/tests/regional/geology.rs`，Modify `crates/voxel-worldgen/tests/regional/{main,ruins}.rs`、`crates/voxel-worldgen/tests/biomes.rs`。

**Interfaces**
- Consumes — `Geology::sample(config: &WorldgenConfig, world: DVec2) -> Self`、`Grid::stencil(&self, world: I64Vec2) -> ([[Node; 4]; 4], Vec2)`、`Region::surface(&self, config: &WorldgenConfig, world: I64Vec2) -> Surface`。
- Produces — `WorldgenConfig.geology: Option<GeologyConfig>`，`GeologyConfig` 按 §3.3 取 `namespace: String`、省宽、两种扰动及山地偏移 `i32`、两厚度区间 `[i32; 2]`、三组 `[Rock; 3]` 层序与 `indicators: IndicatorConfig`。后者为 `depth/offset: i32`、`one_in/cap/loose_one_in: u32`。导出 §2.1 顺序的 `#[repr(u8)] enum Rock`、`Rock::ALL: [Rock; 9]`、`Rock::key(self) -> &'static str`、`Rock::srgb(self) -> [u8; 3]`、`TryFrom<&str> for Rock`（`Error = ()`）。
- Produces — `Layers { smooth: i32, cuts: [i32; 2], rocks: [Rock; 3] }`、`Layers::rock_at(&self, y: i32) -> Rock`。`Stratigraphy<'a>` 借用配置和区域，`From<(&'a WorldgenConfig, &'a Region)>` 构造，`smooth(&self, p: I64Vec2) -> i32`、`layers(&mut self, p: I64Vec2) -> Option<Layers>`。
- Produces — `Column.layers: Option<Layers>`，`Surface::raw_top(self, ids: &Palette, depth: i32) -> i32` 和 `Surface::substrate(self, y: i32, ids: &Palette, depth: i32, layers: Option<&Layers>) -> BlockId`。`Palette.rocks: Option<[RockIds; 9]>`，每个 `RockIds` 绑定 `raw/gravel/loose: BlockId`。

- [ ] **写失败测试** `geology_provinces_and_cuts`、`geology_shared_stencil`、`geology_cover_and_fallback`。用 `S=330,T=38,M=60` 的山地列和 §3.2 山脊算例，断言如下。平面、线性坡面和单节点脉冲手算滤波，跨 ±512 用相邻区域独立计算，锚点等距时比较 Z 再比较 X。禁矿、禁洞测试 18 段陶瓦与深度 48 的当地原石。单石夹具先 `config.ores.clear()` 再设 `config.geology = None`。

```rust
assert_eq!(layers.cuts, [292, 232]);
assert_eq!([304, 293, 292, 233, 232].map(|y| layers.rock_at(y)),
           [Rock::Basalt, Rock::Basalt, Rock::Gneiss, Rock::Gneiss, Rock::Granite]);
assert_eq!(peak.terrain.ground - 304, 126);
assert_eq!((band_count, period), (18, 48));
assert_eq!(cliff.raw_top(&ids, 3), cliff.terrain.ground);
assert_eq!(beach.raw_top(&ids, 3), beach.terrain.ground - 1 - (3 + beach.profile.soil).max(0));
```

- [ ] **确认失败** `cargo test --locked -p voxel-worldgen geology_`，FAIL 于缺 `Rock`、`layers` 或 `Cover::Gravel`。
- [ ] **绑定配置** 在 `config.rs` 按 §3.3 原样声明和填写默认 JSON，`mountain/craton/basin` 用长度 2/2/3 的三元组数组。`GeologyConfig::validate(&self) -> Result<(), WorldgenError>` 在 `Terrain::new` 拒绝非正或奇数省宽、负扰动、锚点或边界扰动分别超过省宽的 1/4 或 1/8、层厚区间非正或倒置、厚度上限和 >3712。`Materials::rocks(&self) -> Result<Option<[RockIds; 9]>, WorldgenError>` 校验命名空间、完整实心原石与砂砾、无碰撞可选取散石，接入 `Palette::try_from` 和 `connecting`。默认 `blocks.stone=horizon:granite_raw`，省略地质且空矿的包只用原有单石。
- [ ] **实现 `crates/voxel-worldgen/src/regional/geology.rs`** 省宽 L 默认 320，中心 `Lq+L/2`。800/801 用 `hash%(2J+1)−J`，默认 J=80，802/803 加 `round(border_warp×clamp(noise(seed,p/96,通道),−1,1))`，默认振幅 32。按距离平方、`q.z,q.x` 取 3×3 最近锚，缓存坐标与一次初始场。相对海拔不再减海平面。先判抬升 ≥0.55 且海拔 ≥90，以硬度 ≥0.50 选行，再判硬度 ≥0.72 且海拔 ≥8，以降雨 <1.00 选行，余下按 <0.84、≥1.10、其余选盆地。
- [ ] **计算层界** 一次 `basin.stencil` 取 4×4，四个 128 格节点各用 `[1,2,1]²/16` 平滑 `altitude`，先 X 后 Z 双线性插值，加海平面或 0 后向下取整。804/805 通道分别按 `p/192`、`p/320` 求 `clamp(0.5+0.8×noise+b,0,1)`，仅盆地上层 `b=0.20`。按配置 20…50、40…100 取下限加跨度乘权重再四舍五入，半格远离零。`cuts=[S−T,S−T−M]`，相等归下一层。岩色按 §2.1 顺序为 `BDB69C 706C65 C69C69 596572 DAD6CD 918780 AC8D85 46484D 818787`。
- [ ] **接入覆盖和切片** 在 `surface.rs:522-532` 仅对启用地质的原沙面且为 River 或 Beach 改 `Gravel`。原石首格为裸崖 G、红岩 G−色带总厚、其余 `G−max(0,dirt_depth+soil)−1`。查砂砾岩种时首格夹到 −128，整段同种，原石填充本身不夹高。保留世界 Y 取模陶瓦、河床水草覆盖、暖海滩棕榈、湖海沙及原水位。`Tile::build` 保留 5×5 生境缓存和 1024 列，`top` 包含 G+1、水面、树和遗址上界，`Column` 改用 builder。`Tile::slice` 重写 `column.rs:144-171` 的两条快速路径，整片证明所有列同岩且无洞后才返回 Uniform，预存共同底层上界。实心前缀按列断点分段，洞仍覆盖前缀，保留 `y > top` 空气早退。
- [ ] **统一地表调用者** 修改 `Column::at`、`Terrain::distant_tile` 和 `Survey::supported(&self, point: I64Vec2, surface: Surface) -> bool`。复用已缓存层序，图块外用同区域短期采样器。地基逐格复查 `[G−2,G]`，只允许桥岸额外接受干砂砾。原替换 `blocks.stone` 的地基负例切到单石包，另测分层薄土及内外一致。核对干岸、崖、河、湖、沙漠、浅海、礁石、冰雪和十种遗址。
- [ ] **确认通过** `cargo test --locked -p voxel-worldgen` 应 PASS，检查不同岩种无矿切片及深部纯底层，旧地形摘要留待任务 10 统一复核。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 4　编译 22 种矿物、30 个窗口，停用洞底矿簇（§4、§5.3）

**Files**
- Modify — `crates/voxel-worldgen/Cargo.toml`、`crates/voxel-worldgen/src/{config,lib}.rs`、`crates/voxel-worldgen/src/regional/{mod,palette,ecology,profile}.rs`、`D/worldgen/settings.json`。
- Test — Create `crates/voxel-worldgen/tests/regional/ore_config.rs`，Modify `crates/voxel-worldgen/tests/regional/main.rs:89-138`、`crates/voxel-worldgen/tests/fixtures/flat.json`、`crates/voxel-assets/tests/fixtures/broken/content/data/horizon/worldgen/settings.json`。后者保留原有资源损坏原因。

**Interfaces**
- Consumes — `GeologyConfig::validate`、`Rock`、`Materials::role(&self, name: &ResourceLocation) -> Result<BlockId, WorldgenError>`、`BlockRegistry::with_property(&self, id: BlockId, name: &str, value: &str) -> Option<BlockId>`。
- Produces — `OreConfig { block: ResourceLocation, nugget: Option<ResourceLocation>, salt: u32, priority: u8, grade: Option<()>, windows: Vec<OreWindow> }`。`OreWindow` 的 `key: WindowKey` 按 `Normal, Mountain, Deep` 排序，`hosts: Vec<Rock>`、`min_depth/max_depth/size: i32`、`shape: ShapeKind` 取 `Cluster, Disc, Pipe`，`half_height/thickness: Option<i32>`、`density: f64`、`rarity: u32`。
- Produces — `OreWindow::reach(&self) -> i32`，`Materials::ores(&self) -> Result<Vec<Deposit>, WorldgenError>`。`Palette.ores` 按配置逐项存 `Deposit { states: [Option<BlockId>; 9], nugget: Option<BlockId> }`，与 `config.ores` 同步配对，窗口本身保留各自的母岩限制。新配置类型由 `crates/voxel-worldgen/src/lib.rs` 导出，枚举按 `snake_case` 解码。

- [ ] **写失败测试** `ore_config_defaults`、`ore_config_rejects_invalid_rules`、`ore_config_retires_clusters`。用下表作独立期望，逐字段比较，`assert_eq!((ores.len(), windows, combinations, nuggets), (22, 30, 51, 10)); assert_eq!((old_clusters, old_rock), (0, 0));`。分别改原始 JSON、已解码结构，要求错误含 `ore_bismuthinite`、`deep` 和对应字段。最小包空表能生成，旧非空 `min_y/max_y/chance` 必须报到 `ores[0]` 的具体键。
- [ ] **确认失败** `cargo test --locked -p voxel-worldgen --test regional ore_config`，FAIL 于旧 `OreConfig` 没有窗口。
- [ ] **改声明和双重校验** 把 `serde_json = { workspace = true }` 从开发移至普通序列化依赖。在 `config.rs` 由 `WorldgenConfig::deserialize_ores<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<OreConfig>, D::Error>` 逐矿读取原始 JSON，提取名字、键和索引，嵌套结构均拒绝未知字段，按出现的键拒绝无关形状字段（含显式 null），解码错误附路径，不先把整个设置变成字典，以免吞掉重复遗址键。`WorldgenConfig::validate_ores(&self) -> Result<(), WorldgenError>` 在 `Terrain::new` 再查下列语义。窗口按 `WindowKey` 固定次序编译，不能改写握手所用的原始数组。保留 `generator_version="regional"`，两份旧夹具改 `ores: []`。
- [ ] **固定拒绝条件** 非空矿表须有地质。拒绝未知字段、重复方块或盐、非空值的 `grade`、优先级越出 1…4、窗口非 1…3 或重键、空或重复母岩、深度不满足 `0≤a≤b<3712`、深窗 `a<121`、非有限或不在 `(0,1]` 的密度、零分母、各窗倒数和 >1。团管只收半高 1…64，盘只收总厚 1…8，半径为正，管加 6 后上界 32，带矿粒上界 14。指示物深度 1…32、偏移 0…3、分母和上限为正，默认 `(32,3,14,12,160)`。测试边界、溢出及 NaN。
- [ ] **校验角色并装入下表** 各窗母岩并集须等于矿石唯一属性 `host` 的值域，逐值建完整实心状态，拒绝额外状态、空碰撞和错绑地物。按名字绑定十种金属对应的矿粒，不按位置绑定。保留 `Palette::connecting` 对全部实际状态的筛查。表中每窗为“键 母岩 深度 形状水平半径×半高或总厚 密度百分数 分母”，常/山/深对应 `normal/mountain/deep`，沉=石灰岩、页岩、砂岩，变=板岩、大理岩、片麻岩，喷=玄武岩、安山岩，花=花岗岩，灰=石灰岩，大=大理岩，片=片麻岩，板=板岩，页=页岩。各窗独立检查，完全展开后按 §4.4 写 JSON。

| salt | m | priority | 窗口 |
|---|---|---|---|
|1301|native_copper|1|常 喷 0–40 团14×10 25 32 ／ 山 喷 0–72 团14×10 25 18|
|1302|malachite|2|常 灰大 0–80 团14×12 35 48|
|1303|cassiterite|2|山 花 0–176 团9×8 40 40|
|1304|bismuthinite|2|常 沉 0–40 团12×10 30 56 ／ 深 花 121–232 团14×14 50 64|
|1305|sphalerite|2|常 喷 0–40 团12×10 30 48 ／ 深 花 121–232 团14×14 50 64|
|1306|native_gold|3|常 花喷 40–224 团9×8 25 128|
|1307|native_silver|3|山 花片 0–120 团8×7 20 112 ／ 深 花片 121–240 团9×9 36 144|
|1308|hematite|1|常 喷 0–72 团14×12 40 32 ／ 山 喷 0–96 团14×12 40 24|
|1309|magnetite|2|常 沉 0–72 团14×10 40 72 ／ 山 沉 0–88 团14×10 40 48|
|1310|limonite|2|常 沉 0–72 团14×10 40 72 ／ 山 沉 0–88 团14×10 40 48|
|1311|lignite|1|常 沉 8–24 盘26×2 85 36|
|1312|bituminous_coal|1|常 沉 40–50 盘32×3 90 28|
|1313|graphite|2|常 变 40–120 团14×12 40 52|
|1314|sulfur|2|深 喷 121–140 盘14×4 32 40|
|1315|cinnabar|2|山 片板 8–120 团11×10 50 48 ／ 深 片板 121–160 团12×10 50 48|
|1316|saltpeter|2|常 沉 6–36 盘22×4 40 76|
|1317|sylvite|2|常 页 8–36 盘22×4 35 60|
|1318|borax|3|常 灰页 6–36 盘16×3 20 128|
|1319|halite|2|常 沉 40–60 盘24×5 85 56|
|1320|lapis_lazuli|3|常 灰大 6–96 团16×14 12 112|
|1321|diamond|4|常 花 64–248 管4×56 15 240|
|1322|emerald|4|常 花 64–248 管4×56 15 640|

- [ ] **移除洞底矿簇** 删 `Surface::caves` 的矿种遍历、`BiomeProfile.richness` 与旧概率检查。保留至多三段合并、严格 `floor < y < roof`，仅 `floor+1` 且 `site%100==3` 放荧光菇。替换旧测试里恰好煤铁两条的解构，保留洞空和顶板断言，任务 5 补上真矿重排测试。
- [ ] **确认通过** `cargo test --locked -p voxel-worldgen`、`cargo test --locked -p voxel-assets --test load_content broken_content_exits_with_error` 应 PASS。此检查点验证配置、无矿基底和洞段，尚未写入新矿。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 5　跨边界重放、裁决和切片写矿（§4.1、§5、§7.2、§10.1）

**Files**
- Create — `crates/voxel-worldgen/src/regional/veins/{mod,shape}.rs`。Modify `crates/voxel-worldgen/src/regional/{mod,column,erosion}.rs`。
- Test — 在 `crates/voxel-worldgen/src/regional/veins/{mod,shape}.rs`、`crates/voxel-worldgen/src/regional/column.rs` 内联，Create `crates/voxel-worldgen/tests/regional/veins.rs`，Modify `crates/voxel-worldgen/tests/regional/main.rs`、`crates/voxel-worldgen/tests/biomes.rs`。

**Interfaces**
- Consumes — 任务 3 的 `Stratigraphy`、`Layers`、`Surface::raw_top`，任务 4 的 `OreWindow`、`Deposit`，`hash(seed: i32, p: I64Vec2, channel: u64) -> u64`、`unit(bits: u64) -> f32`、`Region::sample(&self, config: &WorldgenConfig, world: I64Vec2) -> (TerrainSurface, Climate)`。
- Produces — `type VeinKey = (u32, i64, i64, WindowKey)` 表示 `(salt,q.z,q.x,key)`。`Vein` 持有键、优先级、种子、中心 XZ/Y/S、绝对窗、山地门槛、按窗筛过的状态表、矿粒 ID 和定形参数。`Vein::bounds(&self) -> (I64Vec2, I64Vec2)` 返回闭矩形，`span(&self, p: I64Vec2, smooth: i32) -> Option<RangeInclusive<i32>>` 给列高段，`hits(&self, p: I64Vec2, y: i32, smooth: i32) -> bool` 判几何与密度。
- Produces — `Replay<'a>` 借 `&WorldgenConfig`、`&Region`、`&Palette` 并持有 `Stratigraphy<'a>`。`Replay::intersecting(&self, lo: I64Vec2, hi: I64Vec2, metals_only: bool) -> Vec<Vein>`、任务 6 加入的 `Replay::column(&mut self, p: I64Vec2) -> Column` 用于外部探针。`Column::winner<'a>(&self, p: I64Vec2, y: i32, ordered: impl IntoIterator<Item = &'a Vein>) -> Option<(VeinKey, BlockId)>` 统一裁决。
- Produces — `VeinIndex::new(origin: I64Vec2, veins: Vec<Vein>) -> Self`、`VeinIndex::at(&self, column: usize) -> impl Iterator<Item = &Vein>` 和 `layers: u128`，由 `Tile` 持有。

- [ ] **写起源和几何测试** `veins_origin_vectors` 对种子 20261128 先只测抽签和深度。`veins_shapes_and_priority` 覆盖盘心、边缘、斜管两端、等优先级和高优先级未命中。`pipe` 取金刚石的 `OreWindow`。以下 `draws` 分别输入 `(salt,qx,qz)=(1305,−2,−1),(1305,−32,31),(1301,31,31)`，记录 `(中心X,中心Z,中心深度)`，盘心取 `Y₀=100`、平面、无遮挡，总厚 2 和 3。另断言 `ρ=1` 时只有一格，管端横向位移为 6，山地门槛在中心和边列分别测 273/274。

```rust
assert_eq!(hash(20261128, I64Vec2::new(-2, -1), 1305_u64 << 32), 0x057ebd86ea30c780);
assert_eq!(draws, [(-19, -3, 208), (-499, 508, 21), (503, 500, 27)]);
assert_eq!(disc_spans, [99..=100, 99..=101]);
assert_eq!((pipe.reach(), PROBE_REACH), (10, 63));
assert_eq!(winning_key, (1304, -1, -2, WindowKey::Deep));
```

- [ ] **写切片测试** `prefix_and_uniform_match_reference`、`signed_seams_replay_real_veins`。在内联测试按世界坐标穷举扩边起源与整段 Y，不用切片、位图、列索引和批量填充。直接构造等优先级 1304、1305 深窗同格且均命中花岗岩的两个候选，前者 `q=(−2,−1)`，由 1304 胜出。用平坦合成层序、单窗 `rarity=1,density=1` 和固定种子筛定穿线样本。`assert!(left_hits > 0 && right_hits > 0 && crossing_cuts > 0); assert_eq!(stitched, reference); assert_eq!(reloaded, reference);`。跨 0、±32、±512 分测 X、Z、角点，含负起源、跨正负 Y、世界顶底和 i32 水平两端。另测无洞深层仅前缀有矿、同片多岩无矿、无矿纯片。
- [ ] **确认失败** `cargo test --locked -p voxel-worldgen --lib veins_`、`cargo test --locked -p voxel-worldgen --lib prefix_and_uniform_match_reference`、`cargo test --locked -p voxel-worldgen --test regional signed_seams_replay_real_veins`，FAIL 于缺重放接口或真矿计数为零。
- [ ] **重放起源** 在 `veins/mod.rs` 每矿取各窗 `reach()` 的最大值 R，枚举两轴 `(lo−R).div_euclid(16)..=(hi+R).div_euclid(16)`。`H(k)=hash(seed,q,(u64::from(salt)<<32)|k)`，用一次 `f64::from(unit(H(0)))` 按常、山、深依次分配宽 `1/rarity` 的半开区间，余下放弃。`16q+(H(1)%16,H(2)%16)` 先验可表示和所选窗的真实交集，才用当前 `Region::sample` 取 G。山地中心与待替换列均须达到 `sea_level.unwrap_or(0)+mountain_above_sea`（默认 139+135=274），不合格不重抽。H(3) 在 `[a+h,b−h]` 闭区间取模，空则取 `floor((a+b)/2)`，盘取 `h=thickness/2` 向下取整。整脉裁到 `G(c)−b..=G(c)−a` 和世界范围，不移动矿体。同一矿在同一起源格不因 Y 分片重复抽取，埋深 40 只裁决一次。
- [ ] **实现 `veins/shape.rs`** 依 §5.2 在世界格心算局部坐标，噪声截到 ±1。团先裁到 `(±size,±half_height,±size)`，再按三轴归一化，中心半径 0.80，H(4…12) 各取 `unit−0.5` 组成三个半径 0.50 的球心，四项 `max(0,1−(l/r)²)` 之和 ≥0.40。盘用 `size×(0.9+0.1×noise(p/12,H(4)))`，以水平距离除以该局部半径得 `ρ`，要求 `ρ≤1`，盘面随 `S(p)−S(c)` 至多 ±2，厚度 `max(1,ceil(thickness×clamp((1−ρ)/0.25,0,1)))`，顶为盘面加 `(t−1)/2` 下取整，边缘系数 `1−0.4ρ²`。管以 `t=Δy/half_height`、`|t|≤1` 沿从 +X 向 +Z 的第 `H(4)%8` 个 45° 方向偏移 `6t`，半径乘 `clamp(1−0.35t²−0.10t+0.08×noise(p/8,H(5)),0.4,1)`。团管边缘系数 1。保留 `unit(hash(seed,p,H(13)^(u64::from(y as u32)<<32))) < density×边缘系数` 的格。
- [ ] **统一胜者** `Column` 缓存未夹高的原石首格。仅在天然原石、合并洞段外尝试。所有干草土、泥、沙、砂砾列保留 `[G−2,G]`，裸崖可露矿。按优先级降序、完整键升序，验证矿窗、山地、原石母岩、几何、密度后取首个成功者。洞底、洞顶仍可露矿。与关闭矿脉的基底逐格核对全部 51 个组合及非法母岩，禁用无关矿、倒置数组和窗口不得重抽。
- [ ] **接入 `Tile`** 提升 `PROBE_REACH=max(54,31+8,31+32)=63`，断言 `BORDER=1+ceil(63/16)=5`。按键去重并排序，仅保存图块相交脉和逐列连续索引区间。索引仅收水平包围盒覆盖该列的脉，无矿图块用空表。团管半高、盘 `2+floor(thickness/2)` 与绝对窗和世界相交后标记 `y.div_euclid(32)−ChunkPos::MIN_Y`，先裁再移位。无矿片和空列跳过，Uniform 还要无相交矿。雕洞放菇后，按列合并裁过的候选高度段，每格只写一次胜者，再画树、挂饰、遗址。
- [ ] **确认通过** `cargo test --locked -p voxel-worldgen`、`cargo test --locked -p voxel-worldgen --release --test regional -- --ignored --nocapture`、`cargo test --locked -p voxel-world --test regional` 应 PASS。比较正逆序、并发乱序、冷建、淘汰 1024 图块与 96 区域后重建的完整状态名和覆盖物。§5.1 的数值向量不充当真矿样本。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 6　能追到真矿的矿粒与显示当地原石的散石（§5.3、§6、§7.2）

**Files**
- Create — `crates/voxel-worldgen/src/regional/groundcover/indicators.rs`。Modify `crates/voxel-worldgen/src/regional/{groundcover/mod,column,ruins/mod,palette,veins/mod}.rs`。
- Test — `indicators.rs` 与 `crates/voxel-worldgen/src/regional/ruins/mod.rs` 内联，Create `crates/voxel-worldgen/tests/regional/indicators.rs`，Modify `crates/voxel-worldgen/tests/regional/{main,ruins}.rs`、`crates/voxel-worldgen/tests/biomes.rs:303-339`。

**Interfaces**
- Consumes — `Replay::intersecting`、`Replay::column`、`Vein::bounds`、`Vein::span`、`Column::winner`、`VeinIndex::at` 及 `Surface::raw_top`、`Layers::rock_at`。复用 `Write { y: i32, column: u16, state: BlockId }`。
- Produces — `Survey::writes(&self) -> (Box<[Write]>, [u64; 16])` 返回建材和 1024 位足迹。`Indicators<'a, 'g>` 借 `&'a mut Replay<'g>`、`&'a [Column]`、`&'a VeinIndex`、`&'a [u64; 16]` 和图块原点。`Indicators::ranked(&mut self, vein: &Vein) -> Vec<(u64, I64Vec2, i32)>` 返回排序哈希、源列和真实 Y，`Indicators::collect(self) -> Box<[Write]>` 只留下落点，`Tile::draw_indicators(&self, y: i32, cells: &mut [BlockId; Chunk::VOLUME])` 最后绘制。

- [ ] **写矿粒反查测试** `whole_vein_cap_requires_winning_columns`。固定跨角矿脉，控制至少 13 根命中列，合并四图块落点。前 11 名落点互异且均有效，第 12 名落水不得补第 13 名，`assert_eq!(placed.len(), 11);`。覆盖同列五格、偏移 0/3/越界、双埋深 32/33/−1、错误母岩、洞空、竞争输掉、空脉、同点竞争、无矿片接外部线索与跨 Y 先生成上片。对每个落点从实际切片反查同矿，再用全竞争集合验证完整键。

```rust
assert_eq!(ranked.len(), 12);
assert!(placed.len() <= 12 && !placed.is_empty());
assert_eq!((false_positives, nonmetal_hints, max_squared_offset), (0, 0, 9));
assert!((0..=32).contains(&(source_ground - y_star)));
assert!((0..=32).contains(&(target_ground - y_star)));
assert_eq!(winner, Some((source_key, generated_ore)));
```

- [ ] **写散石测试** 在 `groundcover/indicators.rs` 内联 `loose_uses_first_actual_raw_rock`。强制 `loose_one_in=1`，置层序为安山岩／板岩／花岗岩，`S=200,T=20,M=40`，土深含修正为 3。对 `G=205,184,144` 断言 `assert_eq!(raw_y, [201, 180, 140]); assert_eq!(loose_names, ["loose_andesite", "loose_slate", "loose_granite"]);`。在集成测试 `loose_top_overrides_drop_pebbles` 将板岩、花岗岩分别置顶，`assert_eq!(drop_names, ["slate_pebble", "granite_pebble"]);`。核验无土裸崖、砂砾、陶瓦、雪冰、世界底截断及原石位被洞或矿占据。另在 `ruins/mod.rs` 内联 `empty_stacks_exclude_hints`，强制高密度后核对 `assert_eq!((door_hints, courtyard_hints, missing_rubble_hints), (0, 0, 0));`，足迹外仍有线索。
- [ ] **确认失败** `cargo test --locked -p voxel-worldgen --lib whole_vein_cap_requires_winning_columns`、`cargo test --locked -p voxel-worldgen --lib loose_uses_first_actual_raw_rock`、`cargo test --locked -p voxel-worldgen --test regional loose_top_overrides_drop_pebbles`、`cargo test --locked -p voxel-worldgen --lib empty_stacks_exclude_hints`，FAIL 于缺足迹、排名和落点。
- [ ] **收集足迹** 在 `ruins/mod.rs` 调整 `Survey::writes`，同步 `Tile::build` 解构，保持 `survey_ruin` 的完整建材列表。仅对 `Survey::resolve` 通过净空的布局，在 `emit` 跳过空格之前按旋转后完整 `layout.stacks` 记录本图块内列。包含门洞、庭院、坍塌空位和可选植物位。无布局则位图全零。只在足迹内禁止两种线索，深部仍可含矿。选址继续读原始散布物。
- [ ] **整脉排名** 全部参数读 `geology.indicators`，下列数值为默认值。按偏移上限对图块外扩 3 格取带矿粒的脉，中心最多外推 17。每脉遍历世界内完整包围盒，列哈希 `hash(seed,p,H(14))%14==0` 才补外列和全部相交竞争者，按完整键去重。源列最远 31、群系锚 39、竞争中心 63，严禁外列套用图块内 5×5 缓存。逐列取 `span`、绝对窗、世界及 `[G(p)−32,G(p)]` 交集，自上而下找首个本脉胜出格。按 `(hash(seed,p,H(15)),p.z,p.x)` 升序截前 12，再裁图块，不补位。
- [ ] **投放矿粒** `hash(seed,p,H(16))` 偶数或偏移上限为零则原列，奇数用其余位对按 `(dz,dx)` 排列的 `0<dx²+dz²≤9` 整数点取模。检查世界、图块、两列埋深、足迹和无水位。仅最终草皮、泥土、沙或裸原石可承托，露矿拒绝。跨片用同列基底和胜者算顶格。同点按矿脉胜序再按源列排序键选一份。
- [ ] **放散石并复核** 未启用地质则跳过两类线索。启用地质时即使 `ores: []` 仍按 `hash(seed,p,806)%160==0` 尝试散石。按 `layers.rock_at(raw_top.max(-128))` 取散石，忽略洞和矿对取样岩种的影响。散石允许的干地承托面在矿粒基础上另加砂砾、陶瓦、雪、冰。矿粒优先，散石不动原植物。树、挂饰和遗址画完后，按绝对 `G+1` 裁片，仅写空气，矿粒还可替换确为原有干地植物的格。显式排除贝壳、非植物、水生覆盖和后写树冠。释放外列、足迹、额外竞争者与排名。
- [ ] **确认通过** `cargo test --locked -p voxel-worldgen`、`cargo test --locked -p voxel-worldgen --release --test regional -- --ignored --nocapture` 应 PASS。按原生植物、矿粒、散石白名单替换“旧散物点只许空气”和荒地只许枯灌木的断言，继续排除旧物。无阻挡固定样本独立统计限量之前的 `1/14` 和 `1/160`，取至少 10 万列，容差 `5√(Np(1−p))`，另报限量和落点淘汰。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 7　远景按高度显示岩层（§8.2）

**Files**
- Modify — `crates/voxel-worldgen/src/regional/horizon.rs`、`crates/voxel-worldgen/src/lib.rs`、`crates/voxel-world/src/lib.rs`、`crates/voxel-scene/src/horizon/{mod,mesh}.rs`、`assets/shaders/horizon.wesl`。
- Test — Modify `crates/voxel-worldgen/tests/biomes.rs:442-613`，在 `mesh.rs`、`horizon/mod.rs` 内联。

**Interfaces**
- Consumes — `Layers::rock_at`、`Rock::srgb`、`TerrainGenerator::sample_horizon(&self, key: IVec2, resolution: DistantResolution) -> Option<DistantTile>`、任务 2 地标分页。
- Produces — `DistantPoint.rock: Option<DistantRock>`，`DistantRock { cuts: [i32; 2], rocks: [Rock; 3] }`，经 `voxel-worldgen` 和 `voxel-world` 导出 `DistantRock`、`Rock`。`Ground::paint(&self, painter: &Painter<'_>) -> Vec<u8>` 保留表面，新增 `Ground::rock_data(&self) -> Vec<u8>` 返回逐点层界与岩种。

- [ ] **写失败测试** `nested_horizon_rock_cuts`、`horizon_rock_palette_and_seams`。对负区域接缝和粗细共点，`assert_eq!(fine.rock, coarse.rock); assert_eq!(fine.state, bare_state); assert_eq!(Rock::Limestone.srgb(), [189,182,156]); assert_eq!(Rock::Basalt.srgb(), [70,72,77]);`。按禁矿基底核对含矿裸崖，跨两界面的斜坡检查三个色档，同时测水、陶瓦与未启用地质。
- [ ] **确认失败** `cargo test --locked -p voxel-worldgen --test biomes nested_horizon_rock_cuts`，FAIL 于 `DistantPoint` 缺层界。
- [ ] **采样** 在 `Terrain::distant_tile` 复用任务 3，裸岩写两界面与三种索引，砂砾按实际岩种，水面优先。保持 256 格切片、2/4 格共点及 4 格遮挡格网。禁建近景图块、矿脉、洞穴、地物和遗址。近远比对露矿时按母岩归一，保留 `stratified`。
- [ ] **上传和着色** `Ground::paint` 对原石和砂砾直接取 §2.1 色样，保留 alpha 水遮罩，避免白色面乘色。`BuiltTile` 加层数据并改 builder，粗细两种 `Rgba16Uint` 数组随同槽 `ImageLayer::replace` 发布，绑定 133/134。两界面夹至 −129…3583 后加 129，第三分量按每岩 4 位编码，第四分量标裸岩。以 `Rock::ALL` 写入 `HorizonMaterial` 绑定 136 的九项线性 `Vec4` 色表。在 `horizon.wesl` 用原始地面高度 `natural.y−1` 选层，层界跟随 `Ground::parents` 的对角线、共边与细节渐变。索引用最近有效点整组读取，仅混合解析后的颜色。保留陶瓦、树冠、地标和水面路径。
- [ ] **确认通过** `cargo test --locked -p voxel-worldgen --test biomes`、`cargo test --locked -p voxel-scene --lib horizon`、`cargo test --locked -p voxel-scene --release --lib measure_horizon_tiles -- --ignored --nocapture` 应 PASS，报告含层数据的实传字节，实机复验见任务 11。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 8　小地图、出生和动物生境（§8.2）

**Files**
- Modify — `crates/voxel-player/src/hud/minimap/{surface,view}.rs`、`crates/voxel-world/src/animals/habitat.rs`、`crates/voxel-worldgen/src/terrain.rs`、`crates/voxel-worldgen/src/regional/{mod,palette}.rs`。核对 `crates/voxel-world/src/spawn.rs:40-80` 现有几何逻辑。
- Test — Modify `crates/voxel-player/tests/minimap.rs`、`crates/voxel-world/tests/{regional,simulation/animals}.rs`，`spawn.rs`、`view.rs` 内联。

**Interfaces**
- Consumes — `Rock::ALL`、`Rock::key`、`Rock::srgb`、`Blocks` 同步状态表、`Generator::spawn_cell(&self, blocks: &BlockRegistry) -> IVec3`。
- Produces — `Surface::vote(self) -> Self`、`Surface::rock(self) -> Option<Rock>`、`From<Rock> for Surface`，保留 `Stack::pixel(&self, index: usize) -> Pixel`。`TerrainGenerator::is_natural_ground(&self, state: BlockId) -> bool` 查询预编译的地表状态集合。

- [ ] **写失败测试** `geology_map_hides_ore` 在无生成器的 `Mirror` 上按西北、东北、西南、东南放等高板岩、石灰岩、沙和草，验证等高西北优先、圆石桥压过水、揭去线索后同色。`geology_spawn_and_habitat` 检查三种动物及玩家顶面、脚部和头部。`assert_eq!(size_of::<MapPixel>(), 4); assert_eq!(size_of::<Surface>(), 1); assert_eq!(ore_pixel, host_pixel); assert_eq!(winner.surface, Surface::Slate); assert!(!g.is_natural_ground(nugget));`。
- [ ] **确认失败** `cargo test --locked -p voxel-player --test minimap geology_map_hides_ore`、`cargo test --locked -p voxel-world --test simulation geology_spawn_and_habitat`，FAIL 于缺岩色和承托表。
- [ ] **小地图** `Materials::from` 只从已同步的状态编译九个无载荷枚举值。原石、砖、砂砾、圆石按键识别，矿石按 `host`，跳过无碰撞线索。`vote` 把九种聚合成 `Stone`，2×2 仍按票数、高度、西北顺序保留胜出样本，新圆石继承高桥面优先。`Colors::rgb` 先取岩色再应用坡度与历史衰减，旧石类 `[135,131,124]`。不记录矿种和地下坐标。
- [ ] **出生和动物** `Palette` 由原四项与原石、砂砾、实心矿的绑定编译表，`Probe::inspect` 查已加载状态，保留整格碰撞、天然 3 格／编辑 8 格复查、岸线和草羚只认草皮。`SpawnSearch::dry_site` 仍验最终承托、视介质与整个人体，`clear_view` 要求眼高朝 −Z 的 0…4 格纯空气。固定同地有无线索验证脚部无阻、线索不能承托，排序继续只用原水林坡度。
- [ ] **确认通过** `cargo test --locked -p voxel-player --test minimap`、`cargo test --locked -p voxel-player --lib minimap`、`cargo test --locked -p voxel-world --test regional --test simulation`、`cargo test --locked -p voxel-world --lib spawn` 应 PASS。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 9　权威采收、存档与握手，统一升到修订 13（§6.2、§9）

**Files**
- Modify — `crates/voxel-worldgen/src/lib.rs:26-29`、`README.md`、`README.en.md`、`docs/superpowers/README.md`（同步版本和实际玩法）。沿用 `crates/voxel-server/src/{actions,lib,sessions/lifecycle}.rs`、`crates/voxel-world/src/{edit/selection,generate,save/level,save/codec}.rs`、`crates/voxel-assets/src/{content,assemble/mod}.rs`，不新增消息和存档字段。
- Test — Create `crates/voxel-server/tests/multiplayer/geology.rs`，Modify `crates/voxel-server/tests/multiplayer/{main,ruins}.rs`、`crates/voxel-world/tests/simulation/save.rs`、`crates/voxel-game/tests/multiplayer/acceptance.rs`。

**Interfaces**
- Consumes — `Simulation::connect(rules: ContentRules, settings: ServerConfig, at: IVec3) -> Self`、`WorldSave::open(dir: PathBuf, registry: Arc<BlockRegistry>) -> Result<Self, SaveError>`、`session_digest(blocks: &Blocks, items: &Items, gameplay: GameplayHash, settings: &WorldgenSettings) -> ContentDigest`。
- Produces — `TERRAIN_REVISION: u32 = 13`。原 `ChunkCodec::encode(&self, chunk: &Chunk) -> Result<Vec<u8>, SaveError>`、`decode(&self, bytes: &[u8]) -> Result<Chunk, SaveError>` 按完整状态名往返，独立物品按资源名往返。

- [ ] **写失败测试** `geology_revision_and_digest`、`geology_race_awards_once`、`geology_edits_survive_reopen`。在临时目录建立格式 6、修订 12 的世界，含已发布检查点和裸目录两种，并保留更老样本。对完整文件树做相对路径与 BLAKE3 摘要。`assert_eq!((TERRAIN_REVISION, Level::VERSION, PROTOCOL_VERSION), (13, 6, 20)); assert!(error.contains("unsupported terrain revision 12")); assert_eq!(after, before); assert_eq!((accepted, awarded, private_receipts), (1, 1, 1));`。
- [ ] **确认失败** `cargo test --locked -p voxel-server --test multiplayer geology_revision_and_digest`，FAIL 于修订仍为 12。不要用格式错误替代修订错误。
- [ ] **沿用权威事务** 用默认包记录一处限量内真矿粒、对应小矿脉和附近散石的固定种子与坐标，测试中先核实自然状态。仿 `ruins.rs` 用进程内房主和 QUIC 客人轮换先手，再用 `acceptance.rs` 两个 QUIC 客户端争同格。验证空手即时、选框外点空、工具零损耗、支撑拆除连锁掉一份、换栏中断、超距和重复完成请求被拒。分开统计地面实体、入包数与仅归拾取者的回执，矿格另验错误工具无掉落。
- [ ] **验证编辑优先级** 分案捡走线索保留矿、采尽整脉保留线索、取散石后原址建房。卸载、重连、重开后核对洞口、余矿 `host`、建筑、未采邻片和背包，损坏已编辑切片只能报错或重试。保留 `EditedChunks` → 磁盘编辑 → 无编辑才按种子生成的次序。
- [ ] **更新版本与摘要测试** 只改一次地形常量与说明。临时包分别只变盐、合法窗口母岩分配、密度、工具标签、燃料或地形修订，重算四字节小端修订、`GameplayHash::for_world` 和注册表组合并实发 Hello，均得 `RejectReason::ContentMismatch`。只换翻译、像素、种子或群系颜色摘要不变。数组重排可变摘要，任务 5 的生成顺序测试仍须通过。同步两份 README 和索引基线，明确新世界、98 配方及石器断点，暂不宣布完成。
- [ ] **确认通过** `cargo test --locked -p voxel-server --test multiplayer`、`cargo test --locked -p voxel-game --test multiplayer geology_`、`cargo test --locked -p voxel-world --test simulation`、`cargo test --locked -p voxel-world --lib save`、`python3 tools/check_docs_index.py` 应 PASS。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 10　八种子基线、矿体分布和找矿距离（§10.1–10.2）

**Files**
- Modify / Test — `crates/voxel-world/tests/worldgen_stats/{main.rs,baseline.txt}`、`crates/voxel-worldgen/src/regional/veins/mod.rs` 内联 `tests`。Create `crates/voxel-world/tests/worldgen_stats/search.rs`。
- Output — `target/geology/{distribution,walk,baseline}.txt`。数值改动只在 `D/worldgen/settings.json`，有实测依据时同步任务 4 的数值测试与规格，保留初始参数对照。

**Interfaces**
- Consumes — `Survey::new(rules: &ContentRules, seed: i32) -> Self`、`Survey::sample_chunks(&self) -> BTreeSet<ChunkPos>`、`Resource::record(&mut self, spawn: IVec3, cell: IVec3)` 和任务 5 的私有重放与胜者接口。
- Produces — 在测试内扩展 `Survey::resources(&self, lines: &mut Vec<String>)`，`Survey::walk(&self) -> String` 输出找矿距离。矿体统计直接在 `veins/mod.rs` 的内联测试借用生产查询，不导出矿点 API。

- [ ] **写失败测试** `geology_resource_rows`、`geology_walk_cost`、`vein_distribution`。后两者为 release 下显式运行的 `#[ignore]` 扩展统计。用两处隔水和高差 1/2 的小样本检验“直线最近不一定能走到”，用 1…10 格的十条非空脉、另两条空脉检验 `assert_eq!((median, p90, empty), (Some(5), Some(9), 2)); assert_eq!(no_samples, None); assert_eq!(counts, [9,9,22,10,9]); assert_eq!(legacy_total, 0);`。
- [ ] **确认失败** `cargo test --locked -p voxel-world --test worldgen_stats -- --nocapture`，FAIL 于旧基线修订号、资源行和区块摘要。先保留差异供审查。
- [ ] **扩常规基线** 对 `-2147483648,-1980697397,-1,0,1,20261128,123456789,2147483647` 分别冷建并求真出生点。保留 `check_spawn`、17×17 群系、出生片及 26 邻居和同范围第 0 层去重、木料与全状态名及覆盖物摘要。按岩种列原石、砂砾、散石，按矿种合并所有母岩并列各矿粒，列出全局约束中五个旧岩矿的零值，保留三维曼哈顿最近格。九种散石分别找自然实例，板岩或花岗岩散石为零的种子单列。
- [ ] **统计完整矿体** 中心归属 `[−1024,1024)²`。按实际相交图块遍历至外扩 32 的边带，每个图块用自己的区域重放全部竞争者，只给中心在窗内的胜者入账。登记通过中心海拔检查的候选，包含被世界底、错误母岩、洞穴或竞争完全截去的零产出脉。仅扫描候选的完整高度范围直至世界底，按 `VeinKey` 合并所有切片、跨区及洞两侧真矿格。每矿报候选、空脉、非空脉、格数、母岩／窗口、非空格数排序第 `ceil(0.5N)`、`ceil(0.9N)` 项和六邻接连通块数。空样本写“无样本”。用实际切片抽验计数、位置和母岩。
- [ ] **测找矿距离** 在出生点 X/Z 各 ±256 格逐列读取真实地表和净空。报最近矿粒的矿种、坐标及水平欧氏距离，再在可站立干地四邻接 BFS，检查实际支撑、人体碰撞和高差 ≤1，报最近可达矿粒列的步数。列出无矿粒和有矿粒但不可达两组种子，复查省、有效源列、限额和落点淘汰。散石不参与。
- [ ] **补样和调参** 缺样向外每圈 512 格，止于 `[−4096,4096)²`，单报种子、范围与坐标，固定窗分位数不混入补样。要求自然世界合计 22 矿均有非空实例，重点查深硫磺、高山锡石、烟煤、岩盐。可控样本覆盖 51 种母岩状态和十种真矿粒。空窗先查层序、G/S、窗裁剪和竞争，仍缺样则注明并阻止验收。记录调参前后数据与理由，重跑任务 4–9，禁止改母岩掩盖缺样。
- [ ] **复核后更新** 运行下列命令，逐种子审查所有零值、计数和差异后才替换 `baseline.txt` 八段。场景四片指纹留到任务 13 做双端核验。最终重跑均须 PASS，报告非空。

```sh
mkdir -p target/geology
cargo test --locked -p voxel-worldgen --release --lib vein_distribution -- --ignored --nocapture > target/geology/distribution.txt
cargo test --locked -p voxel-world --release --test worldgen_stats geology_walk_cost -- --ignored --nocapture > target/geology/walk.txt
cargo test --locked -p voxel-world --test worldgen_stats -- --nocapture > target/geology/baseline.txt
VOXEL_WORLDGEN_SEED=20261128 cargo test --locked -p voxel-world --test worldgen_stats -- --nocapture
```

- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 11　复测冷生成预算并定位成本（§7.2、§10.3）

**Files**
- Modify — `crates/voxel-worldgen/benches/worldgen.rs`。Test — `crates/voxel-worldgen/src/regional/column.rs` 内联，Create `crates/voxel-worldgen/tests/fixtures/geology_workloads.json`。Output — `target/geology/bench/`。
- 仅在定位到超支后修改对应的 `crates/voxel-worldgen/src/regional/{column,geology,veins/mod,veins/shape,groundcover/indicators}.rs`。

**Interfaces**
- Consumes — `TerrainGenerator::generate_with_connections(&self, pos: ChunkPos) -> (Chunk, Vec<LocalPos>)`、`erosion_cache_stats(&self) -> TerrainCacheStats`、`VeinIndex.layers`。
- Produces — 保留 `bench_generate(c: &mut Criterion)`，新增 `bench_geology(c: &mut Criterion)`，从实际样本读取 `(seed, [cx,cy,cz])`。输出各轮中位数、P95、缓存峰值、跳过比例和冷生成比值。

- [ ] **写失败测试** `geology_workload_census` 从文件读取无矿深层、实际含矿、矿粒密集跨界三组样本。`assert_eq!(empty_mask & slice_bit, 0); assert!(ore_cells > 0); assert!(hints_west > 0 && hints_east > 0); assert_eq!(skipped + visited, 116);`。额外确认跨界源属于同脉。
- [ ] **确认失败** `cargo test --locked -p voxel-worldgen --release --lib geology_workload_census -- --nocapture`，FAIL 于未登记工作负载。
- [ ] **固定样本** 从任务 10 的实测结果选取并写入种子和区块坐标。测试内从位图统计跳过率、读取区域和图块缓存峰值，不给热路径加计数器。新基准组按三个样本分开计时，保留原有冷地表、热地表和冷全栈基准的名称、位置和循环。`iter_batched` 在计时外新建生成器，不计装配、编译和资源加载。
- [ ] **交替测量** 用 `git archive` 导出旧版源码及对应内容，不切换当前目录的分支。每次对照保存在新的目录，避免覆盖或混入其他测量。两边固定同机、工具链、release 参数、线程数、种子 20261128 和 X/Z 原点，确认选中同一地表片。每轮都保存 Criterion 原始分布。

```sh
old=$(mktemp -d)
git archive 6d395cd9 | tar -x -C "$old"
mkdir -p target/geology/bench
out=$(mktemp -d "$PWD/target/geology/bench/run-XXXXXX")
for n in 1 2 3; do
  (cd "$old" && CARGO_TARGET_DIR="$old/target" cargo bench --locked -p voxel-worldgen --bench worldgen -- --save-baseline "old-$n") || exit 1
  CARGO_TARGET_DIR="$PWD/target" cargo bench --locked -p voxel-worldgen --bench worldgen -- --save-baseline "new-$n" || exit 1
done
cp -R "$old/target/criterion" "$out/old"
cp -R target/criterion "$out/new"
```

- [ ] **确认通过** 重跑 `cargo test --locked -p voxel-worldgen --release --lib geology_workload_census -- --nocapture` 应 PASS。用每轮 `estimates.json` 的 `median.point_estimate` 再取三轮中位数，按 `sample.json` 每个 `times/iters` 取 P95。分别要求 `cold_surface` 和 `full_stack/cold` 新旧比 ≤1.10。超支先查空列、外侧重复探针和相交范围，优化后重跑任务 5、6、10 和全部交替轮次，不能省略真实矿核验。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 12　复拍天然地形和两种画质（§10.3）

**Files**
- Create — `crates/voxel-game/examples/geology/{main.rs,route.json}`。参考 `crates/voxel-game/examples/{landscapes/main,common/photo}.rs`。Test — 在新 `main.rs` 内联。Output — `target/geology/shots/{high,classic}/`。

**Interfaces**
- Consumes — 任务 10 的自然样本、`GamePlugin`、`ShaderProfile::High.options()`、`ShaderOptions::classic()`、`WorldSeed(i32)`、`DayTime`、`BlockTextures` 和 Bevy 截图回读。
- Produces — `Route { seed: i32, shots: Vec<Shot> }`、`Shot { name: String, ticks: u64, view: [[f32; 3]; 2], cut: Vec<[i32; 3]> }`，同一路线共用一个种子，`main() -> AppExit` 按环境变量 `GEOLOGY_PROFILE` 选择模式，保存 PNG 和 `manifest.json`。

- [ ] **写失败测试** `natural_geology_route` 读取路线后以真实生成器抽验目标方块、样本对应和剖面。`assert_eq!(shots.len(), 7); assert_eq!(nugget_mineral, exposed_mineral); assert_eq!(pebble_rock, local_rock); assert!(cut_cells.iter().all(|p| p != &target_ore));`。
- [ ] **确认失败** `cargo test --locked -p voxel-game --example geology natural_geology_route`，FAIL 于缺路线或标记样本。
- [ ] **落地机位** 从同一自然种子挑崖壁分层、洞壁矿纹、地表矿粒、散石与露头、远近交接五组，补同矿剖面及陶瓦与普通岩层同框。沿用现有拍摄例的固定日时、视角、流送及曝光稳定条件，保留选框与小地图用于复查。只在独立内存世界按 `cut` 挖开遮挡，禁止造矿或摆线索。清单记种子、坐标、视点、方向、时刻、模式、适配器限制和真实页层数，全部回读完成才退出。
- [ ] **隔离复拍** `cargo test --locked -p voxel-game --example geology natural_geology_route` 应 PASS。执行 `cargo build --locked --release --no-default-features -p voxel-game --example geology`。先 `agent-desktop status`，再按下列命令分别设 `mode=high`、`mode=classic`，每次新建私有运行目录。确认本次进程结束和文件落盘后再开始下一次。

```sh
mode=high
runtime=$(mktemp -d)
agent-desktop launch /usr/bin/env --cwd "$PWD" \
  --arg=-u --arg=DISPLAY --arg=-u --arg=WAYLAND_DISPLAY \
  --arg="XDG_RUNTIME_DIR=$runtime" --arg="BEVY_ASSET_ROOT=$PWD" --arg="GEOLOGY_PROFILE=$mode" \
  --arg=dbus-run-session --arg=-- --arg=kwin_wayland --arg=--virtual \
  --arg=--exit-with-session --arg="$PWD/target/release/examples/geology"
```

- [ ] **确认通过** 核对两份清单和 14 张非空实机图，逐组比较色差、闪烁、跨层连续性、线索选框和小地图。另看交接移动过程。启动回执不算通过，缺图或隔离环境不可用时记录缺项，不转到用户桌面。
- [ ] **检查点** 重跑本任务测试，`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 全通过。

### Task 13　双端复核、评审、修复与文档收尾（§9–11）

**Files**
- Test / Modify — `crates/voxel-scene/tests/worldgen_content.rs:115-186`。Modify `README.md`、`README.en.md`、`docs/superpowers/README.md` 和 `docs/superpowers/specs/2026-12-16-geology-and-ore-veins-design.md` 的实施状态行。修复按前述任务归属落回原文件。
- Modify — 仅更新 `docs/superpowers/specs/2026-{11-30-static-water,12-03-tool-mining,12-04-stone-axe-shovel,12-05-crafting,12-05-furnace,12-06-tool-tiers,12-13-infinite-landscape,12-14-sharper-horizon,12-15-dismantlable-ruins,12-15-explored-minimap,12-15-harvested-block-appearance}-design.md` 的取代说明。

**Interfaces**
- Consumes — `Generator::from_settings(settings: &WorldgenSettings, blocks: &BlockRegistry, seed: Option<WorldSeed>) -> Result<Self, WorldgenError>`、`TerrainGenerator::generate(&self, pos: ChunkPos) -> Chunk`、任务 10–12 验收记录。
- Produces — 修订 13 的四个场景指纹、八种子基线、性能和实机证据、同步的两份运行说明及已完成计划索引。无新增运行接口。

- [ ] **先固定双端回归** 扩展 `regional_generation_reproduces_the_reference_chunks`，用客户端完整装配与无窗口 `ContentRules::load_dir` 生成相同四片，按各自注册表解码。`assert_eq!(serial.config().ores.len(), 22); assert_eq!(client_names, server_names); assert_eq!(client_overlays, server_overlays); assert_eq!(fingerprints, expected);`。保留种子 20261128、`(0,0),(-1,-1),(1,-1),(0,2)` 和反序并发重建。
- [ ] **确认失败** `cargo test --locked -p voxel-scene --test worldgen_content regional_generation_reproduces_the_reference_chunks -- --nocapture`，预期 FAIL 于修订 12 的四个指纹。若双端先不一致，先修加载或生成，禁止直接接纳新摘要。
- [ ] **评审和修复** 对照 `git diff 6d395cd9` 与 `git status --short` 的新增文件逐项检查 §1–11。复核五条 Review Focus、最后一格覆盖的上下界、空窗和假线索、结构足迹、数组跨页、旧档拒绝与每个热路径的实际证据。每个问题先补可复现的失败断言，再修负责模块，重跑该任务和下游，涉及分布或成本则重做任务 10–12。确认四片差异均来自设计且两端相同，才更新四个指纹。
- [ ] **完成运行说明** 两份 README 同步 9 岩、22 矿、10 矿粒、9 散石、98 条配方、开局木料与木炭、铁器断点、新世界要求、散石实际岩种、采尽不补和统计复跑步骤。索引刷新基线及架构指针，保留旧计划历史和既有取代链。下列验证全过后把规格标为现行已实施、去掉索引和上述 11 份规格取代说明的“待实施”，将旧修订标作当时基线，本计划行改“历史”，不改写旧计划。
- [ ] **确认通过** 从仓库根执行完整验证。所有具名测试应执行并 PASS，索引无重复或遗漏，燃料表零差异，两项冷生成比值均 ≤1.10。对于需要窗口的测试按任务 12 隔离启动。

```sh
cargo test --locked -p voxel-worldgen
cargo test --locked -p voxel-worldgen --release --test regional -- --ignored --nocapture
cargo test --locked -p voxel-world --test worldgen_stats -- --nocapture
cargo test --locked -p voxel-assets --test load_content
cargo test --locked -p voxel-world --test simulation
cargo test --locked -p voxel-server --test multiplayer
cargo test --locked -p voxel-player --test minimap
cargo test --locked -p voxel-scene --test worldgen_content
cargo test --locked --workspace
cargo bench --locked -p voxel-worldgen --bench worldgen
git diff --exit-code 6d395cd9 -- assets/content/data/horizon/data_maps/item/furnace_fuels.json
python3 tools/check_docs_index.py
git diff --check
```

- [ ] **检查点** 重跑本任务测试、任务 0 的逐文件哈希、任务 2 的 GPU 回读及最终索引校验。`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`ruff check tools/` 全通过。交付记录列明实测数据、异常种子、截图位置、评审修复与未验证项，缺证据时保持计划待执行或执行中。
