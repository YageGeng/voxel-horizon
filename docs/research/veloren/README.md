# 从 Veloren 看 Voxel Horizon 的下一步

> 第一至六节保留重构前的玩法对照。其中的打制流程、旧版地形、时钟和握手只描述 `95bda10`，已删除的路径可在该提交查阅。当前玩法和兼容性见[区域地形与运行说明](../../regional-terrain.md)。
>
> **画面对照**于 2026 年 12 月 14 日更新到 VH `af17dfaf`（地形修订 9），Veloren 仍为 `e9bd5eb5be`。

**建议先做一处值得往返的遗址，让玩家把探索所得变成自己建造的设施。** Voxel Horizon 已经能让玩家改变并保存世界。Veloren 最值得学的是怎样给这些改变一个理由，让玩家知道去哪里、带什么、回来能做什么，以及下次为什么还想出发。

玩法对照以 2026 年 12 月 13 日的两个本地快照为准。Voxel Horizon 为 `95bda10`，Veloren 为 `e9bd5eb5be`。下文将 Voxel Horizon 简称为 VH。下文建议假设 VH 继续主打可编辑世界、手工制作和多人共建。文中“已实现”指在该版本找到相应玩法入口和执行逻辑。单独的模型、翻译、设计稿和枚举不作为完成依据。

- **已经有优势**　挖掘、放置、方块连接、打制、共享容器、熔炉、流体与存档可以一起工作。单人和联机复用权威服务端，已有条件开发多人生产玩法。
- **最影响下一轮游玩的差距**　VH 有 [24 种群系][vh-biomes]，洞穴中也有煤和铁。玩家还需要能辨认的目的地、沿途提示和回家后仍有用的独特奖励。Veloren 把这些接到了角色、NPC、装备、地图和队伍上。
- **影响后续开发的差距**　新增内容需要稳定的配方身份、可验证的取得途径、跨区块的地点记录，以及清楚区分永久状态与临时实体的办法。前两项已经可以在小规模内容上验证。

## 画面对照 · 地形、水、光影与植被

**如果下一步只改画面，我会先改落水。** VH 的水帘已经从湖口连到下面的河。现在最抢眼的是一排三角亮斑和水下的台阶，水砸进潭里的地方反而不显眼。
远景上，VH 已经能画出对岸的林线和山脊。更费工的一步，是让玩家在山脊上盖的房子也能从远处认出来。

**这些图能说明什么。** 下面内嵌的都是 VH 实机截图。九张来自 [`landscapes`][vh-landscapes] 的自然地形，最后一张是 [`gallery`][vh-gallery] 单独摆的样架。
[临时世界的种子][vh-photo]为 `20261128`，选[高画质][vh-preset]，窗口输出 1920 × 1080，内部渲染比例 75%，这里缩至 1280 × 720。机位和复拍方法见本节末尾。

Veloren 本地的[远景房屋模型][ve-house-lfs]等资源仍是 Git LFS 指针。这次只读固定提交的源码，未构建或运行 Veloren。
外链是官方开发日志收录的社区画面，适合看山形、倒影和灯火。拍摄版本、机位和画质各异，不能据此比较帧率，或认定这次的代码会画出一模一样的图。风摆、水流和天气更新另查执行代码。

### 地形 · 隔着一条山谷能看见什么

![VH 分水岭，前景树冠有细密枝叶，中景数条水道从雪线下穿过疏林](images/divide.jpg)

*VH，分水岭。看画面下沿的树梢，再看水道两旁的树。近处能分出叶簇，坡上的树已经收成几种深浅不同的尖顶。雪线和山脊一直留到雾里。*

![VH 红岩台地，赤红、赭黄和浅色岩层绕过突出的崖角](images/mesa.jpg)

*VH，红岩台地。浅色细带绕过崖角仍然连贯。这里按[世界高度选岩层][vh-strata]，同一条色带能横穿几个起伏的坡面。*

**Veloren 先算整张地图。** 生成新地貌时，按[水流侵蚀和泥沙输运][ve-erode]改变高程，再算[坡面扩散][ve-diffusion]。在有限地图上求出[洼地出口、汇水量与河网][ve-drainage]后，用[流量和坡度][ve-river-size]估算河道断面和流速。
细化到一列方块时，先找[河道曲线上离它最近的点][ve-spline]，再看当地的河宽，决定这一列离岸边还有多远。

远景分地形和物件两层。[地表色、高程和地平线数据][ve-lod-terrain]供低精度地形网格（LOD）取样，网格以视点为中心[向地平线逐渐拉开][ve-splay]，远山还能[遮住阳光][ve-ridge]。
[树和建筑][ve-landmarks]则由世界生成结果提供位置和外形类别。客户端[按区域请求][ve-lod-zone]，把同类的房屋、树和飞艇码头[合批绘制][ve-lod]。远山前的屋顶可以比整座城先出现。

**VH 从任意一片区域起算。** 每片 512 格见方，[粗、细两层][vh-erosion]分别隔 128 和 16 格取样。粗层约束大河与湖盆，细层再刻出支流，给[陡弯和湖口留岸][vh-banks]。
[每边向外多算几圈][vh-halo]，让相邻区域算到接缝时有相同的上游样本。代价是汇水只看有限上游，不能由一处接得上的河口推断整条河一直通海。

[远景切片][vh-distant]每边 256 格，隔 4 格取一次自然地表或水面。远树复用近树的根点和生长参数，把树冠归为[五种轮廓][vh-canopy]，在雾中[与完整区块交接][vh-overlap]。
这次高画质的[远景上限][vh-distance]是 1,536 格，近景半径为 10 个区块。客户端按种子重算，远景[不读取玩家编辑过的区块][vh-natural]。

**对照。** 两边的山脊和河谷都能用来辨向。VH 靠近时能看清岩层，拉远后同类树冠的轮廓容易重复。Veloren 的优势是同一幅远景还能回答“往哪走”。
在 VH，远行回家时能认出那座山，却要等完整区块送到，才看得见自己建的塔。单把远景从 1,536 格调到 2,048 格，塔也不会提早出现。

- [开发日志 243](https://veloren.net/blog/devblog-243/)里 [Hrom 的山谷落日](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/243/screenshots/2024-12-26_Hrom_valley-vista.webp)，近处树影、中间的河谷和远处雪峰分了三层。
- [开发日志 245](https://veloren.net/blog/devblog-245/)里 [James 的峡谷](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/245/screenshots/2025-02-15_James_canyon-cut.webp)，可以沿崖壁下方的水面读出河道转向。再看[日志 249](https://veloren.net/blog/devblog-249/)里 [And_i 从雪峰俯看的远山](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/249/screenshots/2025-04-19_And_i_peak-views.webp)。

### 水 · 从湖面到瀑布脚下

![VH 天然湖口，水从草坡缺口越过三道岩坎，落进下方的水潭](images/lake-outlet.jpg)

*VH，湖口正面。上缘有一排亮三角，往下能数出两道深色折线，水帘末端接到潭水。左边草坡上的花可以用来估计落差。*

![VH 河弯的四格落差，浅水下能看见一阶一阶的浅色河床和植物](images/river-bend.jpg)

*VH，河弯侧面。外岸仍是干地，水从内侧转下去。右半边透出的河床台阶比斜向水纹还清楚。*

**Veloren 把河的走向带进波纹。** [瀑布的选址和水位][ve-fall]在生成时就参与计算。下游水位较低时，入湖的河段和按位置抽中的部分河段会把水位变化集中到一小段，并[给陡段加深河床][ve-fall-bed]。
建水面网格时，从[四个相邻区块插值河速][ve-current]，把水平分量写到顶点。低档[让噪声色块随流速移动][ve-cheap-water]，中高档[混合四组移动的波高样本][ve-waves]，再从相邻波高算出反光方向。

[反射质量和水面质量][ve-fluid-options]可以分开调。高档在[屏幕深度里追踪倒影][ve-ssr]，接近屏幕外时[过渡到天空和云][ve-reflection-sky]。
这条路径也有近似。中高档水面先[假定基础法线朝上][ve-water-up]，透过水看河床用[屏幕采样偏移][ve-distortion]。不能从平湖的倒影推出竖直水帘也有同样准确的折射。

**瀑布脚下有单独的水花。** Veloren 先找正上方是空气的水格，再[检查四邻][ve-landing]。只要旁边有一列液体连续高出至少两格，就记下位置和河速，在近处发出 [`WaterFoam` 粒子][ve-foam]。水帘可以很暗，落进潭水的一小段仍看得见。

**VH 的水能随地形改变。** 新区块到达时，[检查内部开口和接合面][vh-outlet]，把露出的天然水源交给与玩家挖渠相同的[计划刻][vh-flow-tick]。
湖口图里的水从 `(-972, 266, 459)` 到 `(-976, 249, 459)`，跨过三道岩坎和 `y=256` 的区块边界。[逐格测试][vh-cascade-test]核对了 17 格落差中每段流水与下落水，另有[落到一半存盘再继续][vh-resume-test]的测试。

[邻格自身水高差][vh-current]决定流向，[共用角高][vh-corners]把顶面和侧壁接起来。[64 像素的流水贴图][vh-water-uv]沿斜面翻过边缘，到下潭时逐渐交回静水波纹。
高画质有[风雨扰动][vh-waves]、[屏幕空间反射][vh-ssr]、[折射和水底焦散][vh-refraction]。现有[浅岸白沫][vh-foam]会随流动增强而减弱，避免整条浅溪发白。更多断面和复测见[水越过落差时的连接](../water-flow.md)。

**对照。** 平水的倒影和波纹两边都有，见下节同一湖岸的晴雨两图。改动岸线后，VH 能让实际水格、流向和可见水面一起变，这是它在可编辑世界里的长处。
Veloren 的河速能跨区块连续改变波纹，落点还有独立的白沫。VH 的水帘已接通，斜面反光仍逐格重复，落点又容易和浅滩混在一起。

- 看[日志 243](https://veloren.net/blog/devblog-243/)里 [unii 的林间河桥](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/243/2025-01-14_unii_serene-crossing.webp)和[日志 250](https://veloren.net/blog/devblog-250/)里 [Gemu 的小湖](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/250/screenshots/2025-05-04_Gemu_lovely-little-lake.webp)，桥洞和树影能帮人分清水面与对岸。
- [日志 248](https://veloren.net/blog/devblog-248/)里 [Limina 的冰湖](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/248/screenshots/2025-04-16_Limina_icy-waters-2.webp)，两岸雪坡的台阶很清楚，倒影却被细波打散了。
- [日志 241 的河流粒子演示](https://veloren.net/blog/devblog-241/#water-splashes-and-river-particles-by-isse)里，isse 沿雪谷溪流飞过瀑布。看水柱下端的白点，再和角色入水溅起的水花区分开。

### 光影、天空和天气 · 同一片林子换了天

| VH · 晴 | VH · 风暴 |
|---|---|
| [![晴天湖岸，黄叶、白石坡和岸边树干在水面留下倒影](images/woodland-clear.jpg)](images/woodland-clear.jpg) | [![同一湖岸，斜雨穿过暗下来的坡地，后排树冠隐入灰雾](images/woodland-storm.jpg)](images/woodland-storm.jpg) |

*同一机位、同为第 20,900 刻，只换天气预设。左侧黄树仍能定位，中央石坡与后排树冠已混成一片灰蓝色。点开大图还可以比较右侧树干的倒影。*

![VH 月亮升到山脊左上方，星空下能辨出背光岩面和深绿树冠](images/moonrise.jpg)

*VH，月出。近处树冠、山脊和星空仍分得开。这里是未建造的山坡，可以和下面 Veloren 月夜图中沿坡排列的灯火对看。*

**先分清照亮和投影。** [Veloren][ve-brdf] 和 [VH][vh-brdf] 的地形受光模型都可选 Lambert、Blinn–Phong 或 Ashikhmin–Shirley。这组三张用的是 VH 高画质默认的 Blinn–Phong。

- Veloren [可关阴影、画简易圆影或用阴影贴图][ve-shadows]。贴图模式下，[白天地形和角色投方向光阴影，地形另投点光阴影][ve-shadow-pass]。
  场景[按距离排序][ve-lights]，最多保留 [20 盏灯][ve-light-cap]。计算[点光阴影][ve-point-shadow]时，只有第一盏会查立方体贴图。一排亮窗不需要一排实时投影灯。
- VH 高画质用[四级方向光阴影][vh-preset]。水平距离超过 [9 个区块的地形退出投影队列][vh-casters]，远处另查[地形与树冠高度][vh-relief]。
  [手持光源或附近一盏固定灯][vh-lamp-focus]使用一套局部阴影，周围的彩光另有[体素传播][vh-flood]。两边都把昂贵的局部投影留给近处。

**月亮画在哪，月光从哪来。** Veloren 的[专用服][ve-time]和[单人内置服][ve-time-local]目标都是每秒 30 次更新，实际步长由 [Clock 平滑][ve-clock]。VH 按 [30 Hz 固定步长][vh-day]推进，渲染时[按帧平滑日照时间][vh-clock-sky]。VH 的 54,000 刻与 Veloren 的[默认日长][ve-day]都相当于现实 30 分钟。
Veloren 用[视线与球面相交][ve-moon]画月相，地面受光却把[月光方向近似为太阳的反方向][ve-moonlight]。
VH 用[月相贴图和旋转星空][vh-moon]配合 [Bevy 大气散射][vh-atmosphere]，日落后按[月球方向、高度和相位][vh-moonlight]接管同一套方向光阴影。月面和地面投影方向的对应关系是 VH 值得保留的细节。

**两边都有风雨，差别在远近。**

- Veloren 的[天气格][ve-weather-cell]横跨 16 × 16 根区块柱。[模拟器][ve-weather-sim]用气压和湿度求云量、雨量与风，按[五秒周期][ve-weather]调度。
  客户端把[各格的云雨上传为纹理][ve-weather-map]，常规云层沿视线[逐段取样云雾和光照][ve-clouds]，地面[沿光线查云影][ve-cloud-shadow]。高反射档还会在露天朝上的表面[画出积水斑块][ve-puddles]，后处理负责[可选的泛光、曝光和伽马校正][ve-post]。
- VH 同样每 5 秒取样，联机[只发玩家附近的窗口][vh-weather-send]。窗口内 [5 × 5 个天气格][vh-weather-grid]各带当前值、下次预报和闪电。渲染时取[相机所在地的风雨][vh-weather-eye]，寒冷群系改下雪。[雨丝和雪花][vh-precipitation]会被屋顶截住。
  高画质每条视线最多取 [12 个云层样本][vh-distance]。[云、云影][vh-clouds]和[水里的倒影][vh-cloud-reflection]共享随风移动的云层，地面[遇雨变暗，掠射角泛冷光][vh-wet]。

**闪电另看自然天气。** Veloren 从[具备条件的天气格][ve-strike]抽取落雷点，开启闪光效果时把[闪电照明][ve-flash]加到地表。VH 从[种子、格子和时间][vh-strike]算出落点，再用落点和时刻[固定电弧的分叉][vh-bolt]。
这次还拍了[默认路线][vh-route]末尾的 `21-night-rain` 和 `22-lightning`。同一片湖岸相隔 10 刻，从只能辨出树影到能看见亮白的分叉和对岸草坡。

**对照。** 两边都有日夜转换、近处遮挡和雨雾。VH 很容易让人看出“我这里正在下雨”，但云团形状即使各处不同，控制云量和雨幕的仍是相机处的读数。
Veloren 的天气纹理允许沿途查不同的云量，更容易表现“这边还亮着，对岸已经下雨”。这是从取样方式得出的判断，固定天气的两张图没有测过雨区移动。

- [日志 243](https://veloren.net/blog/devblog-243/)里 [horblegorble 的雨中聚落](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/243/screenshots/2025-01-13_horblegorble_rainy-town.webp)和[日志 250](https://veloren.net/blog/devblog-250/)里[同一作者的月夜山坡](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/250/screenshots/2025-05-01_horblegorble_moonlit-hillside.webp)，都能靠几处暖色找到路。另看 [Alley Oop 的山间灯火](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/250/screenshots/2025-05-19_Alley_Oop_the-hills-have-lights-2.webp)。
- [2026 年 11 月的开发日志](https://veloren.net/blog/update/)里，[DaforLynx 拍的水边夜色](https://s3.eu-central-2.wasabisys.com/veloren-blog/misc/2026-11-07_DaforLynx_ponderance.webp)把暖色留给近处的猫头鹰，蓝黑色的远岸仍能看到零星亮点。

### 植被与装饰 · 看树形，也看树底下

![VH 稀树草原，近处粗大的树根和低矮平冠之间露出一条小溪，远处树冠转为橙绿相间](images/acacia.jpg)

*VH，稀树草原。画面右侧的平顶树、近处隆起的树根和远处的尖冠不靠换颜色也能分辨。*

![VH 林下向日葵特写，正面是棕色花盘，侧面能看出一层层黄色花瓣和茎叶](images/sunflowers.jpg)

*VH，向日葵。左边两朵朝向镜头，右边一朵近乎侧立，能看清花盘厚度。*

![VH 装饰样架，从左到右为盆栽、壶杯、织机、纺车和路灯](images/decor.jpg)

*VH，装饰样架。盆栽、壶杯、织机、纺车和路灯由示例逐件摆放。这里只看造型，不能据此推断野外会生成工坊，或织机可以操作。*

**Veloren 把树和树上挂的东西一起考虑。** [林型和落点][ve-forest]选定后，棕榈等可用预制结构，橡树等按参数[递归分枝][ve-branches]。沿树冠往下扫，遇到实心方块下的空位，还能按[树种配置][ve-hanging-spec]挂上[果实、蜂巢或藤蔓][ve-hanging]。
地面、浮水和水下另走[散布规则][ve-scatter]，物种密度受温湿度、水深和噪声斑块影响。

这里的 `sprite` 也有厚度。[模型清单][ve-grass]给出变体和风摆强度，Voxygen [按区块收集实例][ve-instances]，依距离[选五档细节][ve-sprite-lod]，片元沿视线[逐格找到第一个实心体素][ve-dda]。
[顶点着色器][ve-sway]除风摆外，还查附近实体的阴影位置，让可摆动的草向旁边偏。

**VH 的树形和花草已经能近看。** 默认包有 [17 种树][vh-species]。在世界坐标中[错开根点][vh-tree]，按树种和拥挤程度[长出树干、分枝、支柱根或下垂的棕榈叶][vh-growth]，各区块[只写自己那一段][vh-tree-draw]。
[花草散布][vh-cover]按生境和斑块依次尝试，[先试花，再试常见的草][vh-cover-rules]。浅水植物[和水保留在同一格][vh-aquatic]。

[野外素材][vh-flora]的 107 个 `source_sprite` 值都在 `plants` 中有对应的体素造型。查看 JSON 时还会看到 `cross`，那是给[图标和手持显示][vh-icons]用的投影，实景植株查[体素图集][vh-atlas]。
每格方块按 [11 个模型体素][vh-grid]定标。[区块内成批绘制][vh-plant-batch]，[五档细节逐株错开切换][vh-plant-lod]，需要群系染色的植株在根部取色，茎叶[随风倾斜][vh-plant]。[颜色][vh-plant-color]、[深度、阴影与运动向量][vh-plant-depth]共用同一套体素求交。

[装饰清单][vh-decor]中 263 个状态引用 186 个不同的模型路径。箱子等共用已有模型，其余许多器物由[细小盒子组合][vh-props]。
这是对默认包的计数，和自然生成的种类数是两回事。

**对照。** 从树种轮廓到花头厚度，两边做法接近。差距更多在摆放和反应。Veloren 会在树下挂藤蔓，草丛也能对经过的实体作出反应。
VH 已有藤蔓、蜂巢的造型，当前树木生成和风摆路径里还没看到相应的树下挂点和人物拨草。把合适的东西放回合适的位置，比再添一排孤立模型更有效。

- [日志 248](https://veloren.net/blog/devblog-248/)里 [horblegorble 的松林](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/248/screenshots/2025-04-07_horblegorble_pinelands.webp)，看树干之间漏出的天空。换到[日志 247](https://veloren.net/blog/devblog-247/)里[同一作者的密林](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/247/2025-04-21_horblegorble_jungle-jumble.webp)，垂藤和树根把视线引向林下。
- [日志 249](https://veloren.net/blog/devblog-249/)里 [purpur 拍的花丛](https://s3.eu-central-2.wasabisys.com/veloren-blog/cdn/249/screenshots/2025-04-30_purpur_getting-a-bit-overexcited-about-flowers.webp)可以对照上面的向日葵，看人在花丛旁时，花头和叶片还剩多少辨识度。

### 只改画面，按什么顺序做

按画面收益和验证难度排序。工作量是粗估，S 为局部材质调整，M 要改一段生成或渲染流程，L 还涉及联机、存档和远景同步。性能风险是待验证项。
沿用 VH 受 Vintage Story 启发的短色阶和手绘结构，方块每边 32 纹素，流水 64 纹素。只借做法，贴图和模型继续用自己的。

| 顺序 | 先试什么，借鉴哪一点 | 工作量 | 性能与画风风险，怎样复核 |
|---|---|:---:|---|
| 1 | **压低浅急流下的河床反差。** 借 Veloren [按光程衰减水下直射光][ve-water-light]的思路，在 VH [已有透射率][vh-transmit]上只按流动强度补一点散射 | S | 复用已有水深，避免多读一遍屏幕。过量会把水染成乳蓝色。河弯的台阶应退到水纹后面，静水里的芦苇仍要看得清 |
| 2 | **让亮点集中在落水处。** 借[河速插值][ve-current]的做法，只在相连的水面间平滑高光方向。再[找出落点][ve-landing]，撒少量白沫，保持真实流向和碰撞不变 | M | 透明粒子叠画、跨区块重复发射都有成本。按距离限量，断水就停。复拍湖口和河弯，平湖不能凭空冒泡 |
| 3 | **让远处的雨先被看见。** 借[天气纹理][ve-weather-map]，先把已有 5 × 5 格预报用于山雾与云影，近处雨丝沿用现状 | M | 每步查纹理会放大云层开销。先在低分辨率取样，窗口边缘渐变。跨格移动时，远山不能整片变色 |
| 4 | **给树冠下方留少量垂饰。** 借[树种挂点][ve-hanging]，优先在湿林试藤蔓，少数阔叶树下试蜂巢 | M | 只在生成时按根点和枝位取样，限制密度。检查跨界、砍树后的悬空物和旧档边界，别把每棵树都挂满 |
| 5 | **让玩家建的地标进远景。** 借[按区域分类的远景物件][ve-landmarks]和[局部自发光标记][ve-glow]，先做一座塔的轮廓和几扇亮窗 | L | 修改、拆除和重连都要使旧轮廓失效。只画发光色块，避免远处开真灯、投真影。沿同一路线昼夜往返，塔不能突然长出或拆后重现 |

### 怎样复拍和核对

用[默认路线][vh-route]的 `11-mesa`、`02-woodland`、`05-storm`、`07-moonrise`、`20-acacia` 和[花草路线][vh-ground-route]的 `02-sunflowers`。
河弯取自四处真实落差的五个机位，湖口另退到能看全三道岩坎的位置。下面是另外三张图的机位。将这组数据存成 JSON 文件，把文件路径作为 `landscapes` 的第二个参数传入。

```json
[
  {"name":"divide","ticks":17500,"view":[[-980,465,642],[-1460,355,270]],"weather":"clear"},
  {"name":"lake-full","ticks":21000,"view":[[-1000,266,463],[-975,258,459]],"weather":"clear"},
  {"name":"b-river-step-4","ticks":21000,"view":[[1440,206,804],[1428,198,817]],"weather":"clear"}
]
```

[摄影器][vh-settled]等附近水流、区块、网格和远景连续 32 帧就绪才拍。装饰图取下面这组样架的第二排 `decor-01`。

```sh
cargo run --release -p voxel-game --example gallery -- target/veloren-compare/gallery decor \
  CarpenterTable,Anvil,Barrel,BasketWovenL,Cauldron,JugAndCupsCoastal,FlowerpotWoodWoodlandS,StreetLamp,SpinningWheel,Loom
```

本轮另跑了 6 项[天然溢流测试][vh-cascade-test]、1 项[植物图集测试][vh-atlas-test]和 1 项[装饰放置测试][vh-sprites-test]，均通过。这些检查只覆盖对应状态和素材，单张截图无法验证移动时是否闪烁，也不能用来推断帧耗时。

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

**远处能看见什么，决定了玩家能否自己找到目标。** Veloren 用[地表颜色、高程与地平线数据][ve-lod-terrain]生成远景，客户端[按区域请求远景物件][ve-lod-zone]，再把房屋和树木等[按类批量绘制][ve-lod]。VH 现在已有[低精度自然地表和树冠][vh-natural]，可以在此基础上复用选址结果，加上地点轮廓与灯火。玩家拆了塔楼以后，远景也要随编辑失效，避免远处看见一座近处不存在的楼。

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
[vh-tree]: ../../../crates/voxel-worldgen/src/regional/trees/mod.rs#L94
[vh-wire]: ../../../crates/voxel-protocol/src/messages.rs#L68
[vh-ysm]: ../../../crates/voxel-ysm/src/molang/builtin.rs#L83

[ve-branches]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/layer/tree.rs#L819
[ve-brdf]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/include/srgb.glsl#L221
[ve-cheap-water]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/fluid-frag/cheap.glsl#L42
[ve-clock]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/clock.rs#L165
[ve-cloud-shadow]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/include/sky.glsl#L90
[ve-clouds]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/include/cloud/regular.glsl#L198
[ve-current]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/mesh/terrain.rs#L402
[ve-day]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/consts.rs#L42
[ve-dda]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/sprite-frag.glsl#L90
[ve-diffusion]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/sim/erosion.rs#L1716
[ve-distortion]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/clouds-frag.glsl#L140
[ve-drainage]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/sim/mod.rs#L1474
[ve-erode]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/sim/erosion.rs#L1016
[ve-fall]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/column.rs#L434
[ve-fall-bed]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/column.rs#L746
[ve-flash]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/include/sky.glsl#L395
[ve-fluid-options]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/render/mod.rs#L159
[ve-foam]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/scene/particle.rs#L3696
[ve-forest]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/layer/tree.rs#L89
[ve-glow]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/lod-object-frag.glsl#L97
[ve-grass]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/voxel/sprite_manifest.ron#L4201
[ve-hanging]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/layer/tree.rs#L317
[ve-hanging-spec]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/layer/tree.rs#L403
[ve-house-lfs]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/lod/house.obj
[ve-instances]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/scene/terrain/mod.rs#L200
[ve-landing]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/scene/terrain/watcher.rs#L150
[ve-landmarks]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/lib.rs#L617
[ve-light-cap]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/scene/mod.rs#L69
[ve-lights]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/scene/mod.rs#L883
[ve-moon]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/include/sky.glsl#L495
[ve-moonlight]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/include/sky.glsl#L269
[ve-point-shadow]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/include/shadows.glsl#L40
[ve-post]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/postprocess-frag.glsl#L200
[ve-puddles]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/terrain-frag.glsl#L112
[ve-reflection-sky]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/clouds-frag.glsl#L247
[ve-ridge]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/lod-terrain-frag.glsl#L54
[ve-river-size]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/sim/erosion.rs#L471
[ve-scatter]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/layer/scatter.rs#L1165
[ve-shadow-pass]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/scene/mod.rs#L1498
[ve-shadows]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/render/mod.rs#L239
[ve-splay]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/include/lod.glsl#L149
[ve-spline]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/world/src/column.rs#L182
[ve-sprite-lod]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/scene/terrain/mod.rs#L1691
[ve-ssr]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/clouds-frag.glsl#L194
[ve-strike]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/weather/tick.rs#L151
[ve-sway]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/sprite-vert.glsl#L205
[ve-time]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server-cli/src/main.rs#L49
[ve-time-local]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/singleplayer/mod.rs#L25
[ve-water-light]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/include/srgb.glsl#L320
[ve-water-up]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/fluid-frag/shiny.glsl#L152
[ve-waves]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/assets/voxygen/shaders/fluid-frag/shiny.glsl#L126
[ve-weather-cell]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/common/src/weather.rs#L74
[ve-weather-map]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/voxygen/src/scene/lod.rs#L249
[ve-weather-sim]: https://gitlab.com/veloren/veloren/-/blob/e9bd5eb5bea26d836bc1be7107b2b14220e16b81/server/src/weather/sim.rs#L92

[vh-aquatic]: ../../../crates/voxel-worldgen/src/regional/column.rs#L163
[vh-atlas]: ../../../tools/texgen/plant_atlas.py#L137
[vh-atlas-test]: ../../../crates/voxel-render/tests/plant_atlas.rs#L221
[vh-atmosphere]: ../../../crates/voxel-render/src/environment/mod.rs#L108
[vh-banks]: ../../../crates/voxel-worldgen/src/regional/surface.rs#L179
[vh-bolt]: ../../../crates/voxel-scene/src/weather/precipitation.rs#L530
[vh-brdf]: ../../../assets/shaders/terrain_light.wesl#L15
[vh-canopy]: ../../../crates/voxel-scene/src/horizon/mesh.rs#L157
[vh-cascade-test]: ../../../crates/voxel-world/tests/river_overflow.rs#L303
[vh-casters]: ../../../crates/voxel-scene/src/mesh.rs#L524
[vh-clock-sky]: ../../../crates/voxel-render/src/environment/daytime/clock.rs#L129
[vh-cloud-reflection]: ../../../assets/shaders/water_reflection.wesl#L135
[vh-clouds]: ../../../crates/voxel-render/src/weather_sky.wesl#L26
[vh-corners]: ../../../crates/voxel-mesh/src/fluid.rs#L109
[vh-cover]: ../../../crates/voxel-worldgen/src/regional/groundcover/mod.rs#L75
[vh-cover-rules]: ../../../crates/voxel-worldgen/src/regional/groundcover/rules.rs#L39
[vh-current]: ../../../crates/voxel-block/src/fluid.rs#L108
[vh-day]: ../../../crates/voxel-core/src/lib.rs#L20
[vh-decor]: ../../../assets/content/assets/horizon/blockstates/veloren_decor.json
[vh-distance]: ../../../crates/voxel-render/src/options/atmosphere.rs#L36
[vh-distant]: ../../../crates/voxel-worldgen/src/regional/horizon.rs#L72
[vh-erosion]: ../../../crates/voxel-worldgen/src/regional/erosion.rs#L264
[vh-flood]: ../../../crates/voxel-render/src/lighting/colored/flood.rs#L591
[vh-flora]: ../../../assets/content/assets/horizon/blockstates/veloren_flora.json
[vh-flow-tick]: ../../../crates/voxel-world/src/fluid.rs#L243
[vh-foam]: ../../../assets/shaders/voxel.wesl#L293
[vh-gallery]: ../../../crates/voxel-game/examples/gallery/main.rs#L106
[vh-grid]: ../../../crates/voxel-block/src/plant/layout.rs#L4
[vh-ground-route]: ../../../crates/voxel-game/examples/landscapes/groundcover.json
[vh-growth]: ../../../crates/voxel-worldgen/src/regional/trees/growth.rs#L193
[vh-halo]: ../../../crates/voxel-worldgen/src/regional/erosion.rs#L25
[vh-icons]: ../../../tools/texgen/wild.py#L128
[vh-lamp-focus]: ../../../crates/voxel-render/src/lighting/held.rs#L118
[vh-landscapes]: ../../../crates/voxel-game/examples/landscapes/main.rs#L89
[vh-moon]: ../../../crates/voxel-render/src/environment/sky.rs#L160
[vh-moonlight]: ../../../crates/voxel-render/src/environment/daytime/mod.rs#L121
[vh-natural]: ../../../crates/voxel-scene/src/horizon/mesh.rs#L73
[vh-outlet]: ../../../crates/voxel-world/src/connections.rs#L96
[vh-overlap]: ../../../assets/shaders/horizon.wesl#L20
[vh-photo]: ../../../crates/voxel-game/examples/common/photo.rs#L45
[vh-plant]: ../../../assets/shaders/plant.wesl#L45
[vh-plant-batch]: ../../../crates/voxel-render/src/mesh/plants.rs#L29
[vh-plant-color]: ../../../assets/shaders/voxel.wesl#L110
[vh-plant-depth]: ../../../assets/shaders/voxel_prepass.wesl#L36
[vh-plant-lod]: ../../../crates/voxel-scene/src/vegetation.rs#L41
[vh-precipitation]: ../../../crates/voxel-scene/src/weather/precipitation.rs#L441
[vh-preset]: ../../../crates/voxel-render/src/options/profile.rs#L57
[vh-props]: ../../../tools/texgen/props.py#L1686
[vh-refraction]: ../../../assets/shaders/water_above.wesl#L137
[vh-relief]: ../../../assets/shaders/terrain_shadow.wesl#L14
[vh-resume-test]: ../../../crates/voxel-world/tests/river_overflow.rs#L269
[vh-route]: ../../../crates/voxel-game/examples/landscapes/route.json
[vh-settled]: ../../../crates/voxel-game/examples/common/photo.rs#L134
[vh-species]: ../../../crates/voxel-worldgen/src/regional/trees/species.rs#L26
[vh-sprites-test]: ../../../crates/voxel-assets/tests/load_content.rs#L1328
[vh-ssr]: ../../../assets/shaders/water_reflection.wesl#L66
[vh-strata]: ../../../crates/voxel-worldgen/src/regional/column.rs#L210
[vh-strike]: ../../../crates/voxel-worldgen/src/regional/weather.rs#L70
[vh-transmit]: ../../../crates/voxel-render/src/water_optics.wesl#L70
[vh-tree-draw]: ../../../crates/voxel-worldgen/src/regional/trees/voxel.rs#L16
[vh-water-uv]: ../../../crates/voxel-mesh/src/fluid.rs#L139
[vh-waves]: ../../../crates/voxel-render/src/water_normals.wesl#L49
[vh-weather-eye]: ../../../crates/voxel-scene/src/weather/mod.rs#L81
[vh-weather-grid]: ../../../crates/voxel-core/src/weather.rs#L127
[vh-weather-send]: ../../../crates/voxel-server/src/sessions/controls.rs#L116
[vh-wet]: ../../../assets/shaders/voxel.wesl#L399
