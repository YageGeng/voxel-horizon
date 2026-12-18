# Voxel Horizon 多人游戏定稿设计规格书（Master Spec）

> 部分现行。多人架构和存档布局仍有效，旧时钟与敲石已于 12-13 取代。权威放置和覆盖增量见[采集外观与放置朝向](2026-12-15-harvested-block-appearance-design.md)。协议 19 和私有入包事件见[拾取回执](2026-12-15-pickup-receipts-design.md)。握手摘要的地形修订校验见[可拆小遗址](2026-12-15-dismantlable-ruins-design.md)。协议 20 见[可交互野生动物](2026-12-15-interactive-wildlife-design.md)，存档格式 7 见[地质分区、岩层与矿脉](2026-12-16-geology-and-ore-veins-design.md)第 9 节。

> 基于两份独立调研（Antigravity + Codex `gpt-6.2-astra` High）与已确认的产品决策整理，作为 M0–M4 实施的唯一权威基准。

---

## 1. 已锁定产品与架构决策

| 决策项 | 锁定结论 | 直接架构收益 |
| :--- | :--- | :--- |
| **联机形态** | 单人本地集成服 + 局域网/IP 直连 + 独立专用服（`voxel-server`），传输层用 **Quinn (QUIC)**；预留薄 `Transport` trait 供后期扩展 `iroh` 好友房间码 | 零中继成本、QUIC 原生多路流解决 32³ 区块队头阻塞、不受 Bevy 版本耦合 |
| **规模与安全** | 2–16 人熟人小服，服务端严格权威（防刷物品、并发箱炉安全、交互距离/碰撞校验），轻量身份标识（客户端本地持久化稳定 `PlayerId` + 昵称） | 无需账号服务器/OAuth，又能用稳定 `PlayerId` 绑定存档与防重名 |
| **YSM 模型策略** | **仅限服务端预装的 YSM 包**，禁止客户端上传；客户端按 `pack_hash` 命中本地缓存或从服务端只读拉取，下载中用内置 `default` 占位 | 彻底消除客户端上传攻击面、配额管理与恶意包审核，逻辑极简 |
| **存档格式** | **不兼容旧单人存档**，直接启用全新多人存档格式（世界级 `spawn`/`starter_chest` 归 `level.json`，玩家归 `players/<id>.json`，跨文件一致 `checkpoint`） | 零历史包袱、零一次性迁移分支、从第一天起杜绝“跨文件搬运断电刷物品” |

---

## 2. 目标 Workspace 分层与新增 Crate

在现有 18 个 Crate 基础上，按里程碑逐步演进新增 4 个边界清晰的 Crate：

```mermaid
flowchart TD
    subgraph Pure["纯 Rust 底层（零 Bevy）"]
        Core["voxel-core / block / chunk / physics / mesh / worldgen / inventory / ysm"]
        Proto["voxel-protocol（NEW：稳定 ID、命令/回执/快照、Postcard 版本化信封、区块网络编码）"]
    end

    subgraph Sim["无头模拟与网络（仅最小 Bevy ECS/Time/Tasks，零 GPU/Window/Audio）"]
        WorldSim["voxel-world（无头权威世界模拟与存档，零 GPU）"]
        Net["voxel-net（NEW：Transport trait + LocalChannel + Quinn QUIC）"]
        ServerBin["voxel-server（NEW：独立无头专用服可执行文件）"]
    end

    subgraph Client["客户端（Bevy 渲染/音频/UI）"]
        WorldView["voxel-scene（客户端世界表现：网格/光照/可见性/天空/雾/掉落物视觉）"]
        Player["voxel-player（LocalPlayer 输入、预测/校正、HUD、背包 UI）"]
        Avatar["voxel-avatar（多玩家独立 YSM 骨骼、材质缓存、轮盘）"]
        Game["voxel-game（客户端入口 + 同进程集成权威服启动器）"]
    end

    Core --> Proto
    Core --> WorldSim
    Proto --> Net
    WorldSim --> ServerBin
    Net --> ServerBin
    WorldSim --> WorldView
    Net --> Game
    WorldView --> Game
    Player --> Game
    Avatar --> Game
```

### 关键架构约束
- **双独立 Bevy `World`（同进程集成模式）**：单人/房主模式下，客户端与集成服务端运行在各自独立的 `App` / `World` 中，通过有界内存通道传递完全相同的 `voxel-protocol` 消息（可共享不可变 `Arc<BlockRegistry>` 等只读内容数据），绝不共享可变 ECS 状态。
- **固定时钟显式化**：显式固定物理步进 **64 Hz**、世界逻辑 tick **20 Hz**（50 ms）、流体更新 **250 ms**、服务端运动快照默认 **20 Hz**，双端共享同一量化输入与 `voxel-physics` 步进函数。
- **零 GPU 依赖验收**：`cargo tree -p voxel-server` 严禁出现 `wgpu`、`bevy_render`、`bevy_winit`、`bevy_ui`、`bevy_audio`、`bevy_hanabi`。

---

## 3. 核心协议与同步设计要点

1. **QUIC 通道划分**：
   - **Reliable Control Stream**：握手（协议版本、内容摘要、会话 `BlockId`/`Item` 校验、服务端允许的 YSM 包列表）、方块交互命令/回执、容器事务、敲石、昼夜校时、聊天；
   - **Independent Unidirectional Streams（受限并发）**：32³ 区块基线快照（带 `epoch`、`rev`、压缩算法与原始长度上限）、列级 biome tint 数据、服务端预装 YSM 包只读下载；
   - **Unreliable Datagrams**：客户端高频输入帧（冗余携带最近数帧防丢包）、20 Hz 玩家与活跃掉落物位姿快照、高频远端动画状态。
2. **区块竞态与优先级（应对 32³ × 6,924 候选块）**：
   - 兴趣计算优先下发**玩家脚下碰撞区 → 邻近垂直层 → 可见列**，并按单连接在途字节/压缩任务数限流；
   - `VoxelWorld::apply_changes` 作为唯一增量发射源，维护每区块 `rev` 与有界编辑日志；后台抓拍 `Arc<Chunk> + rev` 编码基线，客户端仅在 `base_rev == installed_rev` 时应用增量，断档只重取该单块。
3. **全新多人存档（无旧兼容）**：
   - `level.json`：世界名称、种子、昼夜 `DayTime`、世界唯一 `spawn` 坐标与 `starter_chest` 状态；
   - `players/<player-id>.json`：位置、速度、朝向、热栏、背包、手持/合成格退回策略、选定 YSM 外观；
   - `checkpoint.json`：按提交代次原子发布区块/块实体/实体/玩家变更清单，断电恢复取最后完整代次，彻底杜绝跨文件刷装备。
4. **YSM 多玩家隔离（必须先修的 4 处串扰）**：
   - 消除 `library.rs:392` 换装清空所有 wearer；
   - 材质按 `(pack_hash, texture_id)` 不可变缓存，消除 `assets.rs:117` 原地修改共享材质导致全员变色；
   - `HeldHands` 缓存下沉为每个 `AvatarRoot` 实体独立组件（修复 `rig.rs:268` 循环外计算）；
   - `roulette.rs:730` 与第一人称手臂绑定 `LocalPlayer` 实体。

---

## 4. 分阶段实施路线图（M0 → M4）

### M0：去单例化、YSM 串扰修复、无头模拟剥离与新存档格式（纯单人重构，零网络代码）
- **M0-A（玩家与 Avatar 去单例化）**：
  - 引入 `LocalPlayer` 标记组件与稳定 `PlayerId`；
  - 将 `Inventory`、`HotbarSelection`、`HandSwing`、`HandGesture`、`ArmsOverride`、`OffHandTaken`、`Mining`、`Knapping`、`ExtraLock` 改造为挂在玩家/Avatar 实体上的 `Component`；
  - 修复 `MoveIntent::read`（仅写 `LocalPlayer`）与 YSM 4 处多实例串扰（`library.rs`、`assets.rs`、`rig.rs`、`roulette.rs`）；
  - 启用全新多人存档布局（`level.json` 接管 `spawn`/`starter_chest`，玩家改存 `players/<id>.json`，移除旧 `player.json` 兼容）。
- **M0-B（无头模拟剥离）**：
  - 从 `voxel-assets` 抽离无纹理/无音频的纯规则内容装配路径；
  - 从 `voxel-world` 剥离客户端表现层至 `voxel-scene`，让 `voxel-world` 成为零 `voxel-render`/GPU 依赖的纯无头世界模拟 crate（含多锚点区块驻留、`apply_changes` 增量事件、`BlockEntities`、流体、熔炉、掉落物物理与存档），并清理不再需要渲染层的 crate 对 `voxel-scene` 的多余依赖；
  - 验收：无 GPU/无窗口的 headless 集成测试能加载真实内容包、生成并编辑区块、模拟 2 名逻辑玩家并发交互并落盘，且现有 1,134 项测试全绿。

### M1：协议层、双 `World` 集成服与独立 `voxel-server`（双人同世界 MVP）
- 新增 `voxel-protocol`（零 Bevy，`Postcard` 版本化信封 + `ChunkSnapshot`/`ChunkDelta` 编解码与压缩实测）；
- 新增 `voxel-net`（`Transport` trait + 有界内存通道 `LocalChannel` + `Quinn` QUIC 传输）；
- 新增 `voxel-server` 无头可执行文件；
- 客户端接入双 `World` 集成模式 + 标题页新增“多人游戏（输入地址联机）”与“对局域网开放”；
- 验收：2 名客户端连入同一服务器，分居不同区域各自加载地形，会合后互见位置且实时同步区块加载/卸载不互相踢出。

### M2：移动预测校正、权威挖掘/放置、流体与昼夜同步
- 64 Hz 客户端输入帧 + 预测缓冲 + 20 Hz 权威快照平滑校正；远端玩家插值；
- 权威挖掘计时/放置占用校验（校验所有在线玩家与掉落物）+ `ChunkDelta` 实时广播；
- 流体、昼夜时钟同步与 100 ms RTT / 2% 丢包模拟验收。

### M3：并发容器、掉落物、敲石与一致持久化
- 服务端权威 `ContainerMenu` 会话（箱子/熔炉/工作台多开并发同步 + `BlockEntityId` 代次失效踢出）；
- 掉落物稳定 `NetEntityId` 同步与争抢裁决；敲石服务端会话与断线结算；
- 跨文件原子 `checkpoint` 持久化与“拿走箱子唯一物品即强退”恢复测试。

### M4：YSM 多人外观与动作同步、预装包只读分发、压测与扩展
- 服务端预装 YSM 包清单通告 + 按 `pack_hash` 只读按需下发 + 客户端本地缓存与 `default` 占位；
- 远端玩家 `EntityState`、主副手装备、轮盘动作起始 tick、允许公开的配置表单与空间音效同步；
- 多人分散探索/集中建造的 tick p95/p99 与带宽压测；后续按需在 `Transport` trait 上平滑扩展 `iroh` 好友房间码。
