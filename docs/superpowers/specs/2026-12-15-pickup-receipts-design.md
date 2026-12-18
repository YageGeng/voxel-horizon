# 只给拾取者的入包回执

地上一叠有 8 个橡树原木，背包只能装 3 个。玩家看到图标和“+3 橡树原木”，地上还剩 5 个。旁边的人只有拿到余下的物品时才会看到自己的数量。短时间拾取同一物品，原来那一行直接加数。

> 2026-12-15 部分现行。协议 19 引入的拾取回执仍有效。地形版本与握手摘要见[可拆小遗址](2026-12-15-dismantlable-ruins-design.md)。物品外观和树材名称遵循[采集外观与放置朝向](2026-12-15-harvested-block-appearance-design.md)。与[已探索地表小地图](2026-12-15-explored-minimap-design.md)共用游戏界面和退出时机。协议 20 见[可交互野生动物](2026-12-15-interactive-wildlife-design.md)，存档格式 7 见[地质分区、岩层与矿脉](2026-12-16-geology-and-ore-veins-design.md)第 9 节。

## 1. 范围与现有入口

- 只报告地面掉落堆实际转入玩家主背包或快捷栏的正数。合成、烧炼、箱子转移、开局发放、主副手交换、整理、回档、登录时装载库存均不发。自己丢下再真实捡回仍是一次拾取。无公共广播、战利品日志、物品来源标记或附加音效。
- `crates/voxel-server/src/lib.rs` 在 `FixedUpdate`、`DropStep` 与 `ServerPlayer::simulate` 后运行 `crates/voxel-server/src/drops.rs` 的 `DropPickup::resolve`。按连接号排序，先跳过放不下的人，命中后每个掉落堆本刻只交给一人，每名获胜者先收到一次 `InventorySync`，再收到一次 `PickupReceipt`。
- `crates/voxel-world/src/drops/mod.rs` 的 `DroppedItem::collect_within` 返回实际转入的 `u8` 数量，改变地上剩余量并施加 0.4 秒重试延迟。`crates/voxel-inventory/src/stack.rs` 的 `ItemStack::stacks_with` 同时比较物品和组件。沿用 1.4 格身体距离、原调用范围、合堆、冷却、仲裁和销毁顺序。
- 正式单机、局域网和专用服共用以上路径。无 `RemoteWorld` 的独立场景在 `crates/voxel-player/src/inventory.rs` 的 `Inventory::pick_up` 就地收集，同样只在本地玩家实际转入后发显示事件。现有 `InventoryFull` 可与部分成功共存，不为其另加网络语义。

## 2. 同一事务的数量与收件人

1. 在调用 `collect_within` **之前**保留已读出的 `stack`。只调用一次，以其返回值 `moved` 作为唯一数量。0 跳过。整叠入包后原实体数量可能已为 0，不能拿它作合法物品描述。不要按掉落消失、投掷者、方块掉落表或两次背包差分猜测。
2. `PickupBatch` 复用本刻接收表的容量。键为 `(ConnectionId, anchor)`，值为按首次遇到顺序收集的条目。用 `WireItemStack` 提取注册号与累计磨损，以 `(item, durability)` 聚合，等价于 `stacks_with`。同种不同磨损分行，同树种同状态在不同群系获取可合并。计数用 `u16` 受检累加。不要受单槽堆数限制，无需改 `ItemStack.count`。
3. 汇总后复核连接仍指向同一玩家实体。对每名实际接收者，把现有 `inventory_sync()` 和一条私有 `PickupReceipt` 依次放入该 `peer.controls`。没有拾取不发空消息，不发额外全量背包，不等待下一次掉落物广播。`crates/voxel-server/src/sessions/controls.rs` 已按 FIFO 重试 `Full`，成功才出队，回执是事件，不走可替换天气槽。断开连接即丢弃该会话未发回执，物品结算不回滚。
4. 每次成功插入都占用或增加 36 个可入包格之一，本轮收集过程不向外移出物品。因而单人单刻最多 36 种不同键，总数最多 `36 × u8::MAX = 9180`，默认包通常低得多。超过上限说明收集阶段的前提已变，测试必须暴露，不以截断、饱和或伪造第二叠来掩盖。

## 3. 线格式与客户端

| 位置 | 约定 |
| --- | --- |
| `crates/voxel-protocol/src/messages.rs` | 追加 `ControlS2C::PickupReceipt { server_tick: Tick, entries: Vec<PickupLine> }`。`PickupLine { item: u16, durability: Option<u16>, count: u16 }`。耐久字段沿用 `WireItemStack` 的累计磨损语义。连接就是收件人，无玩家名、文案、图标、掉落实体 ID 或坐标。 |
| `crates/voxel-protocol/src/frame.rs` | `WireMessage::validate` 要求 1–36 项，物品号和数量非零，总数 ≤9180，同一 `(item,durability)` 不重复。沿用 64 KiB 控制帧限额与本地/QUIC 相同校验。禁止借放宽正常物品堆校验支持汇总。 |
| `crates/voxel-game/src/net/session/mod.rs`、`crates/voxel-game/src/net/session/possessions.rs` | `Welcome` 之后交给 `Possessions::control`。用 `Items.0.by_id` 核对耐久是否适用，以数量 1 的 `WireItemStack` 复用 `Possessions::resolve` 验证组件，并在确认单槽上限非零后，用扩大整数验证各行 `ceil(count / max_stack_size)` 之和 ≤36。整帧验证后才发布，非法物品沿现有无效堆叠错误路径处理。本消息永不修改背包。 |
| `crates/voxel-player/src/inventory.rs`、`crates/voxel-player/src/hud/pickup.rs` | `Pickup` 仅持有本地物品、组件和数量。`PickupFeed` 维护有界列表。`game` 负责协议到消息的转换，`player` 无需依赖 `protocol` 或 `server`。沿 `InventoryHud::spawn` 创建并随游戏退出销毁。 |

- `server_tick` 来自 `crates/voxel-server/src/player.rs` 中每个模拟步递增的 `sessions.tick`。一名接收人一刻最多一份。每个连接的 `PickupInbox` 单独记最近接受的回执刻，重复或更早的回执无效。不要与姿态报文的 `last_tick` 比较，数据报可能先到。可靠重发只交付一次。重连创建新状态，不回放历史。
- `Possessions.pending` 只保存最新库存，同帧多份回执不能被它覆盖。按接收顺序独立缓冲，在本地玩家生成并由 `apply_inventory` 落实最新库存后，按序发出本地消息。加载阶段尚未生成玩家时最多保留 16 个显示键，先合并同键，超限按最旧淘汰，超过 3 秒直接丢弃。关闭或取消连接清空缓冲与水位。无界面测试可消费消息而无需图标资源。
- **兼容**　`crates/voxel-protocol/src/lib.rs` 的 `PROTOCOL_VERSION` 由 18 升至 19，双端同时升级，解码时显式拒绝旧版。存档格式 5、地形修订 10 和玩法摘要不变。回执不进检查点，重连只恢复物品。

## 4. 界面与本地化

- 不新增图片、模型或字体。在屏幕右下距右边 18、距底 112 逻辑像素处向上排，最大宽度取 300 和视口宽 35% 中较小值。最多 4 行，每行 32 高、间隔 4、24×24 最近邻物品图标、15 号正文。复用 `crates/voxel-ui/src/theme.rs` 的 `popup`、正文和强调色，数量带明确加号，不能仅靠颜色。`PickupCaption::fit` 按字体排版后的字形簇测量，用省略号收起长名称的尾部，保留开头的数量。`Pickable::IGNORE`，层级低于菜单。避免遮挡底部快捷栏、中央“背包已满”、上方小地图与视角提示。
- `crates/voxel-player/src/hud/slot.rs` 的 `SlotIcons::get`、`InventoryTint` 负责当前位置染色和经典回退。名称沿 `crates/voxel-player/src/hud/preview.rs` 的 `Translations::name_of`，变更语言、字体、群系时重绘在场行。无图标仍显示文字，缺译名回退注册表名称。物品按回执识别，`oak_log` 显示“+3 Oak Log / +3 橡树原木”，天然树干原本掉出的 `oak_wood` 应显示“+3 Oak Wood / +3 橡树带皮木”。
- `assets/content/assets/horizon/lang/zh_cn.json` 和 `assets/content/assets/horizon/lang/en_us.json` 采用同键 `hud.pickup`，模板均为 `+%s %s`，顺次替换一次数量和一次名称。无额外英文复数推断。计数累加使用 `u32`，保留组件作键，耐久不同的工具独立显示。
- 用 `Time<Real>`。同键距上次接收 ≤0.8 秒时累加并移至最下方，超窗新建。静留 2.2 秒，末 0.6 秒渐隐，2.8 秒删除。16 个键只用于上一节的加载缓冲。HUD 就绪后按序应用，显示列表只留 4 行，超过时移除最早更新的一行，最新变化始终可见。开菜单或旁观时隐藏，时间照走，过时不补播。翻译或群系刷新不续期。高峰允许替换旧提示，库存与服务端计数必须完整。

## 5. 预算与验证

- 空刻不为回执和图标分配内存。每名接收者每刻最多新增一条可靠控制消息。慢连接沿用 512 条可靠事件上限。协议测试覆盖 36 行含帧头小于 512 字节、数量 256、空行、重复键、零值、超量、非法输入与旧版本拒绝。
- `voxel-server/tests/multiplayer/authority.rs` 用真实进程内和 QUIC 连接争抢 8 个原木，第一人获得 3 个，冷却后全满的第一人被跳过，第二人获得余下 5 个。同刻跨槽与不同磨损分别核对。`pickup_backpressure_preserves_pairs` 在一帧容量的传输队列上验证重试顺序。
- `voxel-game/tests/multiplayer/{replication,acceptance}.rs` 覆盖同帧多刻、回执去重、姿态报文超前、非法耐久、库存容量、加载缓存、重连、丢出后被另一人拾取及箱子快速转移。`voxel-player/tests/interaction.rs` 验证独立场景只报告实际入包数。
- `cargo test --release -p voxel-server --lib pickup_arbitration_pressure -- --ignored --nocapture` 计时 16 人争抢 256 堆的完整结算和延迟销毁，报告每人积压峰值。新增服务端 CPU P95 目标为每刻 0.3 毫秒以内。
- `cargo test -p voxel-player --test hud_gpu -- --ignored --nocapture` 在离屏目标比较快捷栏、回执中的实际不透明图标颜色，并验证长译名。`agent-desktop` 在私有虚拟 Wayland 会话运行两个客户端，分别核对单次、三位数合并、部分拾取、四行、淡出、切换语言和菜单遮挡。1280×720 和 1920×1080 均以服务端背包和地面余量为准。
