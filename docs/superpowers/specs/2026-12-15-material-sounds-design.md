# 脚步、落地与采建的材质声

穿过草地踏上木桥，脚下的沙沙声换成中空的木音。跳到石阶上只听到一次落地。挖掘中的轻击、真正拆下一块石头的碎响、重新安放它的短促碰撞各有不同。网络拒绝操作时不会用成功声误导玩家。

> 2026-12-15 现行。共用[分组音量](2026-12-15-volume-settings-design.md)与[水声](2026-12-15-water-audio-design.md)的客户端混音器。

## 1. 范围和责任

- 四种材质覆盖五种动作。自己和邻近可见玩家按真实运动表现脚步与落地。本人采建的轻击表示正在尝试，拆除、放置只认实际提交。现有协议没有旁人操作的成功凭证，首版不给旁人的挥手、整列安装或增量编辑配成功声。没有动物叫声、受伤声、入水声、脚印、音乐编排和重复的水流循环。
- `crates/voxel-game/src/lib.rs` 安装 `MaterialAudioPlugin`。`material_sounds/surface.rs` 在方块注册表变化时编译材质表，`gait.rs` 采集运动，`mod.rs` 汇合命中和提交事件、按优先级播放。游戏层将已有的 `voxel-block` 工作区依赖由开发依赖提升为普通依赖。物理、方块规则和服务端不依赖音频。
- `voxel-player` 的 `Mining::update` 已按 `Damage::InProgress(_, chips)` 节拍派发 `voxel_scene::MiningDebris::Hit`。只监听这一次命中，不监听 `Chips` 和 `Break`，也不依赖粒子插件。独立模式的 `MinedBlock::commit` 与 `Target::place_block` 分别只在 `mine_block_if → Ok(Some(_))` 和 `place_if → Ok(true)` 时派发一次 `BlockCommitted`。联网模式由客户端回执队列派发同一事件。
- `crates/voxel-audio/src/playback.rs` 的 `AudioPlayback::play`、`SoundRequest` 和 `crates/voxel-audio/src/binaural/mod.rs` 的点声源负责播放与衰减。全部用 `SoundBus::Effects`、`SoundPosition::World`、`looping=false`。复用主音量和音效组。音频库仍只依赖已有资产与核心层，不查世界。
- 默认包音频由 `crates/voxel-assets/src/sound/mod.rs` 的 `SoundBank` 选变体，`SoundClip` 缓存短 PCM。仅修改表现和本地事件，无新增网络帧、存档字段、地形修订、玩法摘要或服务端音频依赖。单机正式入口和远程联机共用权威分支。

## 2. 从运动到声音

1. **本机每固定刻一次。** `crates/voxel-player/src/physics.rs` 与 `crates/voxel-game/src/net/prediction.rs` 分别在独立模式和权威模式推进 `PlayerSet::Physics`。在该组前取本步接地、入水和竖向速度，组后用 `PhysicsPos.curr - prev` 的 XZ 长度累积真实路程。只在正常固定刻采集。`PlayerMotion::step`、`PredictionBuffer::step`、`reconcile`、插值偏移和相机移动本身不出声。修正改变了步前位置或接地状态时重置可疑的腾空记录，修正本身不算路程。
2. **节拍。** 仅连续接地、干燥、实际水平速度 ≥0.35 格/秒时累积。步行每 1.65 格一次，冲刺每 1.85 格一次，减去阈值保留余数。停步 0.25 秒、离地、入水、换世界、失去脚下区块或单刻横移超过 0.5 格就清零。首次采样只建立基线。地面行走时每人两次脚步至少隔 0.16 秒，积压不补放。转视角、贴墙按键、空中移动、自由相机都不计步。
3. **落地优先。** 用干燥腾空至少两刻、下降峰速 ≥3 格/秒、由空中转接地的边沿，按落前峰速从 3 到 12 将播放倍率线性映射到 0.65–1.0。落地清零余距，与脚步互斥，之后 0.16 秒不再触发。修正后需要一次新的连续腾空才能重新武装。小台阶、加载时首次站稳、游泳转上岸不触发。运动常量参考 `crates/voxel-physics/src/player.rs`。
4. **旁人。** 在 `crates/voxel-game/src/net/interpolation.rs` 的 `RemoteInterpolator::update` 后读表现位置、接地、速度和入水标志，按每人独立历史做同一套距离与边沿判断。用速度 ≥5 格/秒推定冲刺，按时长折算腾空条件。首包、重复位置、相隔超过 0.25 秒、位移大于 `6 × Δt + 0.25` 格或离开兴趣范围时重建基线。缺失的腾空不猜测。固定刻与插值两条路径的实体集合互斥。
5. **找支撑面。** 仅在达到事件阈值时查 `crates/voxel-world/src/edit/mod.rs` 的只读 `VoxelReader`。以脚底横向包围盒覆盖的至多 2×2 格，向下检查脚底所在格及其下两格，考虑半砖、栅栏凸出和 `Sweep::SKIN`。取顶面在脚底 ±0.03 格、水平重叠面积最大的实际碰撞盒，平手按格坐标稳定选取。无已知支撑不发声。声音位于接触点上方 0.04 格，采建声位于命中点或已确认目标格中心。距离衰减由点声源的 `1 / max(1, d²)` 计算一次。
6. **模型去重。** `crates/voxel-avatar/src/sound.rs` 的 `AvatarSounds::dispatch` 已在模型采样后播放附着声，默认模型无脚步样本。约定末段名为 `step`、`footstep`、`land` 或匹配下文同类事件的成功播放才算相应提示，允许末段带 `_01` 等数字后缀。由模型插件利用私有 `AvatarOwner` 向游戏层公布玩家、类型和时间。游戏层在模型派发后裁决，保留同一玩家同类最近 120 ms 的记录，同帧优先模型，先播出的默认声也应在该窗口阻止同类模型重复。`voxel-player` 的 `MovementSounds` 组件按玩家分开保存两种动作的最近播放时间，使用同一 `Time<Real>` 时钟。换装、退出、实体移除清空。任意自命名的外部音效无法由文件名可靠推断，保留原声并记录这一限制。

## 3. 确认采建结果

`crates/voxel-server/src/actions.rs` 的 `BlockActions::apply` 为开始挖、结束挖和放置各返回一次 `BlockActionAck { cell, accepted }`，取消无回执。`crates/voxel-server/src/sessions/dispatch.rs` 按可靠控制流顺序派发，放置成功回的是实际落点。`crates/voxel-game/src/net/session/mod.rs` 用会话私有的 `block_receipts::BlockReceipts` 按顺序消费成功与失败回执。

| 可靠请求 | 客户端留存 | 收到一次 ACK 后 |
| --- | --- | --- |
| `StartMining` | 起始格，种类占位 | 始终只出队，不算破坏。 |
| `FinishMining` | 格位、`expected_state`、发送时刻 | 成功且同格才响 `break`。用拆前状态，水草按覆盖层，工具不合格导致无掉落仍可成功拆除。 |
| `PlaceBlock` | 点击格、面、`block_state`、发送时刻 | 成功按 ACK 实际格发 `place`。允许同格替换、覆盖层和相邻面，不能拿支撑块当新材质。 |
| 取消、换栏、菜单、丢弃 | 无 | 无方块回执，不占队列位置。 |

- 在 `crates/voxel-game/src/net/session/outbound.rs` 的 `flush_controls` **实际发送成功**时才把这三类意图压入会话 FIFO。`NetError::Full` 保持原状，重试成功才记一次。所有拒绝也弹出对应头项。队列只弹出头项，按坐标搜索或提前移除超时项会把后续回执错配。超过 2 秒的旧条目只消费不补声。若未匹配、顺序不符或超过 512 项，本会话关闭采建成功声并清空队列，仅警告一次，正常控制流照常工作。断线、新会话清空。
- 轻击 `hit` 沿用现有 200 ms 节拍，每个有效的硬块命中最多一次，按住空位、无目标、瞬破植物不发。拒绝前已经听到的尝试声不得有拆碎尾音。相同帧同格的成功拆除优先于轻击。只有 `break` 和 `place` 表示成功，不用背包变化、粒子、门开关、支撑连锁、流体、区块网格更新或 `TriggerSwing` 推断。

## 4. 合成与文件契约

`python3 tools/soundgen.py` 使用原创合成音，一次生成 5 个既有环境片段和 40 个材质片段。`encode` 的可选输出目录让新文件位于 `material`，原环境调用与种子保持不变。以 Python 3.14.10、FFmpeg n9.1、libvorbis 1.3.7 在两个空目录分别生成，45 个文件的 SHA-256 逐一相同，原包 8 个文件的字节均未变化。

- 唯一清单为 `assets/content/assets/horizon/sounds.json`，保留原 8 个事件，追加 20 个事件，各两个等权文件，共 40 个新片段。动作顺序 `step, land, hit, break, place`，材质顺序 `wood, stone, earth, snow`，变体顺序 `01, 02`。运行时名 `horizon:material.<动作>.<材质>`，清单键去掉命名空间。相对路径 `material/<材质>/<动作>_<变体>`，无扩展名。实文件为 `assets/content/assets/horizon/sounds/material/<材质>/<动作>_<变体>.ogg`。
- 例如 `"material.step.wood": {"sounds":[{"name":"material/wood/step_01","weight":1,"volume":0.42,"pitch":1.0},{"name":"material/wood/step_02","weight":1,"volume":0.42,"pitch":1.0}]}`。变体音调烘入音频，游戏只按权重选择。播放顺序无须跨机器同步。
- 三个顺序索引从 0 起，种子为 `640000 + 100 × 材质索引 + 10 × 动作索引 + 变体索引`，每个片段独立 `random.Random(seed)`。变体 01、02 的共振频率分别乘 0.97、1.03，第二个脉冲延迟分别乘 1、1.12。24,000 Hz 单声道，长度为表中毫秒数 × 24 个采样。浮点输入、峰值归一到 0.82、Vorbis `-q:a 3` 和 `bitexact` 沿用 `encode`。不加混响、声像、空间衰减或持续底噪。

| 材质与识别优先序 | 两个正弦共振 Hz | 颗粒噪声带 Hz | 共振份额 | 听感 |
| --- | --- | --- | ---: | --- |
| `snow`，先识别 `snow`、`snowy_grass`、`veloren_snow`、`veloren_art_snow` | 130 / 220 | 850–4800 | 0.06 | 松脆压缩，尾部细颗粒 |
| `wood`，`#horizon:mineable/axe` | 185 / 425 | 240–2600 | 0.58 | 有木腔的两段闷响 |
| `earth`，余下 `#horizon:mineable/shovel`、`#horizon:ground_cover`、`#horizon:leaves` 与植物覆盖 | 105 / 175 | 170–1850 | 0.18 | 草叶摩擦和泥土钝响 |
| `stone`，`#horizon:mineable/pickaxe`、玻璃及其余已知硬实物 | 380 / 1060 | 620–5400 | 0.36 | 短硬接触与几粒碎屑，不拖金属长音 |

优先按表从上至下编译 `BlockId` 索引。气体、纯水、缺块和未知 ID 静音。名称省略的命名空间均为 `horizon`。使用 `crates/voxel-block/src/registry.rs` 的 `block_of`、`tag/has_tag` 和 `assets/content/data/horizon/tags/block/` 的现有标签。雪的优先级避免被锹类吞掉。脚步取碰撞面，采建取目标状态，植被下的泥土与采草的叶声各有所属。内容变更时重建一次，热路径不拼字符串、不改玩法标签。

| 动作 | 时长 ms | 起音 / 衰减常数 ms | 次脉冲（延时 ms × 相对振幅） | 基频系数 | 清单 volume |
| --- | ---: | --- | --- | ---: | ---: |
| `step` | 155 | 3 / 34 | 42 × 0.45 | 0.94 | 0.42 |
| `land` | 245 | 2 / 58 | 24 × 0.65，77 × 0.30 | 0.73 | 0.62 |
| `hit` | 105 | 1 / 22 | 17 × 0.16 | 1.22 | 0.30 |
| `break` | 285 | 1 / 46 | 26 × 0.73，64 × 0.50，114 × 0.24 | 1.08 | 0.68 |
| `place` | 175 | 2 / 38 | 33 × 0.40 | 0.82 | 0.53 |

每个脉冲从延时处独立起音，主脉冲在 0 ms、权重 1。白噪声经两个截止频率的一阶低通相减得到频带，系数 `1-exp(-2πf/24000)`，初态 0。两正弦振幅比 1∶0.45。两路各归一到单位 RMS 后按表混合，包络 `min(1,t/起音) × exp(-t/衰减常数)`。雪声把噪声再乘 7 个等距短窗形成压雪颗粒，每窗用局部相位 `u∈[0,1]` 的 `0.4+0.6 sin²(πu)`。所有脉冲在片尾截断，最后 8 ms 半余弦淡至 0。轻击干净短小，拆除有散落尾巴，放置重心偏低且一锤落定。雪声的密集噪声在 Vorbis 解码后曾越过满刻度。现对全部雪声统一使用 `x × (1 + 0.4 × (x / 峰值)⁴)` 调整瞬态，再按同一 0.82 峰值归一，文件不做手工处理。

短音频的最后一个 Vorbis 数据包可能包含编码填充。生成器给不足一秒的片段设置 `-page_duration 1`，让每个包独占一页。Lewton 能据前一页的采样位置确定尾包长度，已有循环的解码和缓存行为不变。40 段单声道 `f32` 合计 185,280 个采样，约 724 KiB，最长 6,840 个采样，低于单片 65,536 个采样的缓存上限。

## 5. 播放预算与验收

- 每帧最多暂存 32 个候选，按本人成功、本人落地、本人脚步、旁人落地、轻击、旁人脚步的次序选择。同档脚步优先较近者。距相机超过 16 格不新建声部，每帧最多新开 4 个，本功能同时至多 12 个。跟踪 `VoiceId`，成功开声后才替换较低优先级声部。静音时丢弃本帧候选，缺事件按键每个世界只报告一次，无设备由 `Voice::confirm_output` 回收。水声、音乐、模型声的声部预算独立。
- `crates/voxel-game/tests/client/material_sounds.rs` 的集成测试和 `gait.rs` 的单元测试覆盖 10、30、60、144 FPS 下的 16.5 格行走、冷却、停步、落水、落地、半砖、栅栏、区块边缘、位置修正、远端插值与播放上限。10 FPS 一帧含三个固定刻。用 `cargo test --release -p voxel-game --test client material_audio_cpu_cost -- --ignored --nocapture` 测 16 人的客户端系统，P95 目标为每帧 0.3 ms 以内。该测量包含选声和实体命令，不含物理、耳机卷积和设备线程。
- `net/session/block_receipts.rs` 和 `outbound.rs` 的单测覆盖可靠发送背压、超时、拒绝、相邻面放置、重复回执、断线和容量上限。双客户端 QUIC 用例验证另一位玩家只同步地形，独立应用用例验证水草采收与回种。模型播放成功、失败与去重另由 `voxel-avatar` 测试。
- `voxel-assets` 的 `shipped_material_clips_match_the_manifest_and_envelopes` 逐个解码变体，检查采样率、声道、长度、峰值、直流偏移和尾部。自动窗口检查使用 `agent-desktop` 在私有运行目录、独立 D-Bus 和虚拟 KWin 中运行。以第一、第三人称拍摄四材质直道、跨区木桥、半砖落地、石块拆放和水草采建，结合立体声回环和事件时间检查。仪器读数不能代替主观听音。
