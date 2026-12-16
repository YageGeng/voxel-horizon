# 设置中的分组音量

在河边把环境声拉低，水声和雨声马上变轻，脚步与敲击仍然清楚。勾选“全部静音”，一切暂时安静。静音期间播放位置继续前进，取消时听到此刻的溪流，四个数值保持不变。

> 2026-12-15 现行。补充[设置与多语言](2026-12-03-settings-i18n-design.md)的声音子页、偏好格式和生效顺序。

## 1. 目标与边界

- `Esc → 设置 → 声音` 提供主音量、环境声、音效、音乐四根滑杆。调节立即作用于正在播放、等待设备接入及之后创建的声部。环境声覆盖风雨、雷、水流与瀑布，音效覆盖界面提示、模型与材质动作，音乐控制已有音乐通道。
- 提供独立的“全部静音”开关。单组静音直接调到 0%。不加失焦策略、设备选择、压缩器、试听循环或自动选曲。当前 `music.dusk` 可用示例验证，进入世界不会自动开始播放配乐。
- 设置属于本机所有世界，随现有设置读写。调整音量不改变专用服、内容摘要或任何格式版本。协议、存档与地形版本见[当前基线](../README.md#当前基线2026-12-15)。

## 2. 入口与职责

| 现有入口 | 变更与理由 |
| --- | --- |
| `crates/voxel-ui/src/settings/mod.rs` 的 `GameSettings`、`repair`、`SettingsUi` | 添加可反射的 `audio: AudioSettings`，沿用 `avatar` 的嵌套方式。UI 只处理偏好与输入，不引入音频库。 |
| `crates/voxel-ui/src/settings/controls.rs`、`crates/voxel-ui/src/settings/panel.rs`、`crates/voxel-ui/src/settings/skin.rs` | 复用 `SettingControl`、`Skin::slider`、`Skin::switch`、`SettingsView::value`、`slide/sync/refresh_labels`。显式匹配音量控件，避免落入帧率为 0 时“无限制”的通配分支。 |
| `crates/voxel-ui/src/modal.rs`、`crates/voxel-player/src/menu/mod.rs` | 给 `SettingsPage` 增加 `Audio`，沿用 `turn_page` 切换和恢复指针的流程。`SettingsPanel::audio` 用同一组行控件和返回按钮。 |
| `crates/voxel-game/src/main.rs`、`crates/voxel-game/src/settings.rs`、`crates/voxel-game/src/lib.rs` | `SavedSettings` 继续只由正式入口安装。`voxel-game` 已依赖 `ui` 和 `audio`，负责把偏好映射到混音资源。`SavedSettings::apply_audio` 借用偏好，只在目标值变化时更新混音。 |
| `crates/voxel-audio/src/playback.rs`、`crates/voxel-audio/src/lib.rs` | `SoundMix` 已有四个线性推子。`SoundBus` 只有 `Ambient / Effects / Music`，主音量是总乘数。`Voice::remix` 已能更新待播设置和已有 `AudioSink`。保留现有播放、清理和无设备行为。 |

## 3. 偏好与生效顺序

写入 `voxel-horizon/settings.toml` 的默认节如下。四个系数均为 `f32`，开关为 `bool`。复用 `GameSettings` 的 `SettingsGroup`，嵌套结构用 `Reflect`、`Default`、`TypedBuilder`，构造和注册要能读缺字段的旧文件。

```toml
[game.audio]
master = 1.0
ambient = 1.0
effects = 1.0
music = 1.0
muted = false
```

1. 载入时先合并缺省值，再在 `repair` 内逐项处理。有限数钳至 `[0,1]`，非有限值按混音器已有防护置 0，缺项为 1，静音缺项为关。只修坏字段，保留原语言、画质、模型和视距。写入端仅保存合法值。
2. 界面范围 0–100，步长 1，显示四舍五入的整数加 `%`。拖动期间每次 `ValueChange<f32>` 都生效，先取整钳位再除 100，跳过相同值。手写小数在用户首次改动该项前保留精度，纯展示不回写。静音时继续允许调整四项，取消静音才听见调整结果。主音量恰为 0 时取消静音仍为 0。
3. `voxel-game` 在 `PostUpdate` 的 `MixVoices` 之前桥接，覆盖启动首帧和偏好变化帧。先比较目标四项，再按需写入 `SoundMix`。有效主音量取 `muted ? 0 : master`，其余照抄。桥接系统只安装在 `SavedSettings` 中，避免无持久化示例的手工混音被覆盖。无混音资源的最小测试环境跳过该步。
4. 最终线性增益沿用 `GlobalVolume × 有效主音量 × 分组 × 变体增益 × VoiceVolume`。保留 HRTF 空间衰减和水声的渐入、低通。不得重复写 `GlobalVolume`、改写单个水声等级、重建循环或停止曲目。例为主 50%、环境 40%、单声部 0.8、其余取 1 时，空间处理前应为 0.16。
5. 由已有 `SaveSettingsDeferred` 合并连续拖动，末次变更约 1 秒后写盘，应用退出沿用 `SaveSettingsSync::IfChanged`。切换页面和退出世界不重置偏好，也不额外写世界检查点。滑杆移动不逐次记录日志。

## 4. 设置页

无需图片、字体、着色器或声音素材。设置主页“界面”组增加一行“声音 / 调整…”，进入 620 逻辑像素宽的 `GlassScreen` 子页。这样 720p 下不必把四行塞入已有画面、界面、局域网和返回按钮之间。沿用主设置页的字阶、灰玻璃、两列对齐和按钮。依次显示主音量、环境声、音效、音乐、全部静音。静音开关可见时仍保留百分数。底部“返回”和 Esc 都只返回上一级，再按 Esc 回游戏。不开第二个模态层，翻页后不触发挖掘或放置。

`assets/content/assets/horizon/lang/zh_cn.json` 和 `assets/content/assets/horizon/lang/en_us.json` 共用下列键。数值沿用现有值标签，不在翻译里拼接数值。

| 键 | 简体中文 | English |
| --- | --- | --- |
| `settings.audio.screen` | 声音 | Audio |
| `settings.audio.open` | 调整… | Adjust… |
| `settings.audio.master` | 主音量 | Master volume |
| `settings.audio.ambient` | 环境声 | Ambience |
| `settings.audio.effects` | 音效 | Sound effects |
| `settings.audio.music` | 音乐 | Music |
| `settings.audio.muted` | 全部静音 | Mute all |
| `settings.audio.back` | 返回 | Back |

## 5. 验收与性能

- `voxel-player/tests/inventory_input/settings.rs` 覆盖入口、两级 Esc、返回按钮、语言切换、无限帧率与滑杆互不干扰、静音时修改及指针恢复。`voxel-game/tests/settings_file.rs` 在私有配置目录验证旧 TOML、修复、连续调整、延迟保存和立即退出后重载。示例不会读写真实偏好。
- `voxel-audio/tests/playback/main.rs` 在同一组声部上检查待播参数和已接入的 Rodio 播放器，`voxel-game/tests/client/water.rs` 检查水声的衰减、静音和回收。运行 `cargo run --release -p voxel-game --example soundcheck` 可验证环境、效果和配乐共用的输出设备。该示例手工控制混音，不加载本机偏好。
- 只改语言等无关项不会重写混音。静止帧不因音量偏好新增声部遍历、写盘或重建页面。拖动一帧至多提交一次混音，重用现有一次 O(活动声部数) 更新。64 个声部下增量 CPU P95 目标为每帧 0.2 ms 以内。用 `cargo test --release -p voxel-game --test client saved_mix_cpu_cost -- --ignored --nocapture` 比较 64 个待播声部在空闲和连续调节下的完整 `PostUpdate`，设备缓冲延时另计。
- 窗口验证使用 `agent-desktop`、私有运行目录、独立 D-Bus 和虚拟 KWin。1280×720 中文房主主页保留局域网按钮，1920×1080 英文声音页能显示四个数值和静音开关。固定河岸机位的隔离立体声回环中，环境声从 100% 调到 25%，静音再恢复后四个水声声部保持原 ID，播放时钟持续推进。截图只验证布局。
