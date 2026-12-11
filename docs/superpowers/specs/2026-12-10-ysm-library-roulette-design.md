# YSM 模型目录、选择界面与动画轮盘（子项目 3）

玩家可以把社区 YSM 模型（文件夹或 zip）放进模型目录，在游戏里挑选模型和贴图，退出后记住选择。玩家能用轮盘播放模型的额外动画，并调整模型自带的配置项。模型缺少的标准动画由内置默认模型补全。

## 目标

- 扫描模型目录，识别文件夹模型、zip 模型和模型包，规则与 YSM 2.6.5 一致（见“模型目录”）。
- 按 Y 打开选择界面：按模型包分组列出模型，切换模型和贴图，视角转到正面实时预览，选择保存在 `settings.toml`。
- 模型缺少的动画用内置默认模型的同名动画补全，打制、游泳等动作对社区模型同样可用。
- 按 Z 打开动画轮盘：播放 `extra` 动画，支持子轮盘、返回、翻页、锁定（中心按钮与 Alt+L）。
- 轮盘的配置按钮打开 `config_forms` 面板（`range`、`checkbox`、`radio`），修改的变量按模型保存，下次加载自动应用。
- 内置默认模型恢复官方的 8 个 `extra` 动画和蝴蝶结配置按钮。
- 验收：
  - 放进一个社区 zip 模型，能在界面里选中，并正确显示、播放动画；
  - 默认模型的轮盘能播放 8 个动画，蝴蝶结能开关，且重启后保持。

## 不做

- roaming 变量同步：游戏是单机。roaming 变量当普通变量用，其中由配置项修改的会随设置保存。
- 加密的 `.ysm`、`.7z`、`auth` 授权目录；zip 里再套 zip。
- 给轮盘动画绑快捷键：项目还没有改键系统。
- 独立的 3D 预览窗，以及 `preview_animation`、`gui_foreground`、`gui_background` 这类 GUI 专用字段。
- F5 视角循环里加入正面视角：正面视角只在选择界面里用。

## 现状

- 内置默认模型由 Bevy 资源加载器 `YsmLoader`（`voxel-player/src/avatar/assets.rs`）在启动时加载，路径固定为 `ysm/default/ysm.json`，只用第一张贴图。
- `Pack::build(manifest, files)` 接收“文件名 → 字节”的表；`Pack::read_dir` 从文件夹读取。
- 角色只在玩家生成时挂一次（`AvatarAssets::attach`），没有替换流程。
- 菜单界面（`InventoryMenu`）已有背包、设置、打制三种，设置界面有现成的皮肤和控件（`settings/skin.rs`）。
- `PlayerView` 只有 `First` 和 `Rear`。打制界面已有“保存视角、关闭时还原”的做法（`Knapping::view_to_save`）。
- 设置在配置目录的 `settings.toml`，修改后约一秒延迟保存。存档根目录是数据目录下的 `voxel-horizon/worlds`（`SaveRoot::platform`）。
- `assets/ysm/default` 删掉了官方的 `extra.animation.json` 和 `properties` 里的轮盘字段；主动画里仍有 1 处读取 `v.roaming.red_bow_headdress`。

## 模型目录（`voxel-ysm::library`，不依赖 Bevy）

- **位置**：`<数据目录>/voxel-horizon/models/`，和 `worlds/` 同级，不存在就在启动时创建。数据目录的取法与 `SaveRoot::platform` 相同。
- **扫描规则**：
  - 子文件夹最多 16 层；
  - 含 `ysm.json` 的文件夹是一个模型，不再往里扫；
  - `.zip`：根目录有 `ysm.json`，或者唯一的顶层文件夹里有 `ysm.json`，就是一个模型；
  - 含 `ysm-pack.json` 或 `ysm-pack.png` 的文件夹或 zip 是一个模型包。包内模型按同样规则扫描，但 zip 包里不再识别 zip。
- **模型包描述**：`ysm-pack.json` 的 `name`、`description` 和 `lang.<语言>` 覆盖，按当前语言选择；没有描述文件就用文件夹名或 zip 文件名，不带扩展名。封面图不显示。
- **模型标识**：相对模型目录、用 `/` 分隔的路径，例如 `酒狐/jk.zip`。内置默认模型的标识为 `default`。
- **扫描结果**：每个条目包含标识、所属模型包、`metadata` 里的名称、提示、作者和授权、贴图名列表，以及读不了时的错误信息。扫描只读 `ysm.json`。
- **读取**：把文件夹或 zip 读成“相对模型根的文件名 → 字节”的表。zip 只解压 `ysm.json` 列出的文件；解压总量超过 256 MB 时拒绝。
- **新依赖**：`zip`，只启用 deflate。

## 加载与替换（`voxel-player/src/avatar`）

- 删除 `YsmLoader` 和按资源路径加载的流程。
- 内置默认模型从游戏资源目录 `assets/ysm/default` 按同样方式读取，标识 `default`，始终排在列表第一个。
- **加载**：选中模型后，在 `AsyncComputeTaskPool` 里读文件、调用 `Pack::build`（带默认补全，见下文）、解码全部 PNG 贴图（`Image::from_buffer`，最近邻采样）。完成后在主线程上：
  1. 销毁当前角色：身体根实体和第一人称手臂挂点各自连同子实体，并去掉 `HasAvatar`；
  2. 用新模型生成新角色；
  3. 应用该模型保存的配置值。
- 同一时间只跑一个加载任务；加载中再选别的模型时，丢弃前一个任务的结果。
- **贴图切换**：只替换皮肤材质的 `base_color_texture`，不重新加载模型。

| 情况 | 处理 |
|---|---|
| `ysm.json` 读不了或格式错误 | 列表里置灰，悬停显示原因，不能选中 |
| 加载失败（缺文件、JSON 错误、超过大小上限） | 保留当前模型，界面显示错误，`tracing::warn!` 一次 |
| 记住的模型找不到 | 退回 `default`，`warn` |
| 记住的贴图找不到 | 用模型的 `properties.default_texture`，再找不到就用第一张 |
| 模型目录不能创建或读取 | 列表只有默认模型，`warn` |
| 内置默认模型加载失败 | `error`，不显示角色，游戏继续，与子项目 1 相同 |

## 选择界面

- **打开**：游戏中按 Y，或设置界面的“玩家模型…”按钮。它是新的菜单界面 `Screen::Avatar`：显示鼠标，角色停止移动，Esc 关闭。
- **视角**：新增 `PlayerView::Front`，相机位于玩家正前方看向玩家，距离和贴地缩短规则与 `Rear` 相同。打开界面时保存原视角、切到 `Front`，关闭时还原；保存游戏时写入原视角，做法同 `Knapping::view_to_save`。
- **左侧面板**：
  - 模型列表按模型包分组，每行显示名称和作者，当前模型高亮，坏模型置灰；
  - 选中模型的提示、作者和授权；
  - 贴图循环框：左键下一张，右键上一张；
  - “刷新”按钮重新扫描；
  - “打开模型文件夹”按钮：Linux 用 `xdg-open`，macOS 用 `open`，Windows 用 `explorer`。
- **右侧**：界面不遮挡，直接看到世界里的自己。
- 点模型就开始加载，这一行显示“加载中…”；点正在用的模型不做任何事。
- 复用设置界面的皮肤与控件；新增文字写进 `en_us` 和 `zh_cn`。

## 记住选择

- `GameSettings` 新增 `avatar: AvatarSettings`（`#[serde(default)]`），字段为：
  - `model: String`，默认 `"default"`；
  - `texture: String`，空串表示用模型的默认贴图；
  - `configs: BTreeMap<String, BTreeMap<String, f32>>`：模型标识 → 变量名 → 值。
- 修改后沿用现有的延迟保存。

## 轮盘

### 解析（`voxel-ysm`）

- `Manifest` 解析 `properties` 中的三个字段，得到 `Roulette`：
  - `extra_animation`：有序的“键 → 值”；
  - `extra_animation_classify`：`[{id, extra_animation}]`；
  - `extra_animation_buttons`：`[{id, name, config_forms}]`。
- 条目类型由键和值决定：
  - 键为 `#return`：返回上一级；
  - 键以 `#` 开头：子轮盘，id 为去掉 `#` 的键，显示名为值；
  - 值以 `#` 开头：配置按钮，id 为去掉 `#` 的值，显示名取按钮的 `name`；
  - 其他：动画，名字是键，显示名是值。
- 显示名为空的条目跳过。找不到对应 id 的子轮盘或按钮也跳过，并在加载诊断里提一次。
- `config_forms`：
  - `range { title, description, value, step, min, max }`
  - `checkbox { title, description, value }`
  - `radio { title, description, value, labels }`，`labels` 是有序的“显示名 → Molang 语句”，语句在加载时用模型的变量表编译。
- `value` 必须是 `v.` 开头的变量名，否则跳过该配置项并写入诊断。

### 额外动画播放（`Animator`）

- 新增 `play_extra(&mut self, name: &str) -> bool`（找不到动画时返回 false）、`stop_extra(&mut self)`、`set_extra_locked(&mut self, locked: bool)` 和 `extra_playing(&self) -> Option<&str>`。
- 播放时，额外动画顶替主控制器的主状态动画，其余层（pre_parallel、手持、挥动、使用、parallel、头部）不变。
- 切换沿用主控制器现有的混合过渡。
- **结束条件**：
  - `Once` 动画播完；
  - 调用 `stop_extra`；
  - 未锁定时，任一帧满足以下条件：地面速度 > 0.1、`jumping`、离地、`swimming`。
- `Loop` 和 `Hold` 动画只会因停止或打断而结束。

### 轮盘界面（`voxel-player`）

- 游戏中按 Z 打开 `Screen::Roulette`，再按 Z 或 Esc 关闭。
- **外圈**：一层最多 8 格，从正上方开始顺时针排列。超过 8 个时，两侧出现上一页、下一页按钮。
- **中心**：“停止”按钮，以及“锁定”开关（显示当前状态）。
- **点击**：
  - 动画格：播放并关闭轮盘；
  - 子轮盘格：进入下一级；
  - 返回格：回到上一级；
  - 配置按钮格：在右侧打开配置面板。
- 游戏中按 Alt+L 随时切换锁定，状态记在 `ExtraLock` 资源里，不写入设置。

### 配置面板

- 复用设置界面的控件：
  - `range`：滑条，范围为 [min, max]，步长为 step；
  - `checkbox`：开关，写 0 或 1；
  - `radio`：每个选项一个按钮，点了执行对应语句；当前 `value` 变量的值等于某个选项的序号时，这个选项高亮。
- `Animator` 新增 `variable(&self, name: &str) -> Option<f32>`、`set_variable(&mut self, name: &str, value: f32)` 和 `run(&mut self, program: &Program)`。变量名查模型的变量表；表里没有的变量读为 `None`，写入时忽略。
- 每次修改后，把当前模型所有配置项涉及的变量值写进 `avatar.configs[模型标识]`。模型加载完成后先应用这些值，再开始第一帧。

## 默认补全

- `Pack::build` 增加参数 `fallback: Option<&Fallback>`。`Fallback` 是内置默认模型除 `extra` 外的动画文件，按角色区分身体和 `fp_arm`。
- 加载非默认模型时：
  - 身体：把每个身体动画文件对着新模型的主骨骼重新编译，只加入新模型没有的动画名；
  - 手臂：`fp_arm` 文件对着新模型的手臂骨骼重新编译，同样只补缺的动画名；新模型没有手臂模型就跳过。
- 骨骼按名字匹配，没有的骨骼忽略。编译诊断（坏表达式、未知内建）不计入新模型的警告。
- 默认模型自己加载时不做补全。

## 恢复默认模型的轮盘内容

- 把官方 `animations/extra.animation.json`（`extra0`–`extra7`）放回 `assets/ysm/default/animations`，在 `ysm.json` 的 `files.player.animation` 中登记为 `extra`。
- 在 `properties` 里恢复官方的 `extra_animation`、`extra_animation_buttons`（蝴蝶结 `checkbox`，变量 `v.roaming.red_bow_headdress`）和 `extra_animation_classify`。
- `extra1`–`extra7` 的显示名由我们填写（官方为空，空名在轮盘里不显示），中英文用 `/` 分隔，例如 `挥手/Wave`。
- 确认 `main.animation.json` 里读取该变量的那处表达式，确实控制蝴蝶结骨骼的显示。

## 测试

- **`voxel-ysm`**：
  - 目录扫描：嵌套文件夹、深度上限、zip 根目录和单一顶层文件夹、模型包与多语言描述、坏 `ysm.json`、大小上限；zip 在测试里现场生成；
  - 轮盘解析：动画、子轮盘、配置按钮、`#return`、空名、缺失的 id、三种配置项、非变量 `value`；
  - 额外动画：播放、`Once` 播完回到主状态、移动打断、锁定时不打断、停止、找不到动画；
  - 默认补全：缺的补上、已有的不覆盖、陌生骨骼忽略、没有手臂时跳过；
  - 变量读写与执行 radio 语句。
- **`voxel-player`**：
  - 选择界面：Y 打开、Esc 关闭、视角切换和还原、点模型后设置更新、坏模型不能选、贴图循环、找不到记住的模型时退回默认；
  - 轮盘：Z 打开、点动画播放、进出子轮盘、翻页、Alt+L 锁定；
  - 配置面板：三种控件改变变量并写入设置，重新加载模型后应用保存的配置。
- **实机截图**：选择界面、换模型前后、轮盘、播放中的额外动画、蝴蝶结开关对比。
