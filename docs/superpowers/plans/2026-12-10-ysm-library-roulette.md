# YSM 模型目录、选择界面与动画轮盘 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 玩家能从模型目录（文件夹或 zip）挑选 YSM 模型和贴图并记住选择，能用轮盘播放额外动画、调整配置项，缺少的动画由内置默认模型补全。

**Architecture:**
- `voxel-ysm` 提供纯逻辑：目录扫描与 zip 读取（`library`）、轮盘与配置项解析（`roulette`）、默认补全（`Pack::build` 的 fallback）、额外动画和变量接口（`Animator`）。
- `voxel-player` 负责：后台加载与替换角色、设置持久化、正面视角、选择界面、轮盘界面与配置面板。

**Tech Stack:** Rust 2024，Bevy 0.20.1，serde/serde_json，新增 `zip`（仅 deflate）。

**Spec:** `docs/superpowers/specs/2026-12-10-ysm-library-roulette-design.md`

## Global Constraints

- **兼容范围与目录**：
  - 只兼容 YSM 2.6.5 的 `ysm.json` spec 2；
  - 扫描深度最多 16 层；zip 解压总量上限 256 MB；zip 套 zip 不支持；
  - 模型目录：`<数据目录>/voxel-horizon/models/`，数据目录与 `SaveRoot::platform` 相同；
  - 内置默认模型的标识是 `default`，读取 `assets/ysm/default`。
- **按键**：Y 打开选择界面，Z 打开轮盘，Alt+L 切换锁定；轮盘每页 8 格。
- **额外动画的打断条件**：地面速度 > 0.1、`jumping`、离地或 `swimming`，锁定时不打断。
- **设置**：`GameSettings.avatar`，字段为 `model`（默认 `"default"`）、`texture`（空串表示用默认贴图）、`configs: BTreeMap<String, BTreeMap<String, f32>>`。
- **依赖**：新依赖只有 `zip`。按 AGENTS.md，在根 `[workspace.dependencies]` 声明，子 crate 用 `{ workspace = true }`，并按分组和字母序排列。
- **AGENTS.md 规则**：
  - 超过 3 个字段的结构体用 typed-builder，`Option` 字段加 `#[builder(default)]`；
  - 所有函数都要有英文文档注释；
  - 测试只能放在 `tests/` 或 `#[cfg(test)] mod tests`；
  - tracing 宏写全路径；
  - 优先写成方法，不写只接收一个本项目类型参数的自由函数；
  - `Arc` 用 `Arc::clone(&x)`。
- **界面文字**：新增文字同时写进 `assets/content/assets/horizon/lang/en_us.json` 和 `zh_cn.json`。
- **提交**：只有用户要求时才提交；提交前运行 pre-commit，信息遵循 `.gitmessage`。

## Review Focus

- 加载中连续点两个模型：最后点的那个生效，先完成的旧任务不会覆盖它（Task 6 测试 `later_choice_wins`）。
- 模型目录里有符号链接环或权限不足的子目录：扫描不卡死、不崩溃，跳过该项（Task 1 测试 `unreadable_entries_are_skipped`，链接环用深度上限兜底）。
- 换模型后，旧模型的 `configs` 不会被套到新模型上，各自按标识保存（Task 9 测试 `configs_are_kept_per_model`）。
- 额外动画播放中切换模型：新角色从主状态开始，不残留额外动画（Task 6 测试 `swapping_drops_the_extra`）。
- 轮盘或选择界面打开时保存游戏：存档里写的是打开前的视角，不是 `Front`（Task 7 测试 `saving_keeps_the_view_before_the_screen`）。

---

### Task 1: 模型目录扫描与读取（`voxel-ysm::library`）

**Files:**
- Modify: `Cargo.toml`（workspace 依赖 `zip = { version = "2", default-features = false, features = ["deflate"] }`）、`crates/voxel-ysm/Cargo.toml`
- Create: `crates/voxel-ysm/src/library/mod.rs`（扫描）、`crates/voxel-ysm/src/library/source.rs`（文件夹/zip 读取）
- Modify: `crates/voxel-ysm/src/lib.rs`（`pub mod library;`）
- Test: `crates/voxel-ysm/tests/library.rs`

**Interfaces:**
- Produces:
  - `pub enum Source { Folder(PathBuf), Zip { archive: PathBuf, root: String } }`
    - `root` 是 zip 内模型根的前缀，为空或以 `/` 结尾。
    - `impl Source { pub fn read(&self, names: &[String]) -> Result<HashMap<String, Vec<u8>>, LibraryError> }`：读出 `names` 里列出的文件，键为相对模型根的路径。zip 解压总量超过 `MAX_UNPACKED = 256 << 20` 时返回 `LibraryError::TooLarge`。
    - `pub fn manifest(&self) -> Result<Vec<u8>, LibraryError>`：读出 `ysm.json` 的字节。
  - `pub struct PackInfo { pub name: String, pub description: String }`：按语言取值，见 `Library::scan` 的 `locale` 参数。
  - `pub struct Entry`，超过 3 个字段，用 typed-builder：
    - `pub id: String`
    - `pub pack: Option<usize>`
    - `pub source: Source`
    - `pub meta: Result<EntryMeta, String>`
  - `pub struct EntryMeta`：`name`、`tips`、`authors: Vec<String>`、`license`、`textures: Vec<String>`（贴图文件名去掉扩展名）。字段都来自 `metadata` 和 `files.player.texture`。
  - `pub struct Library { pub packs: Vec<PackInfo>, pub entries: Vec<Entry> }`
    - `impl Library { pub fn scan(dir: &Path, locale: &str) -> Self }`：按路径的字典序排列；`entries` 不含内置默认模型。
  - `pub enum LibraryError`（`thiserror`）：`Io`、`Zip`、`TooLarge`、`MissingManifest`。
- `Pack::read_dir` 改成调用 `Source::Folder(...).read(...)`，原有行为不变。

- [ ] **Step 1: Write the failing tests** in `tests/library.rs`。测试用 `std::env::temp_dir().join(format!("ysm-lib-{}-{name}", std::process::id()))` 建临时目录；zip 用 `zip::ZipWriter` 现场写出。每个模型的 `ysm.json` 写最小可解析内容：spec 2、`metadata.name`、`files.player.model.main` 和一张贴图。
  - `folders_and_zips_are_models`：`a/ysm.json`、`b.zip`（根目录含 `ysm.json`）、`c.zip`（唯一顶层文件夹 `c/` 内含 `ysm.json`）三个都识别；`id` 依次为 `a`、`b.zip`、`c.zip`；`c.zip` 的 `Source::Zip.root == "c/"`。
  - `nested_folders_up_to_sixteen`：深度 16 的模型被识别，深度 17 的不识别。
  - `model_folder_is_not_descended`：`m/ysm.json` 和 `m/inner/ysm.json` 只得到一个条目 `m`。
  - `packs_group_their_models`：
    - `p/ysm-pack.json` 为 `{"name":"P","description":"d","lang":{"zh_cn":{"name":"包"}}}`，`p/x/ysm.json` 是一个模型；
    - `scan(dir, "zh_cn")` 得到 `packs[0].name == "包"`、`description == "d"`，条目的 `pack == Some(0)`；`en_us` 时 `name == "P"`；
    - 没有描述文件、只有 `ysm-pack.png` 的包，名字取文件夹名。
  - `broken_manifest_is_listed_with_error`：`ysm.json` 内容为 `{`，条目的 `meta` 是 `Err`，且错误信息非空。
  - `reading_returns_named_files`：`Source::read(&["ysm.json".into(), "models/main.json".into()])` 对文件夹和 zip 都返回这两个键，内容一致；缺少的文件返回 `Err(LibraryError::Io | Zip)`。
  - `zip_bomb_is_refused`：一个能压缩到很小、但声明解压后 300 MB 的条目（写入 300 MB 的 0 字节），`read` 返回 `Err(LibraryError::TooLarge)`。
  - `unreadable_entries_are_skipped`：一个没有读权限的子目录（Unix 上用 `std::os::unix::fs::PermissionsExt` 设 0o000，测试结束后恢复），扫描正常返回其余模型。

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p voxel-ysm --test library`
Expected: FAIL（编译错误：`library` 不存在）

- [ ] **Step 3: Implement**
  - 扫描是递归函数，带深度参数；遇到含 `ysm.json` 的目录就停止下钻。
  - 判断 zip 根：根目录有 `ysm.json`，或所有条目共享唯一顶层前缀且 `<前缀>ysm.json` 存在。
  - 模型包：目录或 zip 内有 `ysm-pack.json` 或 `ysm-pack.png`。zip 包内的模型用 `Source::Zip { root: "<模型子目录>/" }` 表示，且不再识别 zip。
  - 读不了的目录项直接跳过，用 `tracing::debug!` 记录。

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p voxel-ysm`
Expected: 全部通过

- [ ] **Step 5: Commit**（需用户同意）`feat(ysm): scan model folders and zip packs`

### Task 2: 轮盘与配置项解析（`voxel-ysm::roulette`）

**Files:**
- Create: `crates/voxel-ysm/src/roulette.rs`
- Modify: `crates/voxel-ysm/src/pack/file.rs`（`PropertiesFile` 增加三个字段，类型为 `serde_json::Map`/`Vec<Json>`，`#[serde(default)]`）、`crates/voxel-ysm/src/pack/mod.rs`（`Pack` 增加 `pub roulette: Roulette`，在 `build` 里用同一个 `VariableLayout` 编译 radio 语句）、`crates/voxel-ysm/src/lib.rs`
- Test: `crates/voxel-ysm/tests/roulette.rs`

**Interfaces:**
- Produces:
  - `pub struct Roulette { pub root: Vec<Slot>, pub wheels: HashMap<String, Vec<Slot>>, pub buttons: HashMap<String, ConfigButton> }`，`Default`。
  - `pub enum Slot { Animation { name: String, label: String }, Wheel { id: String, label: String }, Button { id: String }, Return }`
  - `pub struct ConfigButton { pub name: String, pub forms: Vec<ConfigForm> }`
  - `pub enum ConfigForm`：
    - `Range { title: String, description: String, var: String, step: f32, min: f32, max: f32 }`
    - `Checkbox { title, description, var }`
    - `Radio { title, description, var, options: Vec<(String, Arc<Program>)> }`
  - `var` 是小写的变量名，例如 `v.neko`。
  - `Diagnostics` 增加 `pub roulette: Vec<String>`，记录被跳过的条目；`summary()` 把它们一并列出。

- [ ] **Step 1: Write the failing tests** in `tests/roulette.rs`，用 `Pack::build` 构造只含 properties 不同的最小包（参照 `tests/controller.rs` 的 `pack()` 写法）：
  - `slots_follow_the_key_and_value_rules`：`{"extra0":"挥手","extra1":"#btn","#cat":"分类","#return":"返回","extra2":""}` 解析为：
    - `root == [Animation{extra0,"挥手"}, Button{"btn"}, Wheel{"cat","分类"}, Return]`
    - 空名被跳过；顺序保持 JSON 顺序（`serde_json` 已开启 `preserve_order`）。
  - `sub_wheels_and_buttons_are_found`：
    - `extra_animation_classify:[{"id":"cat","extra_animation":{"extra3":"a"}}]` 得到 `wheels["cat"] == [Animation{extra3,"a"}]`；
    - `extra_animation_buttons:[{"id":"btn","name":"设置","config_forms":[...]}]` 得到 `buttons["btn"].name == "设置"`。
  - `forms_parse_all_three_kinds`：
    - range（`value:"v.Size"`, step 0.1, min 0.2, max 5）得到 `var == "v.size"`；
    - checkbox 得到 `var == "v.neko"`；
    - radio 的 `labels {"A":"v.type=0;","B":"v.type=1;"}` 得到两个选项，顺序为 A、B。
  - `missing_ids_and_bad_vars_are_reported`：
    - `"#nope"` 的子轮盘、`"#none"` 的按钮在 root 里被跳过；
    - `value:"1+2"` 的配置项被跳过；
    - 三者都出现在 `diagnostics.roulette` 里。
  - `no_roulette_is_empty`：没有这些字段时 `Roulette::default()`。

- [ ] **Step 2: Run tests to verify they fail** — `cargo test -p voxel-ysm --test roulette`，预期编译错误。
- [ ] **Step 3: Implement** 解析函数作为 `Roulette` 的关联方法。
- [ ] **Step 4: Run** `cargo test -p voxel-ysm`，预期全部通过。
- [ ] **Step 5: Commit**（需用户同意）`feat(ysm): read roulette slots and config forms`

### Task 3: 默认补全

**Files:**
- Modify: `crates/voxel-ysm/src/pack/mod.rs`
- Test: `crates/voxel-ysm/tests/pack.rs`

**Interfaces:**
- Produces:
  - `pub struct Fallback { pub body: Vec<(String, Vec<u8>)>, pub arm: Vec<(String, Vec<u8>)> }`：每项是“文件名，内容”。
    - `impl Fallback { pub fn of(manifest: &Manifest, files: &HashMap<String, Vec<u8>>) -> Self }`：取默认模型除 `extra` 以外的动画文件，`fp_arm` 角色的归入 `arm`，其余归入 `body`。
  - `Pack::build(manifest, files, fallback: Option<&Fallback>)`：新增第三个参数，所有现有调用点传 `None`。

- [ ] **Step 1: Write the failing tests** in `tests/pack.rs`：
  - `fallback_fills_missing_animations`：
    - 新包只有 `idle`；fallback 的 body 文件里有 `idle`（写 `Head` 转 10°）和 `swim`（写 `Head` 转 30°，外加不存在的骨骼 `Tail`）；
    - 结果 `animations` 含 `swim`，`idle` 仍是新包自己的（`Head` 转 0°）；
    - `Tail` 被忽略，`diagnostics.summary()` 为 `None`。
  - `fallback_skips_arms_without_an_arm_model`：fallback 的 arm 里有 `parallel0`，新包没有手臂模型，结果 `arm_animations` 为空。
  - `fallback_fills_arms`：新包有手臂模型，结果 `arm_animations` 含 `parallel0`。

- [ ] **Step 2: Run** `cargo test -p voxel-ysm --test pack`，预期失败。
- [ ] **Step 3: Implement**：
  - 新包自己的动画解析完之后，逐个解析 fallback 文件，只插入 `AnimationSet` 里还没有的名字。
  - fallback 用一份独立的 `Diagnostics` 解析，结果丢弃。
  - `AnimationSet` 加 `pub fn fill(&mut self, other: AnimationSet)`，只插入缺的名字。
- [ ] **Step 4: Run** `cargo test -p voxel-ysm`，预期全部通过。
- [ ] **Step 5: Commit**（需用户同意）`feat(ysm): complete packs with the default model's animations`

### Task 4: 额外动画与变量接口（`Animator`）

**Files:**
- Modify: `crates/voxel-ysm/src/controller/mod.rs`、`crates/voxel-ysm/src/controller/layer.rs`、`crates/voxel-ysm/src/molang/mod.rs`
- Test: `crates/voxel-ysm/tests/controller.rs`

**Interfaces:**
- Produces（都在 `Animator` 上）：
  - `pub fn play_extra(&mut self, name: &str) -> bool`
  - `pub fn stop_extra(&mut self)`
  - `pub fn set_extra_locked(&mut self, locked: bool)`
  - `pub fn extra_playing(&self) -> Option<&str>`
  - `pub fn variable(&self, name: &str) -> Option<f32>`
  - `pub fn set_variable(&mut self, name: &str, value: f32)`
  - `pub fn run(&mut self, program: &Program)`
- `VariableLayout` 增加 `pub fn find(&self, name: &str) -> Option<u16>`（不分配槽位，名字转小写）。
- `Variables` 增加 `pub fn number(&self, slot: u16) -> f32` 和 `pub fn set_number(&mut self, slot: u16, value: f32)`。
- `Layer` 增加 `pub(super) fn ended(&self) -> bool`：只播一次的动画播完后为真。

- [ ] **Step 1: Write the failing tests** in `tests/controller.rs`。先给 `Rig` 加 `fn walk(&mut self, speed: f32)`，设置 `state.ground_speed`。动画用 `hold()` 和自定义 JSON：
  - `extra_replaces_the_main_animation`：idle 让 `Head` 转 10°，`extra0` 让它转 40° 并循环；`play_extra("extra0")` 后 `run(0.5)`，`near(pitch("Head"), 40.)`。
  - `once_extra_returns_to_main`：`extra1` 时长 0.3 秒、不循环、`Head` 转 40°；`run(1.)` 后回到 10°，`extra_playing() == None`。
  - `movement_interrupts_unless_locked`：
    - 播 `extra0` 后 `walk(3.)` 一帧，`extra_playing() == None`；
    - 再 `set_extra_locked(true)`、播放、`walk(3.)` 跑 0.5 秒，仍是 `Some("extra0")`。
  - `stop_and_unknown`：`stop_extra()` 后为 `None`；`play_extra("nope")` 返回 false。
  - `variables_by_name`：
    - idle 里 `Head` 的旋转写 `"v.a * 10"`；
    - `set_variable("v.A", 2.)` 后 `run(0.1)`，`near(pitch("Head"), 20.)`，`variable("v.a") == Some(2.)`；
    - `variable("v.unused") == None`，`set_variable("v.unused", 1.)` 不 panic；
    - `run(&Program::compile("v.a = 3", ...))`（用 pack 的 layout 编译）后 `variable("v.a") == Some(3.)`。
- [ ] **Step 2: Run** `cargo test -p voxel-ysm --test controller`，预期编译失败。
- [ ] **Step 3: Implement**：
  - `Animator` 新增 `extra: Layer::new(0.1, false, false)` 和 `extra_name: Option<String>`、`extra_locked: bool`。
  - `update` 里先检查打断条件；有额外动画时，主控制器以 `paused = true` 调用 `tick`，然后对额外动画层调用 `tick`；`ended()` 后清空 `extra_name`。
  - 主控制器 `tick` 后紧接着处理额外动画层，所以手持等层仍然叠在上面。
- [ ] **Step 4: Run** `cargo test -p voxel-ysm`，预期全部通过。
- [ ] **Step 5: Commit**（需用户同意）`feat(ysm): play extra animations and expose model variables`

### Task 5: 恢复默认模型的轮盘内容

**Files:**
- Create: `assets/ysm/default/animations/extra.animation.json`（官方文件原样，来源 `YesSteveModel/YesSteveModel` 的 `src/main/resources/assets/ysm/builtin/default/animations/extra.animation.json`，CC0）
- Modify: `assets/ysm/default/ysm.json`：
  - `files.player.animation.extra`；
  - `properties.extra_animation`、`extra_animation_buttons`（官方蝴蝶结 checkbox）、`extra_animation_classify: []`。
- Test: `crates/voxel-ysm/tests/pack.rs`

- [ ] **Step 1:** 下载官方文件；用 avatar_preview 或临时测试逐个查看 `extra0`–`extra7` 的动作，为 `extra1`–`extra7` 起“中文/English”显示名；`extra0` 保持 `#extra_config`。
- [ ] **Step 2: Write the test** `shipped_default_has_its_roulette`：读取 `assets/ysm/default`，断言：
  - `roulette.root` 有 8 项，第一项是 `Button{"extra_config"}`；
  - `buttons["extra_config"].forms[0]` 是 `Checkbox{var:"v.roaming.red_bow_headdress"}`；
  - `extra0`–`extra7` 都在 `animations` 里；
  - `diagnostics.summary()` 为 `None`（若新增未知内建名，按子项目 1 的规则在 Molang 中补实现或记入诊断，不忽略）。
- [ ] **Step 3: Run** `cargo test -p voxel-ysm --test pack`，预期通过。
- [ ] **Step 4:** 确认 `main.animation.json` 里读取 `v.roaming.red_bow_headdress` 的表达式控制蝴蝶结骨骼（如 `scale` 为 0 时隐藏），在 Task 10 截图里验证。
- [ ] **Step 5: Commit**（需用户同意）`feat(assets): restore the default model's roulette`

### Task 6: 从模型目录加载并替换角色

**Files:**
- Modify: `crates/voxel-player/src/avatar/assets.rs`：删除 `YsmLoader`，新增 `AvatarLibrary` 资源与加载任务。
- Modify: `crates/voxel-player/src/avatar/mod.rs`（插件注册）、`crates/voxel-player/src/avatar/rig.rs`（despawn 当前角色）、`crates/voxel-player/src/settings/mod.rs`（`AvatarSettings`）
- Modify: `crates/voxel-world/src/save/root.rs`：新增 `SaveRoot::models_dir() -> Option<PathBuf>`，与 `platform()` 共用数据目录逻辑，抽成私有关联函数 `data_dir()`。
- Modify: `crates/voxel-game/src/launch.rs`：启动时创建模型目录，插入 `AvatarLibrary`。
- Test: `crates/voxel-player/tests/avatar_library.rs`

**Interfaces:**
- Consumes: Task 1 的 `Library`、`Source`；Task 3 的 `Fallback`、`Pack::build(.., Some(&fallback))`。
- Produces:
  - `pub struct AvatarSettings { pub model: String, pub texture: String, pub configs: BTreeMap<String, BTreeMap<String, f32>> }`：`Default` 为 `"default"`、`""`、空表，`serde` 带 `#[serde(default)]`。`GameSettings` 新增 `#[builder(default)] pub avatar: AvatarSettings`。
  - `#[derive(Resource)] pub struct AvatarLibrary`，字段：
    - `dir: Option<PathBuf>`
    - `builtin: PathBuf`：取 `FileAssetReader::get_base_path().join("assets/ysm/default")`
    - `scanned: Library`
    - `loading: Option<(String, Task<Result<LoadedPack, String>>)>`
    - `error: Option<(String, String)>`：模型标识，错误信息
  - 字段超过 3 个，用 typed-builder。
  - `impl AvatarLibrary`：
    - `pub fn new(dir: Option<PathBuf>) -> Self`
    - `pub fn rescan(&mut self, locale: &str)`
    - `pub fn request(&mut self, id: &str)`：开始后台加载，覆盖进行中的任务。
    - `pub fn loading(&self) -> Option<&str>`
    - `pub fn entries(&self) -> &[Entry]`：不含 default。
  - `LoadedPack`：`pack: Arc<Pack>`，`textures: Vec<(String, Image)>`（名字为文件名去扩展名）。
  - 系统 `AvatarLibrary::finish`：任务完成后，在主线程上替换角色，更新 `settings.avatar.model`，应用 `configs`。贴图按 `settings.avatar.texture` 选，找不到就用 `Pack::texture()`。
  - `AvatarRig` 增加 `textures: Vec<(String, Handle<Image>)>`，以及 `pub(super) fn show_texture(&self, name: &str, materials: &mut Assets<StandardMaterial>) -> bool`。
- 启动时：先尝试 `settings.avatar.model`；失败或找不到时 `tracing::warn!` 并改为 `default`。

- [ ] **Step 1: Write the failing tests** in `tests/avatar_library.rs`。用带 `AvatarPlugin`、`MinimalPlugins`、`AssetPlugin` 和 `TaskPoolPlugin` 的 App，模型目录用临时目录；把 `assets/ysm/default` 复制进去，改名为 `copy`，并把 `metadata.name` 改为 `"Copy"`。每个测试最多跑 200 帧等待加载：
  - `startup_loads_the_saved_model`：`settings.avatar.model = "copy"` 启动，角色挂上后 `AvatarRoot.pack` 的 `metadata` 名为 `Copy`（为此给 `Pack` 增加 `pub name: String`，取自 `metadata.name`）。
  - `missing_saved_model_falls_back_to_default`：`model = "gone"` 启动，加载的是默认模型，`settings.avatar.model == "default"`。
  - `request_swaps_the_avatar`：启动后 `request("copy")`，最终只剩一个 `AvatarRoot`，名字为 `Copy`，第一人称手臂挂点也只有一组。
  - `later_choice_wins`：同一帧里先 `request("copy")` 再 `request("default")`，最终是 `default`。
  - `broken_model_keeps_the_current`：`request` 一个 `ysm.json` 损坏的模型，角色不变，`error` 为 `Some`。
  - `swapping_drops_the_extra`：`Animator::play_extra("extra1")` 后 `request("copy")`，新角色的 `extra_playing() == None`。
- [ ] **Step 2: Run** `cargo test -p voxel-player --test avatar_library`，预期失败。
- [ ] **Step 3: Implement**：
  - 替换角色：despawn `AvatarRoot` 实体和 `FirstPersonArms` 的挂点实体（递归），移除 `HasAvatar`；随后现有的 `attach` 系统会按新 rig 重新挂上。
  - `AvatarAssets` 改为持有 `rig: Option<AvatarRig>`，不再持有资源句柄。
  - 内置默认模型的 `Fallback` 只构建一次，缓存在 `AvatarLibrary` 中。
- [ ] **Step 4: Run** `cargo test --workspace`，预期全部通过（含原有的 avatar、held 等测试）。
- [ ] **Step 5: Commit**（需用户同意）`feat(player): load avatars from the model folder`

### Task 7: 正面视角

**Files:**
- Modify: `crates/voxel-player/src/components.rs`（`PlayerView::Front`）、`crates/voxel-player/src/camera/follow.rs`、`crates/voxel-player/src/camera/mod.rs`（`toggle` 只在 First 和 Rear 之间切；从 Front 按 F5 回到 First）、`crates/voxel-player/src/avatar/first_person.rs`（Front 的显隐同 Rear）、`crates/voxel-player/src/hud/perspective.rs`（Front 的文字键 `view.front`）、`crates/voxel-player/src/save.rs`
- Test: `crates/voxel-player/tests/camera.rs`（若不存在则新建）

**Interfaces:**
- Produces:
  - `PlayerView::Front`：相机位于眼睛前方、朝向玩家，距离和贴地缩短规则与 `Rear` 相同，只是方向取反。
  - `#[derive(Resource, Default)] pub struct ViewToRestore(pub Option<PlayerView>)`：选择界面和轮盘打开时写入，关闭时还原并清空。存档时 `ViewToRestore` 优先于当前视角。

- [ ] **Step 1: Write the failing tests**：
  - `front_view_faces_the_player`：yaw 为 0 的玩家，在 `Front` 下相机位于玩家前方（视线方向那一侧），并且相机的前向与玩家视线方向的点积 < −0.9。
  - `saving_keeps_the_view_before_the_screen`：`PlayerView::First`，`ViewToRestore(Some(First))`，当前设为 `Front` 时保存，存档里 `rear_view == false`。
- [ ] **Step 2: Run** 并确认失败。
- [ ] **Step 3: Implement**；同时在两份语言文件里加 `view.front`（`Front view` / `正面视角`）。
- [ ] **Step 4: Run** `cargo test -p voxel-player`，预期全部通过。
- [ ] **Step 5: Commit**（需用户同意）`feat(player): add a front view for model previews`

### Task 8: 模型选择界面

**Files:**
- Create: `crates/voxel-player/src/avatar/screen.rs`
- Modify: `crates/voxel-player/src/menu/mod.rs`（`Screen::Avatar`、`InventoryMenu::open_avatar`）、`crates/voxel-player/src/settings/controls.rs`（`SettingControl::AvatarScreen` 按钮）、两份语言文件
- Test: `crates/voxel-player/tests/inventory_input/avatar_screen.rs`（在 `main.rs` 里登记模块）

**Interfaces:**
- Consumes: Task 6 的 `AvatarLibrary`、`AvatarSettings`；Task 7 的 `PlayerView::Front`、`ViewToRestore`。
- Produces:
  - 实体命名（测试据此查找）：
    - `"Avatar screen"`
    - `"Avatar entry <id>"`（每行一个模型，default 也有一行）
    - `"Avatar texture"`（循环框）
    - `"Avatar refresh"`
    - `"Avatar open folder"`
  - 按 Y 打开：只在 `InventoryMenu::gameplay` 下响应。
- 文字键：`avatar.title`、`avatar.loading`、`avatar.refresh`、`avatar.open_folder`、`avatar.texture`、`avatar.authors`、`avatar.license`、`avatar.broken`、`settings.avatar`。

- [ ] **Step 1: Write the failing tests**（复用 `captured_scene`、`tap`、`press`、`named`、`click_named`；临时模型目录内放 `copy` 和一个损坏的 `bad`）：
  - `y_opens_and_escape_closes`：按 Y 后 `named("Avatar screen")` 存在，视角为 `Front`；按 Esc 后不存在，视角还原为打开前的值。
  - `clicking_an_entry_requests_it`：点 `"Avatar entry copy"` 后，`AvatarLibrary::loading() == Some("copy")`，加载完成后 `settings.avatar.model == "copy"`。
  - `broken_entry_cannot_be_chosen`：点 `"Avatar entry bad"` 后，`loading()` 为 `None`，设置不变。
  - `texture_cycles`：默认模型有 `default` 和 `blue` 两张贴图；点循环框后 `settings.avatar.texture == "blue"`，右键后回到 `"default"`。
  - `settings_button_opens_it`：设置界面里点 `"AvatarScreen setting"` 打开选择界面。
- [ ] **Step 2: Run** `cargo test -p voxel-player --test inventory_input avatar_screen`，预期失败。
- [ ] **Step 3: Implement**：
  - 布局用 `settings/skin.rs` 的面板、行、按钮和循环框，左侧面板宽度与设置面板一致，右侧留空。
  - “打开模型文件夹”用 `std::process::Command` 按平台调用 `xdg-open`、`open` 或 `explorer`，失败时 `tracing::warn!`。
  - 打开界面时写入 `ViewToRestore` 并切到 `Front`；关闭时还原。
- [ ] **Step 4: Run** `cargo test -p voxel-player`，预期全部通过。
- [ ] **Step 5: Commit**（需用户同意）`feat(player): add the player model screen`

### Task 9: 轮盘界面与配置面板

**Files:**
- Create: `crates/voxel-player/src/avatar/roulette.rs`
- Modify: `crates/voxel-player/src/menu/mod.rs`（`Screen::Roulette`）、`crates/voxel-player/src/avatar/mod.rs`、两份语言文件
- Test: `crates/voxel-player/tests/inventory_input/roulette.rs`

**Interfaces:**
- Consumes: Task 2 的 `Roulette`、`Slot`、`ConfigForm`；Task 4 的 `play_extra`、`stop_extra`、`set_extra_locked`、`variable`、`set_variable`、`run`；Task 6 的 `AvatarSettings.configs`；Task 7 的 `ViewToRestore`（轮盘不切视角，只在打开时保留当前视角，无需写入）。
- Produces:
  - `#[derive(Resource, Default)] pub struct ExtraLock(pub bool)`
  - 实体命名：
    - `"Roulette"`
    - `"Roulette slot <n>"`（当前页第 n 格，0–7）
    - `"Roulette prev"`、`"Roulette next"`
    - `"Roulette stop"`、`"Roulette lock"`
    - `"Config panel"`
    - `"Config form <i>"`（第 i 个配置项的控件）
    - `"Config option <i> <j>"`（radio 的第 j 个选项）
- 文字键：`roulette.stop`、`roulette.lock`、`roulette.back`。

- [ ] **Step 1: Write the failing tests**（用默认模型；需要多于 8 格或子轮盘时，用临时目录里改过 `ysm.json` 的副本 `wide`：root 12 个动画条目，外加一个子轮盘 `#cat`，里面有 `extra3` 和 `#return`）：
  - `z_opens_and_clicking_plays`：按 Z 后 `named("Roulette")` 存在；点 `"Roulette slot 1"`（extra1）后轮盘关闭，`extra_playing() == Some("extra1")`。
  - `sub_wheel_and_return`：`wide` 里点子轮盘格后显示子轮盘的格子，点返回格回到根。
  - `pages_hold_eight`：`wide` 第一页 8 格；点 `"Roulette next"` 后第一格是第 9 个条目。
  - `alt_l_toggles_the_lock`：按住 Alt 时按 L，`ExtraLock` 变为 true，且已传给 `Animator`（播放后 walk 不打断）。
  - `checkbox_sets_and_saves`：点 `"Roulette slot 0"`（配置按钮）打开 `"Config panel"`；点 `"Config form 0"` 后 `variable("v.roaming.red_bow_headdress") == Some(1.)`，`settings.avatar.configs["default"]["v.roaming.red_bow_headdress"] == 1.`。
  - `range_and_radio`：在 `wide` 的按钮里配一个 range（`v.size`，0.2–5，步长 0.1）和一个 radio（A 为 `v.type=0;`、B 为 `v.type=1;`）；拖动滑条到最大后 `variable("v.size") == Some(5.)`；点 `"Config option 1 1"` 后 `variable("v.type") == Some(1.)`，且选项 B 高亮。
  - `configs_are_kept_per_model`：`default` 的配置改完后切到 `copy`，`copy` 的变量不受影响；再切回 `default`，变量恢复为保存的值。
- [ ] **Step 2: Run** `cargo test -p voxel-player --test inventory_input roulette`，预期失败。
- [ ] **Step 3: Implement**：
  - 8 个格子用绝对定位排成一圈，从正上方开始顺时针，圆心在屏幕中央。
  - 配置面板放在右侧，复用 `Skin::slider`、`Skin::switch` 和按钮。
  - 每次修改后，把该模型所有 forms 的 `var` 的当前值写进 `settings.avatar.configs[id]`。
- [ ] **Step 4: Run** `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo fmt --all --check`，预期全部通过、无警告。
- [ ] **Step 5: Commit**（需用户同意）`feat(player): add the animation roulette and config panel`

### Task 10: 实机验证

- [ ] **Step 1:** 给 `avatar_preview` 增加三个镜头：`avatar-screen`（按 Y 后截图）、`roulette`（按 Z 后截图）、`extra`（播放 `extra1` 中途截图）。蝴蝶结开关的对比在 `avatar-screen` 镜头里分别截两张。
- [ ] **Step 2:** 从网上找一个授权允许的社区 zip 模型，或用默认模型改名打成 zip，放进临时模型目录；确认能选中并正确显示，打制和游泳动作由补全提供。
- [ ] **Step 3:** 把截图发给用户：选择界面、换模型前后、轮盘、额外动画、蝴蝶结开关。
