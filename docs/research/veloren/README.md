# 从 Veloren 看 Voxel Horizon 的下一步

> 本文记录重构前的对照结果。文中的打制流程、旧版地形、时钟和握手只描述 `95bda10`，已删除的路径可在该提交查阅。当前版本的玩法、光影、天气和兼容性见[区域地形与运行说明](../../regional-terrain.md)。

**建议先做一处值得往返的遗址，让玩家把探索所得变成自己建造的设施。** Voxel Horizon 已经能让玩家改变并保存世界。Veloren 最值得学的是怎样给这些改变一个理由，让玩家知道去哪里、带什么、回来能做什么，以及下次为什么还想出发。

本报告以 2026 年 12 月 13 日的两个本地快照为准。Voxel Horizon 为 `95bda10`，Veloren 为 `e9bd5eb5be`。下文将 Voxel Horizon 简称为 VH。下文建议假设 VH 继续主打可编辑世界、手工制作和多人共建。文中“已实现”指在该版本找到相应玩法入口和执行逻辑。单独的模型、翻译、设计稿和枚举不作为完成依据。

- **已经有优势**　挖掘、放置、方块连接、打制、共享容器、熔炉、流体与存档可以一起工作。单人和联机复用权威服务端，已有条件开发多人生产玩法。
- **最影响下一轮游玩的差距**　VH 有 [24 种群系][vh-biomes]，洞穴中也有煤和铁。玩家还需要能辨认的目的地、沿途提示和回家后仍有用的独特奖励。Veloren 把这些接到了角色、NPC、装备、地图和队伍上。
- **影响后续开发的差距**　新增内容需要稳定的配方身份、可验证的取得途径、跨区块的地点记录，以及清楚区分永久状态与临时实体的办法。前两项已经可以在小规模内容上验证。

## 补充对照 · 时钟、光影和天气

**Veloren 有 tick。** [专用服](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server-cli/src/main.rs)和[单人内置服](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/singleplayer/mod.rs)都以每秒 30 次为目标。每次调用服务器更新时传入 [Clock](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/clock.rs) 平滑后的游戏时间增量，单次最多 0.2 秒。渲染帧率可以不同。另有单独的[日长设置](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/settings/mod.rs)，[默认值](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/consts.rs)为现实 30 分钟一天。VH 为了让输入预测、回放和服务端的物理积分一致，在平滑时间之后仍按 1/30 秒的固定步长推进。

**Veloren 有光影系统。** [Voxygen 渲染设置](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/render/mod.rs)列有 Lambert、Blinn–Phong 和 Ashikhmin 三种受光模型，以及关闭、简易和阴影贴图三种阴影模式。[投影管线](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/render/pipelines/shadow.rs)覆盖角色、地形和点光源。近处的投影和远山遮光有不同成本，值得分开控制。VH 使用独立编写的 WESL 材质、Bevy 级联阴影、一个局部阴影立方体和分片高度图。

- [Veloren 开发日志 248](https://veloren.net/blog/devblog-248/)收录了 [Limina 的冰湖](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/248/screenshots/2025-04-16_Limina_icy-waters-2.webp)和 [horblegorble 的松林](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/248/screenshots/2025-04-07_horblegorble_pinelands.webp)。
- [开发日志 250](https://veloren.net/blog/devblog-250/)可对照 [Alley Oop 的山间灯火](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/250/screenshots/2025-05-19_Alley_Oop_the-hills-have-lights-2.webp)和 [horblegorble 的月夜山坡](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/250/screenshots/2025-05-01_horblegorble_moonlit-hillside.webp)。这些图片来自 Veloren 社区，保留在原站，未打包进 VH。

**天气和地形对世界边界的假设不同。** Veloren 的[天气网格](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/weather.rs)每格横跨 16 × 16 根区块柱，[更新任务](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/weather/tick.rs)按[五秒周期](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/weather/mod.rs)调度，[模拟器](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/weather/sim.rs)还允许临时覆盖一片区域。VH 只发玩家附近的窗口和下个时刻的样本。对[全图水文与侵蚀](https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/sim/erosion.rs)，VH 改成了两层有限上游范围的求解，具体接缝条件见[生成设计](../../superpowers/specs/2026-12-13-infinite-landscape-design.md)。

## 一、两条实际玩法路线

### VH 从两块燧石到铁器

1. 找两块燧石和一根落枝。[落枝掉木棍][vh-branch]，当前 `knappable` 标签只接受燧石，普通碎石不能替代。主副手各拿一块燧石，准星不命中目标时右键，进入打制选择界面。[地物生成][vh-ecology] · [打制材料][vh-knappable] · [右键入口][vh-input]
2. 在 10×10 石片上敲掉多余部分，沿目标轮廓切离后获得部件。用背包 2×2 格把镐头和木棍装在一起。服务端暂扣副手材料，未敲击时取消可以退回，成功敲下第一片后就已消耗。[服务端打制][vh-knap] · [装柄测试][vh-haft]
3. 用原木制板并做工作台，开采岩石取得圆石，围出熔炉。木镐能取得圆石，但不产出区域铁矿的掉落物，燧石镐可以。矿点出现在洞穴地面，粗铁经熔炼得到铁锭，再做铁制工具。[采掘判定][vh-mining] · [生产配方测试][vh-craft] · [区域矿物][vh-settings]
4. 玩家可以搭桥、建屋、插火把、存东西、共享加工设施。此时工具升级能提高效率，现有内容较少要求玩家拿着新工具去特定地点，或完成只有新设施才能做的工作。**最显眼的断点是现成的燧石刀和锄**。两者可打制、装柄、持有，但当前没有专属加工或耕作动作，测试也明确记录了这一边界。[工具测试][vh-haft]

### Veloren 从地牢、世界首领到一副滑翔翼

下面跟踪的是能在源码和资源表中逐项对上的一条路线，掉落具有随机性。这只是获得滑翔翼的其中一条途径。

| 环节 | 游戏中发生的事 | 可核对的落点 |
|---|---|---|
| 找地点 | Adlet 地牢有地图标记，内部布局会生成特殊宝箱 | [地点与地图标记][ve-site]、[Adlet 结构][ve-adlet] |
| 学会工艺 | `DungeonChest1` 对应 Adlet 掉落表，有机会获得滑翔翼配方组。使用后加入角色已知配方 | [宝箱映射][ve-sprite]、[宝箱掉落][ve-chest]、[使用配方组][ve-learn] |
| 产生第二个目标 | 配方组包含 `tephras`。它需要熔火核心，世界首领 Fire Gigas 会在炎热、干燥的陆地上生成，有机会掉落这种材料 | [配方组][ve-gliders]、[首领选址][ve-boss-site]、[首领定义][ve-gigas]、[掉落][ve-core] |
| 回到设施 | 配方需要 6 个熔火核心、32 个发光体（`living_embers`）、18 颗红宝石和工匠锤。锤是工具条件，玩家要在工作台附近制作 | [实际配方][ve-tephras]、[服务端校验][ve-workstation] |
| 改变旅途 | 装备滑翔翼后可以利用高差飞行，世界还有滑翔赛道。Tephras 是可追求的款式之一，没有证据表明它独占一种飞行能力 | [装备与状态切换][ve-glide]、[滑翔赛道等内容][ve-release] |

对 VH 最有价值的一点是**把知识、材料和使用场景分开放**。同一条配方让玩家去两个地方，工作台又把人带回来。换成建造沙盒，奖励可以是照明、灌溉、运输设施或新结构工艺，玩家造出的东西还能留给同伴使用。

## 二、Veloren 实现了哪些玩法

| 领域 | Veloren 本地版本 | VH 的现状与差距 |
|---|---|---|
| 身份与成长 | [创建角色并选择外观和起始装备][ve-char]，有装备栏、背包、技能日记。通用技能含攀爬和游泳，战斗技能分剑、斧、锤、弓、法杖和权杖六类，另有采矿组，各组分别积累经验和点数。[成长][ve-skills] [技能表][ve-skill-data] | 有玩家身份、视角、[自定义外观模型、动作轮盘和持物同步][vh-avatar]。工具分级、耐久和玩家建造承担主要成长，未见角色属性或已学工艺系统。 |
| 移动与探索 | 攀爬、蹬墙跳、游泳、翻滚、滑翔、骑乘，飞艇按航线停靠。大地图、小地图、地点标记、问路与滑翔赛道让移动本身有目标。[动作][ve-states] [交通][ve-air] [地图][ve-map] | [步行、冲刺、跳跃、游泳和水流推动][vh-physics]已接通，也支持切换视角。调试坐标与观察相机不能替代玩家用的路线、标记和返程工具。 |
| 世界与遭遇 | 多种聚落、道路、桥梁、酒馆、工坊、营地、野生动物、洞穴与世界首领。Adlet、矮人矿井、海之礼拜堂、吸血鬼城堡等有不同结构与遭遇。邪教地牢用[传送门连接房间][ve-portal]。部分地点有地图标记，海盗藏身处等留给沿途发现。[地点分类][ve-site] [野生动物][ve-wildlife] | 已有区域侵蚀、河湖、群系过渡、树木、洞穴和矿物丰度差异。未见通用聚落、地牢、野生生物生成和地点战利品系统。[现有地形][vh-regional] |
| 生存与战斗 | 近战、远程、法术和治疗，格挡、闪避、连击、能量、韧性、增益和负面状态。支持倒地救助、篝火设置重生点、普通死亡的装备损耗及[不可复活的硬核角色][ve-death]。[战斗状态][ve-states] [救助与重生][ve-down] [篝火][ve-camp] | 工具损耗、方块硬度、掉落、昼夜和火把已实现。未见权威生命、饥饿、伤害、死亡或救助循环。模型查询的满血和饱食值是占位。[兼容层说明][vh-ysm] |
| 采集与生产 | 采矿、采集、狩猎、烹饪、药剂、纺织、制革、锻造、模块化装备、配方学习、拆解和修理。工具、材料、知识与工位分别校验。[配方清单][ve-recipes] [制作处理][ve-workstation] | 支持有序与无序合成、熔炼、燃料、打制、装柄和容器。缺少材料用途提示、配方发现、地方特产及持续消耗。 |
| NPC 与任务 | 双向对话、问路、短期雇佣、商贩交易、护送和讨伐。当前开发分支还包含传话、取物和递送，任务按目标、报酬和发起者条件生成。[对话][ve-dialogue] [任务生成][ve-offer] | 未见可持续交互的 NPC 或委托系统。先用遗址线索、需求单和设施修复就能验证任务价值。 |
| 宠物、社会与协作 | 可驯服部分动物，宠物有归属并加入队伍。支持组队、分频道聊天、玩家间交易、队友救援和受战斗模式约束的 PvP。部分掉落会[暂时保留给个人或队伍][ve-give-loot]，之后[解除归属][ve-loot-player]。[宠物][ve-pet] [队伍][ve-group] [聊天][ve-chat] [对战][ve-pvp] | 可单人、开放局域网、加入专用服，一起建造、操作箱炉、丢拾物品并看见彼此外观。协议中未见聊天、组队、双方确认交易或共享地图标记。[消息全集][vh-wire] |
| 氛围与休闲 | 天气、昼夜、月相、乐器、舞蹈、节日内容及环境声。NPC 有职业和作息，会对盗窃、伤亡等事件作出反应。[天气][ve-weather] [事件传播][ve-report] [版本记录][ve-changelog] | [昼夜、光照、水面和雾][vh-sky]已有基础，也能播放粒子效果和空间音效。有机会用声音、灯火、轮廓显示地点、工作进度与他人需求。 |

**容易误读的边界**

- [0.18.0 记录][ve-018]已有对话、雇佣、护送、讨伐和飞艇。传话、取物、递送列在本地 [Unreleased][ve-changelog]，在代码里共用 `Courier` 分支。它们尚不足以说明存在完整主线剧情或任意任务编辑器。[任务类型][ve-quest-types]
- Veloren 已实现[商人交易和商品库存][ve-trader]。[世界创建阶段][ve-econ-start]还有人口、存量与贸易模拟，但[经济实现][ve-econ]明确指出许多商品的价格触及同一下限。不能据此推断每个城市都有受玩家长期驱动的独立行情。农田与农民活动也不能直接算作玩家耕种系统。
- 版本记录提到海盗袭镇。当前[海盗行为][ve-pirate]确实会召集成员、前往城镇并返航，到镇后的具体行动仍暂用村民行为。不要以此估算一套攻城、劫掠或城镇重建系统的完成度。
- Veloren 有采矿和资源采集。一般方块的自由拆放要检查建造权限和区域，官方把通用建造及地形持久化定位为特殊用途。VH 把挖放、材料消耗、容器与玩家改造纳入日常玩法，这是应保留的差异。[建造权限判断][ve-build] · [官方建造说明][ve-build-doc]

## 三、在 VH 上验证的开局与联机问题

### 开局材料多数就在身边，提示的触发条件较晚

我用默认内容包、区域地形修订版 5，在 1,024 个不同种子上调用与服务端相同的 [`Generator::spawn_cell`][vh-spawn]，生成真实区块，统计出生点附近的地表方块。检查范围内是否同时有 **两块燧石和一根落枝**，足够玩家选择一种部件并直接装柄。找木头再合成木棍等替代路线未计入。

| 水平半径 | 满足材料条件的出生点 | 累计覆盖 |
|---:|---:|---:|
| 8 格 | 212 / 1,024 | 20.7% |
| 12 格 | 711 / 1,024 | 69.4% |
| 16 格 | 974 / 1,024 | 95.1% |
| 20 格 | 1,015 / 1,024 | 99.1% |
| 32 格 | 1,020 / 1,024 | 99.6% |

所需半径中位数 **10.2 格**，第 95 百分位 **15.6 格**。32 格内没有上述两类材料的 4 例都在冰原或冰川。把这 4 个样本扩大到 512 格后，种子 `-1686969207`、`-1982822257`、`-641287390`、`1502669996` 分别需要约 40、54、133、188 格。最后一例出生坐标为 `(-144, 476, 48)`。冰原和冰川都使用 `Scatter::Bare`，地表散布在投放起步材料前就会退出。出生点评分考虑了高差、水、林地和群系，未直接核对材料。[散布顺序][vh-ecology] · [群系配置][vh-profile] · [出生评分][vh-score]

**常见开局先解决“怎么做”。** 当前[打制提示][vh-hint]要等双手已就位且准星指向空处才显示。可以让第一次拾取燧石提示“再找一块燧石”，凑齐后提示分到副手，再提示对空右键。完成部件后高亮装柄所缺的木棍。达到目标后停止提示，保留可回看的工艺记录。[Veloren 的情境教程][ve-tutorial]就是按已完成动作和游戏结果选择下一条提示。仍需真人首玩测试验证提示是否有效。

**特殊开局单独解决“去哪里找”。** 给评分靠前的少数候选点加一次有界材料检查，优先选择靠近非裸露生境的安全点。若整片高地都不满足，保留安全出生优先级，提供走向最近可采集地带的线索。先用这四个种子做回归，避免为了改善少数出生点而提高所有群系的掉落密度。

> [逐种子原始记录][spawns]中距离列是水平欧氏距离的平方，单位为格²。取第二近燧石与最近落枝两者的较大值，开平方得到所需半径。样本序号 `i = 0…1023`，种子为 `20261128 + 2654435761 × i` 对 2³² 取模后按有符号 32 位解释。逐点读取 `ground + 1` 的最终方块，先查 32 格，只对没有凑齐的样本扩大范围。统计只涵盖生成时的空间分布，未计入高差、遮挡、路程和玩家认知。672 个出生点为平原，比例不能外推到全世界任意地点。

### 内容包看似兼容，配方可能不同

在临时目录独立复制两份默认内容包，每次只变一项。用 [`ContentRules`][vh-rules] 重新装载，按[正式客户端][vh-handshake]构造指纹，用本地传输向加载原包的内置服务端发送 `Hello`。下表是实际观察。

| 单项改动 | 两端解析结果 | 握手结果 |
|---|---|---|
| 把 `recipe/planks.json` 的产量从 4 改为 3 | 同一根原木分别匹配 4 块和 3 块木板 | 指纹相同，收到 `Welcome` |
| 只把 `knapping/flint_axe_head.json` 改名为 `zz_flint_axe_head.json` | 索引 0 在原包是燧石斧头，在副本是燧石锄头 | 指纹相同，收到 `Welcome` |

原因能沿三处代码对应起来。[`ContentDigest::from_registry`][vh-digest]哈希有序方块状态名和排序后的物品名。[配方装载][vh-recipe-load]按资源 ID 顺序生成向量。[`ChooseKnappingRecipe`][vh-index-wire]传递索引，服务端用自己的向量解释。因而材料种类完全相同的两个包仍可能解释出不同结果。这里只验证了内容解析和连接准入，实际结算仍归服务端，没有证明物品增发。

**建议在扩充奖励前处理。** 保留现有协议字段及类型，另增玩法规则摘要或新版本的握手能力。对双方共同解释的配方 ID、图样、输入、产量、工具与标签规则按固定顺序编码，视觉资源分开处理。新增能力必须明确协商，不能假定 postcard 的旧解码器会自动忽略新字段。存档和配方解锁保存稳定的资源 ID，短索引只在确认映射一致的会话中使用。验收时两种变更都应明确报告差异，单改翻译不应使玩家无法联机。

## 四、八个值得借鉴的架构决策

### 1. 把地点规划和逐块生成分开

Veloren 在 [`World::generate`][ve-generate] 中先求地貌，再由 [`Civs`][ve-civs] 安排聚落、路线和地点，之后才按需生成区块。`Site` 下有地块、道路和建筑等 `Plot`，同一地点可供地图、场景和 NPC 查询。[生成单个区块][ve-world-slice]时输出地形和 [`ChunkSupplement`][ve-supplement]，后者描述实体生成请求和资源容量，再由[服务端][ve-terrain]消费。生成工作线程不直接决定持久实体的生命周期。

另一个值得借鉴的细节是让小改动只影响局部。[子生成器单独取随机种子][ve-reseed]，室内多放一件装饰不会额外消耗上层生成器的随机数。建筑通过形状与[填充规则][ve-fill]描述，[`Painter::spawn`][ve-painter]只接纳当前绘制范围内的实体。VH 已有[按坐标分通道取样][vh-channels]，可以为选址、结构、装饰和掉落各设独立通道。只改屋顶样式时，地点身份、宝箱位置和领取记录都应该保持稳定。

VH 已经[借鉴过地貌、气候与生态分层][vh-regional]。下一层应是**可局部求解的地点规划**。Veloren 使用[有限地图][ve-faq]，VH 允许从任意区域开始计算。建议把[跨界树木][vh-tree]的处理方式扩展到建筑。

- 按世界种子、地点类型、规划版本和候选格生成稳定的地点身份与范围。用坡度、水位、群系和最近同类地点距离筛选。跨边界冲突采用有界邻域和固定排序裁决，不能让先加载的区块获胜。
- 规划只依赖地表和邻近候选，不能从生成当前区块递归请求邻区块。每个切片只写自己范围内的结构方块，[区块切片][vh-tile]要把建筑高度计入整层跳过逻辑。
- 让地图标记、远景轮廓和奖励点共享地点身份。原有生成接口保留，新查询可返回地点和生成请求。服务端在区块被接纳时登记，已修改区块从存档恢复时也能恢复地点状态。[生成与存档分支][vh-generate]

### 2. 把世界配方、玩家知识和制作判定分开

Veloren 的 [配方总表][ve-recipes] 定义材料、产物和工位，角色的 [`RecipeBook`][ve-book] 保存学过的配方组并建立查询集合。服务端按人物已知配方、工位类型和距离核验制作。测试双向检查了配方组引用、配方是否归入某组，以及掉落表和技能依赖的有效性。[配方测试][ve-book-tests] · [掉落测试][ve-loot-tests] · [技能测试][ve-skill-test]

| 统计对象 | VH | Veloren |
|---|---|---|
| 通用生产 | 26 条，其中有序合成 14、无序合成 6、熔炼 6 | 主配方表 326 个不同键，涵盖徒手和 8 类工位 |
| 专门机制 | 另有 5 张打制图样 | 另有 252 条部件配方记录，共用 12 个知识键 |
| 如何获得 | 图样按双手材料匹配，合成按格子匹配 | 36 份配方组资源，包含默认组。宝箱和[商人][ve-sellable]分别提供部分进阶配方 |

统计按当前包内的 JSON 类型、RON 顶层键及部件记录计数。部件的材料变体不能当作独立玩法，归入配方组也不能证明玩家一定能拿到它。[VH 配方][vh-recipe-dir] · [打制][vh-knap-dir] · [Veloren 部件表][ve-components] · [配方组][ve-groups]

**为什么要验证配方可达性？** VH 的 26 条记录里有[煤矿石熔煤][vh-coal-furnace]和[铁矿石熔铁锭][vh-iron-furnace]。我用默认注册表遍历了 491 个方块状态的[实际掉落][vh-real-drop]，又查了全部 26 条配方和 5 张打制图样的产物，没有一种会给玩家这两个配方所需的原矿方块物品。区域矿点直接掉煤或粗铁，[粗铁熔铁锭][vh-real-iron]的途径有效。[圆石配木棍的三种旧工具配方][vh-legacy-tools]也已被燧石装柄取代。制作手册应优先展示正常采集可达的途径，其他包或旧存档保留的配方单独标识。

Veloren 的[制作界面][ve-craft-ui]把当前可制作、材料已齐和其他配方分开排序，玩家能选择是否显示未学会的配方。这个做法能让玩家分清缺的是材料、工位还是知识。

VH 的 [`RecipeBook::craft`][vh-book] 返回首个匹配结果。建议保留现有匹配和接口，旁边增加资源 ID 索引及“这个材料能做什么”的反查。基础生存配方默认可用，奖励只解锁可选工艺。先实现已发现配方提示，再决定哪些工艺确实需要硬性解锁。测试从出生资源、采集门槛、工位、燃料和掉落来源反推可达性，尤其要防止唯一工具的材料只能用该工具采到。

### 3. 区分动作请求、权威结算和表现反馈

Veloren 以 [`CharacterState`][ve-states] 表示动作，通过 [`JoinData → StateUpdate`][ve-behavior] 执行规则，把需要服务端处理的事件与本地事件分开。[`Outcome`][ve-outcome] 表示已经发生的结果，界面、音效和教程可以分别响应。其价值在于多个消费者不必各自重复判定动作成功与否。

VH 的 [`MiningSession`][vh-actions] 已有开始、耗时、工具校验和完成，[打制][vh-knap]已有材料预留、取消和产出。新增加工行为应由所属规则类型持有上下文，服务端统一决定能否开始、何时扣料、怎样取消及结果去向。动画、进度条和提示只消费确认结果。避免为每个操作新增一套客户端和服务端各自推进的计时器，也不必先做覆盖全游戏的巨大角色枚举。

### 4. 让近处实体与远处记录承担不同的工作

Veloren 的 RTsim 维护部分持久角色、地点、职业、关系、任务和报告。玩家附近加载区块时，相关角色[成为 ECS 实体][ve-load]，卸载后[回到简化模拟][ve-unload]。当前实现中，符合条件的已加载 NPC 每个模拟 tick 执行 AI，简化状态的 NPC 按种子错峰，每 10 个 tick 执行一次[这一层决策][ve-ai]。这不意味着所有动物或全部系统都按这个频率更新。

VH 有一个更小的现成例子，[`DormantDrops`][vh-dormant] 在区块离开时寄存掉落物，[熔炉][vh-tick]只在已加载区块推进。第一版动物可以卸载时休眠，作物与生产过程可按设计用已流逝的世界时间补算。等出现长途商旅或跨区委托，再增加低频行程和事件。先保证同一个持久对象不会同时由记录和实体各推进一次，避免直接在无界地图上遍历所有历史地点。

### 5. 复用地形订阅思路，独立控制活动实体的可见性

Veloren 通过 [`RegionMap`][ve-region] 记录区域进出，客户端按实体视距[订阅区域][ve-sub]，服务端按区域构造[实体与组件变化][ve-sync]。VH 地形已有[订阅编号][vh-terrain-sub]、分片、修订及重同步，掉落物也有[可见性过滤][vh-drop-interest]。但[玩家位置快照][vh-roster]仍面向所有适用连接，[掉落可见性核对][vh-drops]逐连接遍历活跃掉落。小规模下这种实现简单有效，不能由此推出已有性能问题。

引入成群动物前，可先利用已有的 [`DropIndex` 空间分桶][vh-index]做候选筛选。玩家名册和队伍关系保留全局可见性，精确姿态与附近交互只传给相关连接，进入时发完整状态，离开时清理。用同一批实体分别测玩家集中与分散两种情形，观察每客户端候选数、字节量、服务器每轮耗时和漏删情况。

### 6. 让交易与委托只有一个可结算的状态

[交易状态][ve-trade]从修改报价到复核再到完成。确认消息带有阶段，旧阶段的确认不能推进新阶段。[服务器提交过程][ve-commit-trade]会计算物品和剩余容量。任务也有明确身份、相关人物、仲裁者和结果，[`Quest::resolve`][ve-resolve]限制谁能结算并且只让第一次成功。后者解决内存中的重复处理，跨重启的一致性仍需持久化保证。

**看一份商人护送委托如何运行。** [空闲商人][ve-offer]从距当前位置 1,000 到不足 5,000 个世界单位的其他地点中选目的地，按距离计算报酬和时限。[商人先检查能否付款][ve-escrow]，玩家答应后才尝试从商人背包扣除并预留金币。成功后写入委托，给玩家地图标记。途中[商人跟随玩家][ve-escort-end]，掉队时可能喊话。抵达后靠近玩家，通过对话结算报酬。[超过时限][ve-quest-timeout]走失败分支。对 VH 来说，先确定谁能发起、资源从哪里扣、什么算完成、失败后怎么处理，能直接降低多人共同交付的复杂度。

VH 的[箱子代次][vh-block-storage]已能让旧窗口失效。遗址宝箱、订单和共建工程应再加稳定的世界记录，区分“由谁领取”和“世界是否已完成”。消耗、解锁和领取记录进入同一保存批次。不要把一次网络会话的实体 ID、窗口代次或坐标单独当作永久奖励身份。首版可以只给每座遗址一次公共奖励，避免引入新货币和市场系统。

### 7. 按状态寿命做存档，给版本变化留出空间

Veloren 对[角色与物品][ve-persist]使用 SQLite 和迁移，对 [RTsim][ve-rt-save] 状态[单独保存][ve-sim-saving]，并为[地形覆盖数据][ve-versions]保留多个历史读取器。RTsim 自身也有版本不兼容时重建的路径，不能假设一切变更都能无损升级。

VH 已有玩家、实体、修改区块的[一致性检查点][vh-checkpoint]，物品按名字保存。[`Level::read`][vh-level]对存档格式和地形修订严格验版。近期更重要的是给新增的知识、遗址状态和工艺内容各自设置默认值与转换策略。新增遗址时要明确老世界是否启用，保留已有建筑，不能因为一次装饰更新就重置领取状态。先覆盖重启、旧档缺字段、内容改名和检查点发布中断，再依据数据量决定是否需要数据库。

### 8. 保留已有的客户端、服务端边界，给后台任务分预算

Veloren 的 [`client`][ve-client] 提供与图形界面分开的客户端逻辑，Voxygen 在[单人模式][ve-single]也运行服务器。共用规则放在 `common` 及其子包，服务端通过 [`SlowJobPool`][ve-slow] 为地形、序列化、天气等[分别设置并发上限][ve-limits]。[官方架构说明][ve-architecture]

VH 已有类似的 [`ServerConfig::into_app`][vh-server]、[本地连接][vh-integrated]、独立 QUIC、[64 Hz 移动物理][vh-physics]、[20 Hz 输入上送][vh-clock]和[客户端预测回放][vh-predict]。现有[流式加载预算][vh-budget]会根据上一轮时间调整工作量，[诊断计数][vh-queues]能区分等待与执行中的生成、网格任务。建议保留 Bevy、WESL 和现有网络层。新增地点规划、导航与远景前，先分开记录各队列的等待、运行、取消和过期结果，保证玩家脚下区块优先。

**远处能看见什么，决定了玩家能否自己找到目标。** Veloren 用[地表颜色、高程与地平线数据][ve-lod-terrain]生成远景，客户端[按区域请求远景物件][ve-lod-zone]，再把房屋和树木等[按类批量绘制][ve-lod]。VH 可以先在现有视距内验证轮廓与灯火。确实需要更远视距时，按区域返回低精度地形和地点轮廓，复用选址结果。玩家拆了塔楼以后，远景也要随编辑失效，避免远处看见一座近处不存在的楼。

## 五、建议先交付什么

### 用“修复山口驿站”验证一趟旅程

以下是针对 VH 的设计建议。目标是让一名玩家有理由离开住所、带回资源，另一名玩家也能从这趟出行受益。

1. **出发。** 用上述分步提示带玩家完成第一把燧石镐。让山脊上的残墙、路标或断续灯柱从远处可见。首版只选一种适宜地形，保留可手动记录的返程方向。
2. **到达。** 通过已有挖掘、放置、照明和搭桥能力进入断道下的旧工坊。自由拆墙、改路同样算解法。玩家真正需要做的是寻找遗留工艺和材料，任务不依赖某一扇门保持原样。
3. **带回工艺。** 在工坊发现路灯工艺，回家用木材、铁锭和[熔砂制得的玻璃][vh-glass]制作。第一版复用[发光强度为 15 的灯方块][vh-lamp]。`lamp` 已在[快捷栏配置][vh-hotbar]中，能[注册为可放置物品][vh-block-items]，但[默认配方目录][vh-recipe-dir]没有对应配方。新配方可以让玩家把这种灯嵌进桥面或路标，标出渡口与岔路。
4. **留下改变。** 玩家带材料修好驿站照明，让路标指向安全的返程方向。同伴加入时看到同一状态。工艺可以是该世界全员可用的发现，工坊宝箱里的实物只生成一次。这样单人和多人共用目标，也不会因为首位玩家拿走唯一图纸而让后来者卡住。

**怎样判断奖励值得专程去拿？** [现有火把][vh-torch]的发光强度已经是 14，灯只高 1 级。待验证的价值在于可辨识的公共路线。先在同一片地形上比较普通火把和修复后的路标，让没去过的同伴在夜间尝试独自返程。观察走错岔路的次数、是否需要队友口头指路，以及首位玩家会不会主动标出第二条路。如果火把一样好用，就保留修路和共建，把灯当装饰，另找更有价值的探索奖励。

| 顺序 | 用现有模块实现的最小范围 | 完成标准 |
|---|---|---|
| P0　接通已有工艺 | `voxel-player` 的拾取、双手、打制和配方提示。`voxel-assets` 保留配方身份，`voxel-protocol` 协商玩法规则 | 记录无攻略首玩者在哪一步停住，验证他们能否独立完成装柄。已学会操作的玩家不重复看到提示。冰雪样本有明确出路。两组不一致内容包能准确报错 |
| P1　单座遗址与共享奖励 | `voxel-worldgen` 规划并裁剪，`voxel-world` 管地点、箱子和编辑，`voxel-server` 统一结算，客户端显示标记与设施状态 | 正反顺序及并发生成布局相同。两人同时打开、先拆后开、背包已满、掉线重连和重启都不重复发放。玩家改造优先保留 |
| P2　给第二次旅程增加变化 | 先加一种与现有地貌相关的挑战，例如高处坠落风险与同伴救助，或一种可观察、会逃离并留下材料的动物。按实际选择补动作状态及实体订阅 | 单人和联机结果一致。远处实体不会重复出现或持续消耗近场预算。玩家能通过准备工具、改造地形或协作改变结果 |
| P3　地点足够多之后 | 两个有互补物产的聚落、一条路线、一位商人、一类送货委托，最后才考虑远距离模拟 | 玩家离开后委托仍能恢复。NPC 重载后保持身份，交付最多结算一次。记录玩家重复往返的实际动机 |

首版还要处理一个容易遗漏的条件。[当前箱子][vh-block-storage]按位置惰性分配储物空间，[移除箱子时][vh-spill]会结算已有内容。若遗址直接在每次打开空箱时抽取奖励，拿空或原地重建就会重复生成。应将“是否首次生成”与“当前是否为空”分别记录，并规定**未开箱先拆除**的行为。例如原地只结算一次实物，把工艺发现挂在地点交互上，再建普通箱子不会重新触发。

**暂缓的工作**　全图文明预计算、复杂城镇价格联动、多套技能树和通用插件平台都无法单独回答“为什么要去下一座山”。如果项目明确转向战斗驱动的动作 RPG，优先级应随之调整，先验证一种敌人、生命与救助、一次掉落和一次可感知的装备提升，再扩展技能树。

## 六、证据与复核范围

**版本与取证。** 对照两个本地工作区的已提交代码、默认资源、执行入口和测试，未修改游戏代码或素材。VH 的代码链接从本仓库定位，Veloren 链接固定到本地同一提交，在相邻目录 `veloren` 中查链接的仓库内路径也可复核。官方手册仅补充定位和特殊模式的适用范围。

| 范围 | 已执行与结果 | 不能据此判断 |
|---|---|---|
| VH | 对 `voxel-game`、`voxel-inventory`、`voxel-protocol`、`voxel-server`、`voxel-world`、`voxel-worldgen` 运行无窗口库及测试目标，另跑内容包测试。重点核实的客户端联机 26 项、服务端联机 30 项、内容包 26 项均通过。[双客户端][vh-game-tests] [权威交互][vh-server-tests] [崩溃恢复][vh-crash-tests] [内容包][vh-pack-tests] | 默认忽略的 Release 压力负载未作为性能证据。测试数量与游戏成熟度没有直接对应关系 |
| Veloren | 选取 85 个不同的无窗口测试，全部通过。覆盖 common 62 项、世界生成 15 项、服务端交易 7 项以及 RTsim 的概率函数 1 项。[实体资源][ve-entity-tests] [地点约束][ve-site-tests] [交易边界][ve-trade-tests] | 没有在图形端通关或长时间运行完整世界。RTsim 的角色行为、任务与调度主要依据代码路径 |
| 额外实验 | 两次内容包差异实验分别检查实际解析结果和内置服接入。出生点取样和矿物掉落核对使用本地编译的真实生成器与默认注册表，未读取玩家存档 | 不能推断公网吞吐、首玩耗时、留存或主观手感 |

Veloren 本地的 Git LFS 资源是指针。为运行上述无窗口测试，仅从对应提交取回 480 字节的 [`canary.canary`][ve-canary-file]，按 LFS 指针中的 SHA-256 校验，在临时资源目录挂接本地 RON 文件。没有替换原仓库文件，也没有把大体积模型、地图和音频下载到工作区。[资源装载检查][ve-canary]

**建议的源码阅读顺序**

| 想实现的内容 | 先看 Veloren | 再看 VH |
|---|---|---|
| 让地图上出现一处可持续交互的地点 | [地点规划][ve-civs] → [方块与附加信息][ve-world-slice] → [实体生成][ve-terrain] | [树木跨界][vh-tree] → [区块接纳][vh-generate] → [世界状态保存][vh-save-entities] |
| 让配方成为探索奖励 | [掉落描述][ve-loot] → [配方组][ve-book] → [工位校验][ve-workstation] | [内容装配][vh-rules] → [打制次序][vh-recipe-load] → [握手][vh-session] |
| 让多人获得一致结果 | [交易阶段][ve-trade] → [任务只结算一次][ve-resolve] → [区域同步][ve-sync] | [玩家结算][vh-knap] → [存档发布][vh-save-server] → [订阅接收][vh-terrain-sub] |

[spawns]: spawn-resources.csv
[ve-018]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/CHANGELOG.md#L89
[ve-adlet]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/site/plot/adlet.rs#L1904
[ve-ai]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/rule/npc_ai/mod.rs#L93
[ve-air]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/data/airship.rs#L118
[ve-architecture]: https://book.veloren.net/contributors/developers/codebase-structure.html
[ve-behavior]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/systems/src/character_behavior.rs#L63
[ve-book]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/comp/inventory/recipe_book.rs#L51
[ve-book-tests]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/comp/inventory/recipe_book.rs#L125
[ve-boss-site]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/rule/architect.rs#L525
[ve-build]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/sys/msg/in_game.rs#L161
[ve-build-doc]: https://book.veloren.net/players/building.html
[ve-camp]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/sys/waypoint.rs#L69
[ve-canary]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/assets/src/fs.rs#L27
[ve-canary-file]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/canary.canary
[ve-changelog]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/CHANGELOG.md#L13
[ve-char]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/menu/char_selection/ui.rs#L60
[ve-chat]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/comp/chat.rs#L13
[ve-chest]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/loot_tables/dungeon/adlet/chest.ron#L25
[ve-civs]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/civ/mod.rs#L230
[ve-client]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/client/src/lib.rs#L2251
[ve-commit-trade]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/events/trade.rs#L222
[ve-components]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/component_recipe_book.ron
[ve-core]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/loot_tables/world/world_bosses/gigas_fire/boss.ron#L4
[ve-craft-ui]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/hud/crafting.rs#L667
[ve-death]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/events/entity_manipulation.rs#L1541
[ve-dialogue]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/rule/npc_ai/dialogue.rs#L25
[ve-down]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/events/entity_manipulation.rs#L361
[ve-econ]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/site/economy/mod.rs#L146
[ve-econ-start]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/site/economy/context.rs#L173
[ve-entity-tests]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/generation.rs#L836
[ve-escort-end]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/rule/npc_ai/quest.rs#L495
[ve-escrow]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/rule/npc_ai/quest.rs#L16
[ve-faq]: https://book.veloren.net/players/faq.html
[ve-fill]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/site/generation.rs#L236
[ve-generate]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/lib.rs#L133
[ve-gigas]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/entity/world/world_bosses/gigas_fire.ron#L6
[ve-give-loot]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/events/entity_manipulation.rs#L1261
[ve-glide]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/states/glide_wield.rs#L79
[ve-gliders]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/items/recipes/gliders.ron#L15
[ve-group]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/comp/group.rs#L90
[ve-groups]: https://gitlab.com/veloren/veloren/-/tree/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/items/recipes
[ve-learn]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/events/inventory_manip.rs#L668
[ve-limits]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/lib.rs#L423
[ve-load]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/rtsim/tick.rs#L654
[ve-lod]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/scene/lod.rs#L162
[ve-lod-terrain]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/scene/lod.rs#L56
[ve-lod-zone]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/client/src/lib.rs#L2541
[ve-loot]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/lottery.rs#L215
[ve-loot-player]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/sys/loot.rs#L24
[ve-loot-tests]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/lottery.rs#L520
[ve-map]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/hud/map.rs#L119
[ve-offer]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/rule/npc_ai/quest.rs#L171
[ve-outcome]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/outcome.rs#L25
[ve-painter]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/site/generation.rs#L1498
[ve-persist]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/persistence/mod.rs#L166
[ve-pet]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/pet.rs#L19
[ve-pirate]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/rule/npc_ai/mod.rs#L490
[ve-portal]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/site/plot/cultist.rs#L609
[ve-pvp]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/comp/player.rs#L27
[ve-quest-timeout]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/rule/npc_ai/quest.rs#L459
[ve-quest-types]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/data/quest.rs#L324
[ve-recipes]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/recipe_book_manifest.ron
[ve-region]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/region.rs#L74
[ve-release]: https://veloren.net/blog/release-0-17/
[ve-report]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/rule/report.rs#L19
[ve-reseed]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/site/mod.rs#L47
[ve-resolve]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/rtsim/src/data/quest.rs#L228
[ve-rt-save]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/rtsim/mod.rs#L41
[ve-sellable]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/trading/sellable_recipe.ron#L8
[ve-sim-saving]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/rtsim/mod.rs#L310
[ve-single]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/singleplayer/mod.rs#L143
[ve-site]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/site/mod.rs#L135
[ve-site-tests]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/civ/mod.rs#L1970
[ve-skill-data]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/skill_trees/skills_skill-groups_manifest.ron#L1
[ve-skill-test]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/comp/skillset/test.rs#L8
[ve-skills]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/comp/skillset/mod.rs#L138
[ve-slow]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/slowjob.rs#L10
[ve-sprite]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/terrain/sprite/mod.rs#L1058
[ve-states]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/comp/character_state.rs#L105
[ve-sub]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/sys/subscription.rs#L63
[ve-supplement]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/generation.rs#L601
[ve-sync]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/sys/entity_sync.rs#L162
[ve-tephras]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/common/recipe_book_manifest.ron#L569
[ve-terrain]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/sys/terrain.rs#L138
[ve-trade]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/trade.rs#L19
[ve-trade-tests]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/events/trade.rs#L537
[ve-trader]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/rtsim/tick.rs#L40
[ve-tutorial]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/hud/tutorial.rs#L346
[ve-unload]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/rtsim/mod.rs#L246
[ve-versions]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/terrain_persistence.rs#L360
[ve-weather]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/weather/mod.rs#L10
[ve-wildlife]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/layer/wildlife.rs#L551
[ve-workstation]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/events/inventory_manip.rs#L920
[ve-world-slice]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/lib.rs#L508
[vh-actions]: ../../../crates/voxel-server/src/actions.rs#L42
[vh-avatar]: ../../../crates/voxel-avatar/src/lib.rs
[vh-biomes]: ../../../crates/voxel-worldgen/tests/biomes.rs#L19
[vh-block-items]: ../../../crates/voxel-assets/src/items.rs#L162
[vh-block-storage]: ../../../crates/voxel-world/src/block_entity.rs#L19
[vh-book]: ../../../crates/voxel-inventory/src/recipe.rs#L390
[vh-branch]: ../../../assets/content/data/horizon/block/fallen_branch.json#L3
[vh-budget]: ../../../crates/voxel-world/src/planner/budget.rs#L28
[vh-channels]: ../../../crates/voxel-worldgen/src/regional/field.rs#L30
[vh-checkpoint]: ../../../crates/voxel-world/src/save/checkpoint.rs#L152
[vh-clock]: ../../../crates/voxel-game/src/net/session/outbound.rs#L11
[vh-coal-furnace]: ../../../assets/content/data/horizon/recipe/coal_from_smelting_coal_ore.json#L3
[vh-craft]: ../../../crates/voxel-assets/tests/load_content.rs#L931
[vh-crash-tests]: ../../../crates/voxel-server/tests/multiplayer/authority.rs#L1246
[vh-digest]: ../../../crates/voxel-protocol/src/lib.rs#L49
[vh-dormant]: ../../../crates/voxel-world/src/drops/streaming.rs#L11
[vh-drop-interest]: ../../../crates/voxel-server/src/chunks/interest.rs#L17
[vh-drops]: ../../../crates/voxel-server/src/drops.rs#L140
[vh-ecology]: ../../../crates/voxel-worldgen/src/regional/ecology.rs#L29
[vh-game-tests]: ../../../crates/voxel-game/tests/multiplayer/acceptance.rs#L334
[vh-generate]: ../../../crates/voxel-world/src/generate.rs#L217
[vh-glass]: ../../../assets/content/data/horizon/recipe/glass.json#L1
[vh-haft]: ../../../crates/voxel-assets/tests/load_content.rs#L882
[vh-handshake]: ../../../crates/voxel-game/src/net/mod.rs#L267
[vh-hint]: ../../../crates/voxel-player/src/knapping/hud.rs#L174
[vh-hotbar]: ../../../assets/content/data/horizon/hotbar.json#L5
[vh-index]: ../../../crates/voxel-world/src/drops/index.rs#L56
[vh-index-wire]: ../../../crates/voxel-protocol/src/messages.rs#L121
[vh-input]: ../../../crates/voxel-player/src/interaction/mod.rs#L189
[vh-integrated]: ../../../crates/voxel-game/src/net/mod.rs#L231
[vh-iron-furnace]: ../../../assets/content/data/horizon/recipe/iron_ingot_from_smelting_iron_ore.json#L3
[vh-knap]: ../../../crates/voxel-server/src/knapping.rs#L86
[vh-knap-dir]: ../../../assets/content/data/horizon/knapping
[vh-knappable]: ../../../assets/content/data/horizon/tags/item/knappable.json
[vh-lamp]: ../../../assets/content/data/horizon/block/lamp.json#L1
[vh-legacy-tools]: ../../../crates/voxel-assets/tests/load_content.rs#L956
[vh-level]: ../../../crates/voxel-world/src/save/level.rs#L70
[vh-mining]: ../../../crates/voxel-assets/src/items.rs#L94
[vh-pack-tests]: ../../../crates/voxel-assets/tests/load_content.rs#L1
[vh-physics]: ../../../crates/voxel-physics/src/player.rs#L7
[vh-predict]: ../../../crates/voxel-game/src/net/prediction.rs#L21
[vh-profile]: ../../../crates/voxel-worldgen/src/regional/profile.rs#L206
[vh-queues]: ../../../crates/voxel-scene/src/stats.rs#L13
[vh-real-drop]: ../../../crates/voxel-assets/src/items.rs#L383
[vh-real-iron]: ../../../assets/content/data/horizon/recipe/iron_ingot_from_smelting_raw_iron.json#L3
[vh-recipe-dir]: ../../../assets/content/data/horizon/recipe
[vh-recipe-load]: ../../../crates/voxel-assets/src/recipes.rs#L165
[vh-regional]: ../../../docs/regional-terrain.md
[vh-roster]: ../../../crates/voxel-server/src/sessions/broadcast.rs#L53
[vh-rules]: ../../../crates/voxel-assets/src/content.rs#L175
[vh-save-entities]: ../../../crates/voxel-world/src/save/entities.rs#L20
[vh-save-server]: ../../../crates/voxel-server/src/save.rs#L128
[vh-score]: ../../../crates/voxel-world/src/spawn.rs#L180
[vh-server]: ../../../crates/voxel-server/src/lib.rs#L86
[vh-server-tests]: ../../../crates/voxel-server/tests/multiplayer/authority.rs#L578
[vh-session]: ../../../crates/voxel-server/src/sessions/lifecycle.rs#L17
[vh-settings]: ../../../assets/content/data/horizon/worldgen/settings.json#L16
[vh-sky]: ../../../crates/voxel-scene/src/lib.rs
[vh-spawn]: ../../../crates/voxel-world/src/spawn.rs#L12
[vh-spill]: ../../../crates/voxel-world/src/edit/mod.rs#L613
[vh-terrain-sub]: ../../../crates/voxel-game/src/net/session/terrain/subscriptions.rs#L30
[vh-tick]: ../../../crates/voxel-world/src/tick.rs#L1
[vh-tile]: ../../../crates/voxel-worldgen/src/regional/column.rs#L120
[vh-torch]: ../../../assets/content/data/horizon/block/torch.json#L1
[vh-tree]: ../../../crates/voxel-worldgen/src/regional/trees.rs#L31
[vh-wire]: ../../../crates/voxel-protocol/src/messages.rs#L68
[vh-ysm]: ../../../crates/voxel-ysm/src/molang/builtin.rs#L83
