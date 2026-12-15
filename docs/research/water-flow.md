# 水越过落差时的连接

## 参照和范围

按 Java 版 1.21.4 的命名核对普通水、默认开启的水源转化和完整方块。参考 [Water](https://minecraft.wiki/w/Water)、[Fluid](https://minecraft.wiki/w/Fluid) 和[流体刻流程说明](https://minecraftdocs.dev/systems/world/fluids)。方法名见 [FlowingFluid](https://mappings.dev/1.21.4/net/minecraft/world/level/material/FlowingFluid.html)、[WaterFluid](https://mappings.dev/1.21.4/net/minecraft/world/level/material/WaterFluid.html)、[FluidState](https://mappings.dev/1.21.4/net/minecraft/world/level/material/FluidState.html)、[LiquidBlockRenderer](https://mappings.dev/1.21.4/net/minecraft/client/renderer/block/LiquidBlockRenderer.html) 和 [Entity](https://mappings.dev/1.21.4/net/minecraft/world/entity/Entity.html)。用 [NeoForge 的渲染补丁上下文](https://github.com/neoforged/NeoForge/blob/1.21.4/patches/net/minecraft/client/renderer/block/LiquidBlockRenderer.java.patch)及 [Sodium 对角高与纹理坐标的实现](https://github.com/CaffeineMC/sodium/blob/dev/common/src/main/java/net/caffeinemc/mods/sodium/client/render/chunk/compile/pipeline/DefaultFluidRenderer.java)交叉核对。只归纳行为，不引入代码或素材。

原版没有保存一股水的惯性。计划刻决定水能到哪里，水量差决定每格的流向，几何和动画把各格连起来。下落水在平地重新获得水平传播距离。流进等高的水源池时，池内没有水量差就没有持续的水平推力。不能把整个湖改成放射流。

以东侧为例，东邻有水时，向东分量增加「本格自身水高 − 东邻自身水高」。若东邻可通行且下一格有水，改为「本格自身水高 + 8/9 − 东邻下方自身水高」。四向合成后归一化。计算流向时不能拿渲染角高代替自身水高，否则落点处被抬到顶的角会反过来改变推力。贴墙下落时的 −6 是归一化前的竖直分量，实际速度由实体各自的阻力与浮力决定。

## 改动前核查

| 环节 | Java 版行为 | 本项目位置与结论 |
|---|---|---|
| 水位与扩散 | 方块等级 0 为水源，1–7 的水量为 8 减等级，8–15 读作满量下落水，新下落写 8。每 5 刻先尝试向下，落地后最多横流 7 格。两侧水源加实底或底部水源可补源，优先于上方来水。 | **已有**。`voxel-block/src/fluid.rs` 的 `FluidLevel` 与 `voxel-world/src/fluid.rs` 的 `FlowTick`、250 毫秒队列和退水逻辑相符。30 Hz 固定步下首次到期需要 8 步。 |
| 寻坡 | `getSpread` 先检查相邻候选格，正下方可落即记 0。`getSlopeDistance` 从该候选再找 4 步，所以从原点最远可见第 5 格。只选最短方向，等距同取，没有可达的落差则平铺。已有流水可参与评分，水源不可穿过。 | **部分**。旧 `spread_to_sides` 与 `slope_distance` 在已加载范围内相符。递归重复读格，可能先碰到另一方向的未加载区块，把已知可达的近处落差也推迟。 |
| 水高与顶角 | `getOwnHeight` 为水量除以 9。`getHeight` 在同种水覆盖时为 1。顶角取本格及两正邻，至少一个正邻有水时才计对角。实心忽略，空气计 0，高度至少 0.8 权重 10，其余权重 1，任一有效满高样本让角到顶。 | **已有**。`voxel-block/src/registry.rs`、`voxel-mesh/src/fluid.rs` 的 `FluidSurface` 已这样做，落点邻格的角会和水柱底边相接。`surface.rs` 的普通降高方块逻辑不处理水。 |
| 遮挡与侧壁 | `shouldRenderFace` 隐去同种水内面。`isFaceOccludedByNeighbor` 考虑邻块形状，侧边用两端较高者。露出的侧面与顶面共用上沿，柱身满高。 | **部分**。`mesher.rs`、`fluid.rs` 已剔除内面及完整遮挡，漏掉半砖能完全盖住的浅水侧面。`buffers.rs` 用一个角判断整张顶面是否倾斜，可能漏掉第四角的坡度。 |
| 流向与推动 | `getFlow` 累加四邻自身水高差。邻格可通行且下方有水时也会引流。下落水贴本层或上一层的坚固墙面时，水平归一化后叠加向下 6 再归一化，冰面例外。实体按碰撞箱内水格平均受力，浅水减弱，非玩家再归一化。 | **部分**。`BlockRegistry::fluid_flow` 用遮光代替坚固面，玻璃墙会漏判。`voxel-world/src/edit/mod.rs` 已计算接触，`voxel-physics/src/player.rs` 已有约 1.4 格/秒的稳态推力。`voxel-world/src/drops/motion.rs` 已有漂移，但每次被水压到河床时会把水平速度一起清零。 |
| 顶面、侧面与动画 | `tesselate` 在流向非零时把流水帧中央半宽区域转到下游，静水顶和底面用静水帧。侧面取半宽、按高度截取，V 朝下。位移来自流水帧序列，并不需要另加一遍匀速滚动。 | **部分**。`fluid.rs` 的旋转和朝向、`voxel_packed.wesl` 的流水标记与 `voxel.wesl` 的 `VOXEL_BLEND` 帧选择都在。**缺失**的是相邻格的采样相位连续性。 |
| 素材与光影 | 原版动画承担方向提示。本项目还叠加反射、折射、岸边泡沫与水下散射。 | **部分**。`tools/texgen/sky.py` 由 `texgen.py` 生成灰度静水 32² 和流水 64²，各 32 帧。流水每帧 50 毫秒，实测最接近向正 V 平移 2 像素。U 每 32 像素重复，V 要 64 像素才重复。每格裁同一半导致纵向跳变。`water_above.wesl` 波纹随风，与流向无关，侧面没有波纹。`water_foam.wesl` 把浅流水也当岸线。`voxel-mesh/src/water.rs` 的盒子以 1/16 格向下取整，`voxel-render/src/water/` 只在水下视角构建体积树，不决定水面连接。 |
| 联机与生成 | 服务端推进流体，客户端接收方块状态，再按邻格推导外观。 | **已有**。`voxel-world/src/lib.rs` 禁止远端世界自行推进，`voxel-server/src/chunks/edits.rs` 按修订号发送 `voxel-protocol` 的 `ChunkDelta`，服务端玩家也用同一接触函数。生成器的河湖海使用水源，未发生编辑时不批量启动流体刻。 |

## 差距与实施计划

按视觉影响从高到低，首先是动水过淡且被岸边泡沫覆盖，其次是每格重置纹理、波纹不跟水走，再次是等高池入水点缺少方向提示。半砖遮挡、非平面三角反光以及未加载区块引发的停流只在特定位置出现。

1. 先用共用摄影器在高度 600 搭一格台阶、三格入池、三格外有落差的单格渠道、连续坡阶，真实放水，等待流体和网格稳定，留同机位基线。
2. 优先修正逐格重置的流水采样，使长水柱和顺流顶面沿同一方向连续播放。用现有纹理验证柱顶、柱底和跨区块接缝，保留静水和经典模式。
3. 让高画质流水上的反光和波纹读出流向，核实浅水被岸线泡沫覆盖的程度。等高池只在落点附近表现来水，不向外伪造物理推力。若确需改图，另列美术需求。
4. 补足侧壁局部遮挡、非平面顶角与透明坚固墙的判断。为水高、内面、流向、寻坡边界、落地扩散、补源和实体推动补回归测试。保留正确的传播规则。联机可观察的行为变化提升协议版本，地形数据不变则保持地形修订号。
5. 同机位复拍，检查动画帧及静水对照，复测水网格基准、格式、工作区 Clippy、全量测试和离屏 GPU 回读。

## 实现与验证

- **水面和水柱共用纹理坐标。** 保留原来的角高规则，按两端较高处检查半砖遮挡。四角不等高时，着色器按三角形求法线。沿下游的水平距离和下降高度一起决定 V，侧面 V 向下，每格对应 32 个纹素。世界坐标按顶点精度取周期，在负坐标、远坐标和独立区块间仍能接上。测试覆盖上游、唇口、柱身及出水口六条共享边。
- **水面反光跟着流向走。** 沿正 V 移动现有法线图，颜色仍由帧动画驱动。提高动水覆盖率，减少浅流水误起泡和倾斜三角面的强反光。等高池边用接触满高水柱的顶角推导局部出流方向，借水面空闲的两位环境遮蔽值把强度渐变到零。这是本项目的视觉补充，不改池内水位或玩家受力。现有资源即可运行，进一步的纹理方向提示见[美术需求](water-flow-art.md)。
- **模拟按距离逐层查找落差。** 合并同长度路径的首步方向，最多检查 60 个水平位置。当较远处的未加载地形已无法改变胜出方向时，近处的落差可以立即接水。透明坚固墙和冰的判断在两端共用，水中物品撞底后保留水平速度。协议 14 升到 15，方块数据格式和地形输出不变，地形修订号保持 8。

### 复现

在私有 Wayland 会话中用 `agent-desktop` 启动 `cargo run --locked -p voxel-game --example waterfall -- <输出目录> high`，换成 `classic` 复测经典模式。示例只建河床、池水和水源，等附近流体和网格稳定后拍摄 `step`、`pool`、`channel`、`slope`。流水每帧 50 毫秒，静水每帧 100 毫秒。摄影器按两者共同的 3.2 秒周期对齐，在流水第 0、3 帧和静水第 16、17 帧分别拍摄。后缀 `00` 与 `03` 的两张 1920 × 1080 图片相隔 150 毫秒。基线为 `481cb18c` 加同场景，照片位于 `target/waterfall-check/{before,after,before-classic,after-classic}/`。

离屏测试用真实流水帧验证向下约 6 个纹素的误差低于静止、反向或双倍滚动，并分别检查静水岸线、浅滩和落点过渡。本机 `mesh_water` 基准每组 30 个样本，区块网格耗时从约 606 微秒降到 515 微秒，复测约 519 微秒。深水内部直接保留光学体积，略过六面构造。该结果只反映此基准，不能据此推算整帧帧率。

## 自然生成的水怎样开始流动

按[官方 1.21.4 清单](https://piston-meta.mojang.com/v1/packages/6f1ca0c2fb3997ffc5e2d14749ee63af8494fe24/1.21.4.json)校验服务端和映射表，用 `javap` 核对了三条路径。

- 填充地形时，[含水层](https://mappings.dev/1.21.4/net/minecraft/world/level/levelgen/Aquifer%24NoiseBasedAquifer.html)的 `shouldScheduleFluidUpdate` 为真且当前位置有流体，[NoiseBasedChunkGenerator](https://mappings.dev/1.21.4/net/minecraft/world/level/levelgen/NoiseBasedChunkGenerator.html) 才调用 `markPosForPostprocessing`。[LevelChunk.postProcessGeneration](https://mappings.dev/1.21.4/net/minecraft/world/level/chunk/LevelChunk.html) 重读被标记位置，对仍有流体的格子直接执行一次流体刻。后续传播走通常的计划刻。
- [SpringFeature](https://mappings.dev/1.21.4/net/minecraft/world/level/levelgen/feature/SpringFeature.html) 检查围岩与开口数，放置泉眼时显式安排延迟为零的流体刻。
- [LakeFeature](https://mappings.dev/1.21.4/net/minecraft/world/level/levelgen/feature/LakeFeature.html) 先检查湖盆边界。下半部若有既不坚实又与待填状态不同的缺口，就放弃该湖。开挖上半部及安放屏障会标记上方的方块，湖内水格没有逐格安排泉眼式的更新。这里的湖泊特征与本项目的流域求解是两套地形算法，共同点是需要先有能蓄水的边界。

### 区块接合与计划刻

生成器只提供地形和水源。在权威世界的 `StreamingSet::Collect` 中，`LoadedConnections` 复用新到区块和已加载邻居的接合检查。均匀区块跳过内部检查，调色板中没有水源的区块也跳过。混合区块按存储顺序从下往上找到第一个开口就停止搜索，排除低于开口的整层水。仅当四个水平邻格或正下方有可替换方块、同种低水位时才唤醒水源。边界等两侧真实数据齐备后双向检查，同批只检查一次。接合面没有水源或对面没有开口时，跳过该方向的水流检查。跨边界的低水位也需要自己执行一次重新定级。平湖和海洋没有向上的更新，也没有常驻扫描。

同批格子按 y、z、x 排序，与编辑及读档共用去重队列，经过 250 毫秒后由原有 `FlowTick` 处理。每固定步最多取 512 格，其余到期任务保持队列顺序。寻坡或补源遇到缺失数据时，整次计划移出活动队列，暂存到第一个缺失区块名下。缺块到达或邻格变化都会让它重新排队。这样挖开水源下方时，无需等远处区块加载。摄影器要求连续 32 帧满足流送、网格和远景就绪条件，且观战相机各轴 64 格内没有活动刻。

坡面每次下落后可以再横流七格，补源也可能继续向外传播。分区预演到稳定需要任意远的邻域，还会忽略邻块中的存档编辑。这里保证同一种子的基础区块可重现，实际传播随服务端加载和编辑时序推进。通过 `VoxelWorld::set_block` 发布修订和增量，远端镜像既不启动也不推进水流。

卸载时按流体格所在的区块清理计划刻。将要再生的区块丢弃活动刻和暂存刻，重新加载时通过内部和边界检查恢复。已编辑区块从缓存或存档读回，跳过内部初始化，待执行和暂存的刻沿用 `entities.json` 的坐标与剩余延迟。读档只恢复有区块存档的计划刻，避免旧存档中的远处天然水源占用每步 512 格的预算。

### 为什么同时修岸

种子 20261128 在 z=459 的旧断面上，x=−973 的河面为 249，河床为 246，东邻湖面为 266，湖底仅 247。粗网格的湖面权重在 0.08 处截止，细网格却在下方继续切河床。只补计划刻会触发两侧水源补源，整面水墙向草坡推进。现用同一条等值线把低洼湖岸抬到蓄水高度，在低河道穿过处留下浅出口，并按风化、切河后的实际地面确定积水范围。陡弯只保护紧邻河道的一圈干岸，包含对角接触，缓坡和河床仍沿用原高度。

同一断面上，水源从 x=−972 的 y=266 到达浅出口。模拟先补满有支撑的 x=−973，再分别从 y=266、262、255 越过三道岩坎，跨过 y=256 的区块接缝，接到 x=−976 的 y=249 河面。集成测试逐格检查中间的流水和下落水，也验证河阶的镜像增量、流到一半保存后继续下落、稳定后重开不产生新修订。

地形修订号从 8 升到 9，因为未编辑区块的湖岸、河岸和植被落点会变。按现有存档校验规则，修订 8 的世界会拒绝加载，未做旧档迁移。协议沿用上一轮的 15，网络仍发送相同的方块状态和区块修订，客户端的流向推导与预测规则未变。

### 实景复测

在独立 KWin Wayland 会话中通过 `agent-desktop` 启动 `cargo run --release -p voxel-game --example landscapes -- target/river-falls-after /tmp/vh-scripts/falls-route.json`。同一晴天、日照刻 21000 下，逐张对照 `target/river-falls/` 的五个机位。湖口西望能看见三段落水，远景的一部分被树冠遮住，补拍的 `target/river-falls-detail/lake-full.png` 能看到完整落差。四格河弯的外岸保持干燥，三格台阶有连续水柱。山溪沿主槽下行，透明水下仍可见方块河床，斜向出口的高光也能看出分格。

用本轮开始前已含水流渲染改动的 release 程序作对照。在 RTX 4060 Laptop、Vulkan、960 × 540 下交替运行 `spawn high small novsync travel`，每版 6 轮，每轮 180 帧。以下均为各轮对应指标的中位数。

| 指标 | 加入生成水更新前 | 加入后 |
|---|---:|---:|
| 初载 51,156 个区块 | 2,800 ms | 2,787 ms |
| 东向飞行帧耗时 P50 | 6.30 ms | 6.44 ms |
| 东向飞行帧耗时 P95 | 10.17 ms | 10.56 ms |

这组数据覆盖出生点附近的飞行。五机位摄影共用约 64 秒，其中包含等待水流传播的时间，不能拿整条路线的耗时当作单帧开销。平湖和深海另有真实种子测试，确认周围区块到齐后没有活动刻，受测区块没有新增修订或待保存标记。
