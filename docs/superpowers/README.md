# superpowers 文档状态索引

> 最后更新于 2026-12-18。当前运行基线为地形修订 14、存档格式 8、联机协议 21，**需要新建世界**。[紧凑世界高度](specs/2026-12-18-compact-world-height-design.md)已实施：世界 Y 为 0…1023，天然内容限 0…511，海平面 128。[八种子统计与双端场景指纹](../../README.md#地形统计与双端回归)均采用修订 14。
>
> 当前可运行行为以代码、测试和根 `README.md` / `README.en.md` 为准；本索引只说明 `docs/superpowers/` 中各文档的生命周期、取代关系和可信范围。

## 状态定义

| 状态 | 含义 | 使用方式 |
| --- | --- | --- |
| 现行 | 当前代码仍按此设计工作 | 修改相关模块时作为主要依据 |
| 部分现行 | 主体仍有效，但部分数字、机制或分节已被后续文档或代码覆盖 | 先看备注中的替代文档或现行基线 |
| 已被取代 | 整体被较新的规格取代 | 只作历史背景，按备注指向的文档实施 |
| 已废弃 | 设计的功能已从当前产品/代码中移除 | 不要据此实现或恢复该功能 |
| 历史 | 已完成的实施计划或旧设计记录，不再作为当前规范 | 参考实现背景与验收方法 |

`tests/` 与代码是版本号的最终事实源，索引和文档中的数字若与代码不一致，先修文档再实现功能。

## 当前基线（2026-12-16）

- **时钟**：30 TPS，物理预测与权威更新共用同一 30 Hz 步长；一天 54,000 刻 / 1,800 秒。
- **服务端耗时**　每约 10 秒及正常停服时输出 `server ticks`，分别统计固定模拟步和服务端更新。任一阶段达到 8,192 个样本时在帧末提前汇总，并标出超出的样本数。字段含义见[运行说明](../../README.md#服务端耗时)。
- **水声**：客户端按近处水流、水帘和落点播放空间环境声，复用现有流体、群系和水花数据。
- **声音设置与材质反馈**　四项本机音量与独立静音开关。木、石、草土、雪各有脚步、落地、轻击、拆除和放置两套变体。采建成功声只跟随本人的确认结果。
- **格式版本**　存档格式 `8`，地形修订 `14`，联机协议 `21`。格式 7 及更早或修订 13 及更早的世界均拒绝打开，原档保留。需新建世界并同步升级双端。
- **世界高度**　区块层 `[0,32)`，方块 Y 0…1023。天然地形、树木和遗址限 0…511，以上供玩家建造。海平面 128，雪线 299，山顶约 390。地上起伏按 0.6、地下深度按 0.5 换算，见 `specs/2026-12-18-compact-world-height-design.md`。
- **地质与存档**　九种分层岩石、22 种矿物、十种金属矿粒和九种散石。散石反映当地覆盖层下的第一种原石。矿粒和矿脉可独立采收，正常读档不会补回已采走的方块。优先恢复内存编辑，其次读取磁盘编辑，读取失败重试，仅未编辑切片按种子生成。检查点的区域和切片须与已登记的编辑和本批写入完全一致。清单路径不得重复，目录和文件不得经符号链接访问。根目录同步成功后才可清理旧代，失败时保留两代并报告保存失败。冷启动按 `checkpoint.json` 的 `regions` 核对本代全部区域路径、字节数和 BLAKE3 校验值。冷启动和取得写锁后，清单都须指向本代写入的每份玩家记录，未重写的玩家可继承旧代记录。缺失或损坏时拒绝打开并指出代次和文件。退出保存失败时的回退范围和整代恢复方法见[数据位置](../../README.md#数据位置)。
- **野生动物**　帆背草羚、卷尾榛狸和青冠苇鹭会觅食、闲逛和避人。主手展示合适食物引领，右键消耗一份。可靠基线含剩余冷却，同代检查点保留已互动个体、普通动物的活动身份和休眠次序。
- **可拆遗址**　默认包有林地屋基、断桥头、瞭望塔、长屋、围场、枯井、石拱门、环形列石、石阶挡墙和孤烟囱十种布局。桥头只在合格河岸出现，挡墙沿坡而建。使用普通建材和已有植被，没有容器、额外战利品或自动补齐。手工拆建随区块编辑保存。
- **游戏界面**　右下显示本人的拾取数量。右上显示本次连接探索的近景地表、本人位置与朝向，并按物种标出当前已同步的附近动物，不设路标。
- **内容规模**　24 种群系、17 种树、98 条配方。新世界从木器起步，工具进度暂时止于石器。天然矿脉不提供旧煤和粗铁，燃料表不变，用木料点炉烧木炭。
- **多人**：QUIC 权威服 + 进程内集成服，协议 21，动物生命周期与喂食结果走可靠通道，姿态按兴趣发送。私有拾取回执只发给拾取者。旧的 64 Hz / 20 Hz 时钟和敲石会话已经废弃。
- **玩法移除**　旧版打制、燧石、枯枝和副手打制交互均已移除，通用副手栏保留。新石子和矿粒没有打制、合成、烧炼或燃料用途。
- **架构总纲**　`specs/2026-12-13-infinite-landscape-design.md`，树材、采收见 `specs/2026-12-15-harvested-block-appearance-design.md`，拾取见 `specs/2026-12-15-pickup-receipts-design.md`，联机协议与动物保存见 `specs/2026-12-15-interactive-wildlife-design.md`，自然遗址见 `specs/2026-12-15-dismantlable-ruins-design.md`，纹理分页、岩层、矿脉、地表线索、地形修订和编辑保护见 `specs/2026-12-16-geology-and-ore-veins-design.md`，世界高度与各高度数值见 `specs/2026-12-18-compact-world-height-design.md`。

## 主要取代链

| 主题 | 旧文档 | 现行文档 / 结论 |
| --- | --- | --- |
| 顶点格式 | `2026-11-29-compressed-vertices-design.md` | `2026-12-02-packed-vertices-design.md`（16 B `VOXEL_VERTEX`）。12-15 增加相邻格遮罩和植物物品体素颜色 |
| 地形与水文 | `2026-12-01-biomes-and-watersheds-design.md` | `2026-12-13-infinite-landscape-design.md`（无限世界、全局双层侵蚀、允许内流盆地）→ `2026-12-16-geology-and-ore-veins-design.md`（区域岩层、河床与海滩砂砾、矿脉和地表线索） |
| 角色外观 | `2026-12-02-player-avatar-design.md` → `2026-12-07-articulated-avatar-design.md` / `2026-12-07-vs-style-player-rig-design.md` | `2026-12-09-ysm-player-model-design.md` 及 YSM 子项目 2–6 |
| 开局与工具链 | `2026-12-03-stone-pickaxe-item-design.md`、`2026-12-04-stone-axe-shovel-design.md`、`2026-12-08-flint-hafting-design.md` | 12-13 废弃打制，恢复木 → 石 → 铁。修订 13 的默认天然材料只能推进到石器，见 `2026-12-16-geology-and-ore-veins-design.md` 第 1、8.1 节。 |
| 水体 | `2026-11-30-static-water-design.md`、`2026-12-04-water-design.md` | `2026-12-04-water-flow-swim-design.md` → `2026-12-09-water-optics-design.md` → `2026-12-14-water-surface-polish-design.md` |
| 大气与光照 | `2026-12-04-fog-atmosphere-design.md`、`2026-12-04-lighting-design.md` | `2026-12-08-atmosphere-fog-volumetrics-design.md`、`2026-12-08-shader-settings-postprocess-design.md`、`2026-12-09-lighting-ambient-design.md`、`2026-12-13-infinite-landscape-design.md` |
| 存档 | `2026-12-05-world-save-design.md` | `2026-12-11-multiplayer-master-design.md` 的多人布局 + `2026-12-13-infinite-landscape-design.md` 的稀疏编辑与地形修订校验 → `2026-12-15-interactive-wildlife-design.md` 的格式 6 和必填动物记录 → `2026-12-16-geology-and-ore-veins-design.md` 的格式 7、修订 13、整代区域清单与编辑保护 |
| 时钟 | `2026-12-06-day-night-design.md`（20 TPS）、`2026-12-11-multiplayer-master-design.md`（64/20 Hz）、M2 计划 | 12-13 的 30 TPS 与 30 分钟一天 |
| 协议号 | `2026-12-14-distant-weather-design.md` 的“15→16” | 16 = Landmark（`2026-12-14-sharper-horizon-design.md`），17 = 天气 11×11，18 = 水下覆盖写入（`2026-12-15-harvested-block-appearance-design.md`），19 = 私有拾取回执（`2026-12-15-pickup-receipts-design.md`），20 = 喂食与动物同步（`2026-12-15-interactive-wildlife-design.md`） |

---

## 规格（specs）

| 文档 | 状态 | 关系 / 备注 |
| --- | --- | --- |
| `specs/2026-11-28-voxel-engine-phase1-design.md` | 历史 | 一期引擎底座；crate 划分、地形、渲染和流送细节已被后续规格覆盖。第 5.3 节的预通道首帧规则已由 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 2.3 节取代。 |
| `specs/2026-11-29-block-models-states-behaviors-design.md` | 现行 | 方块模型、状态与行为；已实现。 |
| `specs/2026-11-29-compressed-vertices-design.md` | 已被取代 | 顶点压缩方案由 `specs/2026-12-02-packed-vertices-design.md` 取代。 |
| `specs/2026-11-29-content-json-namespaces-design.md` | 部分现行 | 内容包 JSON、命名空间和标签仍有效。第 4.2、5 节的单数组超限报错改为按设备上限分页，见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 2.3 节。 |
| `specs/2026-11-29-greedy-meshing-design.md` | 现行 | 贪心合并网格；仍在 `voxel-mesh` 中，与打包顶点并存。 |
| `specs/2026-11-30-inventory-drag-design.md` | 现行 | 背包整叠拖拽与取消规则。 |
| `specs/2026-11-30-static-water-design.md` | 已被取代 | 静态水面设计；被 12-04 水体、流动/游泳、12-09 水体光学和 12-14 水面抛光取代。旧 `blocks.gravel` 不再适用，修订 13 的本地砂砾见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 3.2 节。 |
| `specs/2026-11-30-survival-inventory-design.md` | 部分现行 | 36 格与九格快捷栏仍有效。跨群系预览见 `specs/2026-12-15-harvested-block-appearance-design.md`。地面拾取的数量与提示见 `specs/2026-12-15-pickup-receipts-design.md`。 |
| `specs/2026-12-01-biomes-and-watersheds-design.md` | 已被取代 | 有限世界、逐流域汇水；被 12-13 的无限世界全局双层采样/侵蚀取代。 |
| `specs/2026-12-01-single-chest-design.md` | 部分现行 | 箱子交互仍是基础；单箱仅会话内保存与首箱语义已由后续容器、存档和 master 的 `starter_chest` 扩展。 |
| `specs/2026-12-02-block-hardness-design.md` | 现行 | 方块硬度与徒手用时。 |
| `specs/2026-12-02-packed-vertices-design.md` | 部分现行 | 16 B 布局仍有效。第 127 位按水面、地形接缝、体积物品复用，实例标签新增群系行。扩展位定义见 `specs/2026-12-15-harvested-block-appearance-design.md`。 |
| `specs/2026-12-02-player-avatar-design.md` | 已被取代 | 初代空手模型/背后视角；先后被 12-07 骨骼和 12-09 YSM 取代。 |
| `specs/2026-12-03-meadow-generation.md` | 历史 | 草花生成阶段记录；植被生成已由 12-13 重构，仅作背景。 |
| `specs/2026-12-03-mining-debris-design.md` | 已被取代 | 挖掘碎屑实现已迁移到 `specs/2026-12-08-hanabi-particles-design.md`。 |
| `specs/2026-12-03-settings-i18n-design.md` | 部分现行 | 多语言基础保留。画质见 `specs/2026-12-08-shader-settings-postprocess-design.md`，声音子页与本机音量见 `specs/2026-12-15-volume-settings-design.md`。 |
| `specs/2026-12-03-stone-pickaxe-item-design.md` | 部分现行 | 物品注册表和石镐仍有效；“正常开局发石镐”已被 12-08/12-13 的开局流程取代，也与同名 plan 冲突。 |
| `specs/2026-12-03-tool-mining-design.md` | 部分现行 | 镐速与采收计时仍有效，旧煤铁方块保留原掉落。修订 13 的天然矿物来源、原矿掉落和门槛见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 8.1 节。 |
| `specs/2026-12-03-vegetation-habitats-design.md` | 历史 | 平原/林下/淡水岸植被阶段记录；植被生成已由 12-13 重构。 |
| `specs/2026-12-04-biome-blending-design.md` | 部分现行 | 群系色角色和固定色回退仍有效。24 群系逐列查色、局部边界混色与物品预览见 `specs/2026-12-15-harvested-block-appearance-design.md`。 |
| `specs/2026-12-04-birch-design.md` | 部分现行 | 地形生成按 12-13 无限地形规则。白桦树皮、带皮木、叶片纹理与所在地染色见 `specs/2026-12-15-harvested-block-appearance-design.md`。 |
| `specs/2026-12-04-fog-atmosphere-design.md` | 已被取代 | 被 12-08 大气/雾/体积光和 12-13 的光照/天气重构取代。 |
| `specs/2026-12-04-lighting-design.md` | 已被取代 | 被 12-08 光影设置、12-09 漫反射/环境光和 12-13 的光照重构取代。 |
| `specs/2026-12-04-stone-axe-shovel-design.md` | 部分现行 | 石斧/石铲仍有效；“开局发三件石工具”已废弃。修订 13 新增的砂砾采掘标签与圆石原料见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 8.1 节。 |
| `specs/2026-12-04-water-design.md` | 已被取代 | 被同日的 `water-flow-swim` 及后续 `water-optics`、`water-surface-polish` 取代。 |
| `specs/2026-12-04-water-flow-swim-design.md` | 部分现行 | 流动和游泳仍有效，水面光学由 12-09 和 12-14 扩展。只改覆盖物时的流体刻与回种规则见 `specs/2026-12-15-harvested-block-appearance-design.md`。 |
| `specs/2026-12-05-container-menu-design.md` | 现行 | 通用容器界面与鼠标操作。 |
| `specs/2026-12-05-crafting-design.md` | 部分现行 | 合成格和配方格式仍有效。17 树种制板、四原木得三带皮木和当时默认包的 89 条配方见 `specs/2026-12-15-harvested-block-appearance-design.md`。修订 13 的圆石标签、同种圆石制砖和 98 条配方见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 8.1 节。 |
| `specs/2026-12-05-furnace-design.md` | 部分现行 | 烧炼与燃料规则仍有效，工具等级见 12-06 规格。带皮木入炉、炉口朝向和新放炉子熄灭校验见 `specs/2026-12-15-harvested-block-appearance-design.md`。修订 13 的天然煤铁断档和圆石烧炼原料见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 1、8.1 节。 |
| `specs/2026-12-05-item-components-design.md` | 现行 | 物品数据组件与工具耐久。 |
| `specs/2026-12-05-world-save-design.md` | 已被取代 | 多人布局和稀疏编辑见 12-11 master 与 12-13 无限地形。第 1 步的区域发现与读失败后重新生成已由 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 9 节的格式 7 区域清单、冷启动拒开与运行中重试取代。 |
| `specs/2026-12-06-day-night-design.md` | 部分现行 | 昼夜/太阳/月亮仍有效；20 TPS、24,000 刻、20 分钟一天已被 12-13 的 30 TPS、54,000 刻、30 分钟取代。 |
| `specs/2026-12-06-tool-tiers-design.md` | 部分现行 | 木、石、铁三级与原有工具速度保留。修订 13 的九种圆石与新矿石的工具门槛见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 8.1 节。 |
| `specs/2026-12-06-torch-design.md` | 现行 | 火把。 |
| `specs/2026-12-07-articulated-avatar-design.md` | 已被取代 | 被 12-07 `vs-style-player-rig` 取代，随后被 12-09 YSM 取代。 |
| `specs/2026-12-07-element-item-models-design.md` | 部分现行 | 工具姿势和元素模型仍有效。方块物品的群系色与植物实心体积模型见 `specs/2026-12-15-harvested-block-appearance-design.md`。 |
| `specs/2026-12-07-knapping-design.md` | 已废弃 | 12-13 明确移除打制状态、菜单、动画、配方与网络消息。 |
| `specs/2026-12-07-loose-stones-design.md` | 已废弃 | 12-13 不再生成石子、燧石、枯枝或碎石。 |
| `specs/2026-12-07-offhand-slot-design.md` | 现行 | 通用副手栏保留；打制相关使用场景已废弃。 |
| `specs/2026-12-07-vs-style-player-rig-design.md` | 已被取代 | 被 `specs/2026-12-09-ysm-player-model-design.md` 取代。 |
| `specs/2026-12-08-atmosphere-fog-volumetrics-design.md` | 部分现行 | 雾、体积光、渲染缩放仍有效；天空/太阳/环境光与天气共享参数由 12-13 重构。 |
| `specs/2026-12-08-flint-hafting-design.md` | 已废弃 | 依赖打制、碎石和空手开局；12-13 恢复木 → 石 → 铁并移除打制。 |
| `specs/2026-12-08-hanabi-particles-design.md` | 现行 | Hanabi 粒子系统。 |
| `specs/2026-12-08-shader-settings-postprocess-design.md` | 部分现行 | 光影选项与档位体系仍有效。经典模式总开关由 12-10 加入，光照与天气由 12-13 调整。抗锯齿与 HDR 的画面切换时机见 `specs/2026-12-18-live-camera-format-design.md`。 |
| `specs/2026-12-09-lighting-ambient-design.md` | 部分现行 | 环境光、手持光、软阴影、SSAO、彩色光仍有效；统一太阳/天气与体素光照由 12-13 重构。 |
| `specs/2026-12-09-water-optics-design.md` | 现行 | 水体光学；12-14 `water-surface-polish` 在其上增加急流/水帘/落水点。 |
| `specs/2026-12-09-ysm-player-model-design.md` | 现行 | YSM 核心；后续子项目 2–6 扩展。 |
| `specs/2026-12-10-classic-mode-design.md` | 部分现行 | 经典开关仍有效，敲石已于 12-13 移除。经典模式的固定材质色回退见 `specs/2026-12-15-harvested-block-appearance-design.md`。 |
| `specs/2026-12-10-performance-design.md` | 历史 | 性能优化实测记录；帧时间数据是当时基线，方法仍可参考。 |
| `specs/2026-12-10-ysm-library-roulette-design.md` | 现行 | YSM 模型库、选择界面与动画轮盘。 |
| `specs/2026-12-10-ysm-physics-design.md` | 现行 | YSM 一阶/二阶物理。 |
| `specs/2026-12-11-multiplayer-master-design.md` | 部分现行 | 多人架构和存档布局仍有效，旧时钟与敲石已于 12-13 取代。权威放置和覆盖增量见 `specs/2026-12-15-harvested-block-appearance-design.md`。协议 19 和私有入包事件见 `specs/2026-12-15-pickup-receipts-design.md`。握手摘要的地形修订校验见 `specs/2026-12-15-dismantlable-ruins-design.md`。协议 20 见 `specs/2026-12-15-interactive-wildlife-design.md`，存档格式 7 见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 9 节。 |
| `specs/2026-12-11-ysm-community-compat-design.md` | 现行 | YSM 社区模型兼容。 |
| `specs/2026-12-11-ysm-controllers-design.md` | 部分现行 | 控制器与声音事件顺序保留。脚步、落地在播放层与默认音效去重，见 `specs/2026-12-15-material-sounds-design.md`。模型声音属子项目 6。 |
| `specs/2026-12-13-infinite-landscape-design.md` | 部分现行 | 区域地形、天气、光照和树木生成仍有效。天然树干与树材采收见 `specs/2026-12-15-harvested-block-appearance-design.md`。近景镜像的展示范围见 `specs/2026-12-15-explored-minimap-design.md`。当时的地形修订 12、采样外沿和整址净空见 `specs/2026-12-15-dismantlable-ruins-design.md`。修订 13 已替换单一地下原石、河床与海滩用材和洞底矿簇，新增散石并改变铁器进度，见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 1、3–7 节。世界高度、海平面与起伏尺度由 `specs/2026-12-18-compact-world-height-design.md` 取代。 |
| `specs/2026-12-14-distant-weather-design.md` | 部分现行 | 11×11 天气窗口实际使用协议 17，地标已占用 16。协议 18 新增的水下覆盖写入见 `specs/2026-12-15-harvested-block-appearance-design.md`。 |
| `specs/2026-12-14-sharper-horizon-design.md` | 部分现行 | 远景与玩家地标差分仍有效。当时的地形修订 12 与天然遗址排除规则见 `specs/2026-12-15-dismantlable-ruins-design.md`。修订 13 的裸岩分层、砂砾和矿石母岩见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 8.2 节。地表取色与交接见 `specs/2026-12-16-horizon-handover-design.md`。 |
| `specs/2026-12-14-tree-hangings-design.md` | 部分现行 | 挂饰选择与承托不变。当时的地形修订 12 和遗址避让范围见 `specs/2026-12-15-dismantlable-ruins-design.md`。 |
| `specs/2026-12-14-water-surface-polish-design.md` | 部分现行 | 急流、水帘与落水点仍有效；环境声范围由 `specs/2026-12-15-water-audio-design.md` 扩展。 |
| `specs/2026-12-15-dismantlable-ruins-design.md` | 部分现行 | 当时基线为地形修订 12。十种布局按种子、群系、河岸和地势选址，足迹最大 11×11，最高 7 层。含八种子分布和跨区复验坐标。旧世界拒绝打开并保留原档，握手摘要包含地形修订号和布局。协议 20 见 `specs/2026-12-15-interactive-wildlife-design.md`，存档格式 7 见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 9 节。修订 13 的地基检查、干砂砾桥岸、线索避让和采样外沿见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 5.3、7.2 节。 |
| `specs/2026-12-15-explored-minimap-design.md` | 部分现行 | 展示本次连接探索的地表、本人朝向和已同步的附近动物。第 5 节规定图标槽位绑定、裁剪、缩放对齐和无资产服务时的显示方式，只有地表保留历史。修订 13 已将第 4、5 节中统一的石矿灰色改为按岩种着色，见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 8.2 节。 |
| `specs/2026-12-15-harvested-block-appearance-design.md` | 部分现行 | 第 2 节为旧版审计。按所在地染色、三种顶饰、17 种带皮木与树叶模型、代表株型与放置方向。第 4.4 节的共享叶纹回退已由 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 2.3 节的分页取代。第 6 节规定按可见模型选取、单独采收水草、标记物种回种及同格联机采收计时失效规则。协议 19 见 `specs/2026-12-15-pickup-receipts-design.md`，水下覆盖写入仍有效。当时的地形修订 12 与遗址用材见 `specs/2026-12-15-dismantlable-ruins-design.md`。协议 20 见 `specs/2026-12-15-interactive-wildlife-design.md`，存档格式 7 见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 9 节。修订 13 已替换天然原石、砂砾与洞底煤铁晶簇，采收、配方和进度变化见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 1–4、8.1 节。 |
| `specs/2026-12-15-interactive-wildlife-design.md` | 部分现行 | 第 1 节的小地图限制由 `specs/2026-12-15-explored-minimap-design.md` 第 5 节取代。第 6 节的格式 6 基线已由 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 9 节的格式 7 取代。出生、行为、喂食、引领、骨骼动画、协议 20 的剩余冷却和休眠次序仍有效。 |
| `specs/2026-12-15-material-sounds-design.md` | 现行 | 四类材质、五种动作、模型去重与本人的可靠采建回执。 |
| `specs/2026-12-15-pickup-receipts-design.md` | 部分现行 | 协议 19 的私有拾取回执和合并显示不变。地形修订与握手摘要由 `specs/2026-12-15-dismantlable-ruins-design.md` 更新。协议 20 见 `specs/2026-12-15-interactive-wildlife-design.md`，存档格式 7 见 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 9 节。 |
| `specs/2026-12-15-volume-settings-design.md` | 现行 | 本机声音子页、四项线性音量、静音与实时混音。偏好独立于协议、存档与地形版本。 |
| `specs/2026-12-15-water-audio-design.md` | 现行 | 溪流、河道、水帘和瀑布落点的客户端空间环境声。 |
| `specs/2026-12-16-geology-and-ore-veins-design.md` | 部分现行 | 已实施。地形修订 13，存档格式 7，联机协议 20。第 9 节规定检查点区域清单与冷启动校验。纹理分页、岩层、矿脉、地表线索、采收、存档与握手以此为准。第 10 节给出八种子统计、双端回归、性能和实机验收方法。仅第 2、8.2 节的远景代表色用法由 `specs/2026-12-16-horizon-handover-design.md` 取代。世界 Y 范围、海平面、第 3.1 节海拔门槛、第 3.2–3.3 节层厚、第 4 节矿窗与深度带、第 6.1 节线索深度由 `specs/2026-12-18-compact-world-height-design.md` 取代。 |
| `specs/2026-12-16-horizon-handover-design.md` | 现行 | 地表跨页取色、动画周期均色和暗岩色斑。近景与地标按同一射线与原方块面裁切，灯窗扩张不改交接面，边界内渐变台阶光照。跨批次只扫描共有平面，跨原点对齐分割点并保留真实深度。地标按源网格内容认证，显隐复用批内结果，原地编辑当帧生效。地标更新后，覆盖与分边不变的树冠可继续使用原绘制网格。停用视图释放单采样运动绑定。验收坐标已按修订 14 更新。 |
| `specs/2026-12-18-compact-world-height-design.md` | 现行 | 已实施。世界 Y 收为 0…1023，天然内容限 0…511，海平面 128，山顶约 390。地上按 k=0.6、地下按 u=0.5 重调起伏、群系、洞穴、层厚与 30 个矿窗。实施后为地形修订 14、存档格式 8、联机协议 21，并取代 `specs/2026-12-16-geology-and-ore-veins-design.md` 与 `specs/2026-12-13-infinite-landscape-design.md` 中的高度相关数值。 |
| `specs/2026-12-18-live-camera-format-design.md` | 现行 | 异步准备 MSAA、HDR 与 TAA 管线，保持场景实时更新，按相机切换并回收临时视图。 |

## 实施计划（plans）

> 实施计划是一次性执行记录；即使功能仍现行，计划本身也只作为历史实现背景。

| 文档 | 状态 | 关系 / 备注 |
| --- | --- | --- |
| `plans/2026-11-28-voxel-engine-phase1.md` | 历史 | 一期实施记录；地形、渲染、crate 结构已被后续取代。 |
| `plans/2026-11-29-block-models-states-behaviors.md` | 历史 | 已完成。 |
| `plans/2026-11-29-compressed-vertices.md` | 已被取代 | 已执行；顶点格式后被 12-02 打包顶点取代。 |
| `plans/2026-11-29-content-json-namespaces.md` | 历史 | 已完成。 |
| `plans/2026-11-29-greedy-meshing.md` | 历史 | 已完成，机制仍在。 |
| `plans/2026-11-30-inventory-drag.md` | 历史 | 已完成。 |
| `plans/2026-11-30-static-water.md` | 已被取代 | 已执行；被 12-04 水体/流动取代。 |
| `plans/2026-11-30-survival-inventory.md` | 历史 | 已完成。 |
| `plans/2026-12-01-biomes-and-watersheds.md` | 已被取代 | 已执行；有限世界/流域实现被 12-13 取代。 |
| `plans/2026-12-01-single-chest.md` | 历史 | 已完成；持久化和首箱后续扩展。 |
| `plans/2026-12-02-packed-vertices.md` | 历史 | 已完成，现行顶点格式。 |
| `plans/2026-12-02-player-avatar.md` | 已被取代 | 已执行；被 12-07 骨骼、12-09 YSM 取代。 |
| `plans/2026-12-03-stone-pickaxe-item.md` | 历史 | 已实现；本计划“不提供开局石镐”与同名 spec 第 5 行冲突，最终以 12-13 的木 → 石 → 铁流程为准。 |
| `plans/2026-12-03-vegetation-habitats.md` | 历史 | 已完成；生成被 12-13 重构。 |
| `plans/2026-12-07-knapping.md` | 已废弃 | 功能已由 12-13 移除。 |
| `plans/2026-12-07-loose-stones.md` | 已废弃 | 功能已由 12-13 移除。 |
| `plans/2026-12-07-offhand-slot.md` | 历史 | 已完成，通用副手保留。 |
| `plans/2026-12-07-vs-style-player-rig.md` | 已被取代 | 已执行；被 12-09 YSM 取代。 |
| `plans/2026-12-08-atmosphere-fog-volumetrics.md` | 历史 | 已完成；部分参数/天空光照由 12-13 调整。 |
| `plans/2026-12-08-hanabi-particles.md` | 历史 | 已完成。 |
| `plans/2026-12-08-shader-settings-postprocess.md` | 历史 | 已完成；经典模式与 12-13 调整见 specs。 |
| `plans/2026-12-09-lighting-ambient.md` | 历史 | 已完成；部分光照参数由 12-13 调整。 |
| `plans/2026-12-09-water-optics.md` | 历史 | 已完成。 |
| `plans/2026-12-09-ysm-player-model.md` | 历史 | 已完成。 |
| `plans/2026-12-10-classic-mode.md` | 历史 | 已完成。 |
| `plans/2026-12-10-ysm-library-roulette.md` | 历史 | 已完成。 |
| `plans/2026-12-10-ysm-physics.md` | 历史 | 已完成。 |
| `plans/2026-12-11-multiplayer-m1.md` | 历史 | 已完成；架构仍有效。 |
| `plans/2026-12-11-multiplayer-m2.md` | 历史 | 已完成；64 Hz 预测/20 Hz 同步已被 12-13 的 30 TPS 取代。 |
| `plans/2026-12-11-multiplayer-m3.md` | 历史 | 已完成；敲石会话已被 12-13 移除，检查点持久化仍有效。 |
| `plans/2026-12-11-multiplayer-m4.md` | 历史 | 已完成；YSM 分发与同步仍有效。 |
| `plans/2026-12-11-ysm-community-compat.md` | 历史 | 已完成。 |
| `plans/2026-12-11-ysm-controllers.md` | 历史 | 已完成（含 1 个未勾选项）；子项目编号说明见 spec。 |
| `plans/2026-12-16-geology-and-ore-veins.md` | 历史 | 已完成。计划中的修订 12（`6d395cd9`）是当时的基线，交付为修订 13。任务 9 的存档格式 6 已由 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 9 节的格式 7 区域清单取代。任务 4 的硫磺初值和任务 10 的深硫磺补样要求已由 `specs/2026-12-16-geology-and-ore-veins-design.md` 第 3.2、4.3、10.2 节的喷出岩普通窗（中心地面下 20–60 格）取代。 |
| `plans/2026-12-18-compact-world-height.md` | 历史 | 已完成。实施 `specs/2026-12-18-compact-world-height-design.md`：修订 13 对照采样、世界边界、地上与地下重调、版本号与基线、性能与实机验收，共六个任务。 |

## 维护规则

新增、修改、废弃或取代任何 spec/plan 时，必须在同一次变更中更新本索引；具体规则见根目录 `AGENTS.md` 的 Documentation 章节。
