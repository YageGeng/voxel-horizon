# 内容格式迁移到 MC JSON + 命名空间 + 标签（方块拓展性子项目 1）

> 部分现行。第 4.2、5 节的单数组超限报错由[地质分区、岩层与矿脉](2026-12-16-geology-and-ore-veins-design.md)第 2.3 节的分页规则取代。方块和物品贴图最多共 4096 个逻辑层，逐页检查设备上限。

- 日期：2026-11-29
- 状态：待审阅
- 前置：`2026-11-28-voxel-engine-phase1-design.md`（现有 RON 内容格式）
- 范围：方块拓展性四个子项目中的第 1 个。后续：
  - 子项目 2：模型增强（染色槽、面旋转等）；
  - 子项目 3：方块状态增强（multipart、权重随机、uvlock）；
  - 子项目 4：属性与行为。

第 2、3 项和第 4 项的首批行为已通过木栅栏与栅栏门验收。实现范围和验证步骤见[模型、状态与行为实施计划](../plans/2026-11-29-block-models-states-behaviors.md)。

## 1. 背景与目标

现有内容是自有 RON 格式：
- `blocks/*.block.ron` 定义方块：属性、变体、贴图槽、碰撞、渲染层；
- `models/*.model.ron` 定义形状（`Cuboid` / `Cross`）；
- `textures/blocks/*.png` 加 `*.anim.ron` 定义贴图；
- 另有 `worldgen.ron`、`hotbar.ron`。

所有引用都是不带命名空间的裸名字。

**目标**
1. 内容彻底迁到 MC JSON 结构：方块状态、模型（`parent` / `textures` / `elements`）、`.png.mcmeta`。字段名和语义与 MC 一致。
2. 所有 ID 改为 `命名空间:路径`；内置命名空间为 `horizon`。
3. 新增方块标签（可嵌套），并接入一个真实用途：放置时可替换的方块。
4. 世界生成配置和快捷栏也迁到 JSON，引用一律用 `ns:name`。
5. 迁移后画面、地形、交互与迁移前一致：网格逐面一致（十字草除外，见 §4.3），截图一致，测试全绿。

**非目标**
- 不做多内容包叠加（以后再加，目录结构为它留好位置）。
- 不做 multipart、权重随机、uvlock（子项目 3）。
- 不做染色、面旋转、`shade`、`ambientocclusion` 开关（子项目 2）。
- 不做方块行为（子项目 4）。
- 不使用 `minecraft` 命名空间，不附带任何 MC 资源。

## 2. 目录与 ID

内置内容包位于 `assets/content/`，结构与 MC 资源包/数据包一致：

```
assets/content/
  assets/horizon/
    blockstates/<block>.json         -> 方块状态，ID horizon:<block>
    models/block/<model>.json        -> 模型，ID horizon:block/<model>
    textures/block/<tex>.png         -> 贴图，ID horizon:block/<tex>
    textures/block/<tex>.png.mcmeta  -> 动画（可选）
  data/horizon/
    block/<block>.json               -> 方块数据（见 §3.4）
    tags/block/<tag>.json            -> 方块标签，ID horizon:<tag>
    worldgen/settings.json           -> 世界生成配置
    hotbar.json                      -> 快捷栏
assets/shaders/                      -> 不变
```

- 命名空间是 `assets/content/assets/` 与 `assets/content/data/` 下的一级目录名。本期只有 `horizon`，但加载代码按目录发现命名空间，不写死。
- **`ResourceLocation`**：`voxel-block` 中的值类型 `{ namespace, path }`。
  - 实现 `FromStr`、`Display`、`Ord`、`Hash`。
  - 字符集与 MC 一致：命名空间 `[a-z0-9_.-]`，路径另加 `/`。非法字符报错，错误里带原文。
  - 不写命名空间时默认为 `horizon`。这与 MC 默认 `minecraft` **有意不同**，在代码注释中写明。
- 一个方块必须同时有 `blockstates/<b>.json` 和 `data/<ns>/block/<b>.json`。缺任一个，启动报错并写明方块 ID。

## 3. 格式

### 3.1 模型（`models/block/*.json`）

支持的字段：

```json
{
  "parent": "horizon:block/cube",
  "textures": { "particle": "#side", "end": "horizon:block/trunk_top" },
  "elements": [
    { "from": [0, 0, 0], "to": [16, 16, 16],
      "rotation": { "origin": [8, 8, 8], "axis": "y", "angle": 45, "rescale": true },
      "faces": { "up": { "texture": "#end", "cullface": "up", "uv": [0, 0, 16, 16] } } }
  ]
}
```

- **`parent` 继承**：
  - 子模型的 `textures` 覆盖父模型同名变量；
  - 子模型有 `elements` 时整体替换父模型的 `elements`，与 MC 一致；
  - 继承链最深 32 层，出现循环时报错并列出链路。
- **贴图变量**：值为 `#var` 时继续解析，直到得到贴图 ID。解析不到、或变量互相引用成环，就报错。
- **`elements`**：坐标单位 0..16。`faces` 的键为 `down/up/north/south/west/east`，与 MC 方向一致。每个面支持：
  - `texture`（必填，通常是 `#var`）；
  - `cullface`（可选）；
  - `uv`（可选，`[u1, v1, u2, v2]`，单位 0..16）。
- **自动 UV**：没写 `uv` 时按 MC 规则从 `from`、`to` 推导：

  | 面 | uv |
  |---|---|
  | down | `[x1, 16-z2, x2, 16-z1]` |
  | up | `[x1, z1, x2, z2]` |
  | north | `[16-x2, 16-y2, 16-x1, 16-y1]` |
  | south | `[x1, 16-y2, x2, 16-y1]` |
  | west | `[z1, 16-y2, z2, 16-y1]` |
  | east | `[16-z2, 16-y2, 16-z1, 16-y1]` |

- **元素旋转**：
  - 单轴（`x/y/z`），角度属于 {-45, -22.5, 0, 22.5, 45}，绕 `origin` 旋转；
  - `rescale: true` 时，按 `1/cos(angle)` 拉伸垂直于旋转轴的两个方向，与 MC 一致；
  - 其他角度报错。
- **宽松处理**：MC 有、本期不支持的字段（`display`、`gui_light`、`ambientocclusion`、`shade`、`tintindex`、面的 `rotation`）读入后忽略，不报错。未知字段同样忽略。

### 3.2 方块状态（`blockstates/*.json`）

```json
{ "variants": {
    "axis=y": { "model": "horizon:block/log" },
    "axis=x": { "model": "horizon:block/log", "x": 90, "y": 90 } } }
```

- 键是逗号分隔的 `属性=值`。没有属性的方块用 `""`。
- 一个状态匹配**所有键值都与它相同**的变体，键可以只写部分属性（未写的属性匹配任意值），与 MC 一致。
  - 多个变体都匹配时，取文件中最先出现的。
  - 某个状态一个都匹配不上，启动报错并写明方块和状态。
- 值的字段：
  - `model`（必填）；
  - `x`、`y`（0/90/180/270，先绕 x 再绕 y，方向与 MC 一致）。
- 值为数组（权重随机）或文件含 `multipart` 时，本期启动报错，错误信息写明"子项目 3 支持"。不静默忽略，因为忽略会让画面出错。

### 3.3 动画（`*.png.mcmeta`）

- 支持 `{"animation": {"frametime": N}}`，单位是游戏刻，1 刻 = 0.05 s，缺省为 1。
- 竖条帧格式与现在相同。
- `frames`、`interpolate` 等字段：打一条 `tracing::warn!`（写明贴图 ID 和字段名），然后忽略。
- 没有 mcmeta 的竖条贴图：仍按现有规则报尺寸错误。

### 3.4 方块数据（`data/<ns>/block/*.json`，自有格式，严格）

```json
{ "properties": { "axis": ["y", "x", "z"] },
  "solid": true, "selectable": true,
  "render_layer": "opaque", "cull_same": false }
```

- `properties`：属性名 → 可取值列表，第一个为默认值。状态编号规则与现在一致。
- `render_layer`：`opaque` / `cutout` / `translucent`。
- `selectable` 缺省 `true`，`cull_same` 缺省 `false`。
- 未知字段报错，用来抓拼写错误。

### 3.5 标签（`data/<ns>/tags/block/*.json`）

```json
{ "replace": false, "values": ["horizon:water", "#horizon:plants"] }
```

- 支持 `#` 嵌套引用；循环引用报错并列出链路。
- 引用不存在的方块或标签时报错。MC 中的 `{"id": ..., "required": false}` 写法本期不支持，遇到时报错。
- 结果在注册表构建时展开，按状态缓存成位集；运行时查询是 O(1)。
- 接口：`BlockRegistry::tag(&ResourceLocation) -> Option<TagId>` 和 `BlockRegistry::has_tag(BlockId, TagId) -> bool`。

**接入用途**：`horizon:replaceable` 标签。
- 放置方块时，目标格的方块属于这个标签，或者是空气，才允许放置。
- 取代现在 `Placement::replaces_solid` 中"非实心即可替换"的判断。
- 内置内容里这个标签包含 `horizon:water` 和 `horizon:tall_grass`，与现在的行为一致。

### 3.6 世界生成与快捷栏（自有格式，严格）

- `worldgen/settings.json`：字段与现在的 `worldgen.ron` 一一对应，方块引用改为 `ns:name`。
- `hotbar.json`：`["horizon:grass", ...]`。

## 4. 代码改动

### 4.1 `voxel-block`

- 新增 `ResourceLocation`（`location.rs`）。
- 新增 `schema/` 模块，按内容文件分文件存放数据类型（`blockstate.rs`、`model.rs`、`block_data.rs`、`tag.rs`、`mcmeta.rs`，`FromJson` 在 `mod.rs`）：`BlockStateFile`、`ModelFile`（含 `ElementFile`、`FaceFile`、`RotationFile`）、`BlockDataFile`、`TagFile`、`McMeta`。旧 `def.rs` 的 RON 类型删除；`Face`、`Layer`、`Axis` 直接用小写名反序列化，不另建镜像类型。用 serde 反序列化：
  - MC 格式不加 `deny_unknown_fields`；
  - 自有格式加 `deny_unknown_fields`。
- 新增 `ModelResolver`（操作结构体）：借用模型表，解析 `parent` 链和贴图变量，产出扁平化的 `ResolvedModel`（元素列表 + 已解析为贴图 ID 的面）。
- `BlockBaker` 改为烘焙 `ResolvedModel`：
  - 每个元素的每个面，按自动 UV 或给定 UV、元素旋转、方块状态旋转生成 `BakedFace`；
  - `cull`、`ao_face`、`tile`（贪心合并键）的判定规则不变：面在单元边界上，且盖满整面。
- 删除 `Shape::Cross` 和 `CROSS_QUADS`。十字草改由 `horizon:block/cross` 模型的两个 45° 旋转元素表达。
- `RegistryBuilder` 的输入改为按 `ResourceLocation` 索引的各类文件；`BlockDef.name` 改为 `ResourceLocation`；新增标签表。

### 4.2 `voxel-assets`

- 新增 `serde_json` 依赖：在根 `Cargo.toml` 的 `[workspace.dependencies]` 中声明，子 crate 用 `{ workspace = true }`。
- 加载器：
  - Bevy 只按扩展名选加载器，所以 `.json` 统一加载为原始文本（`JsonAsset`），`.mcmeta` 同理；
  - 组装阶段按路径判断文件类型、推出 `ResourceLocation`，再用 `serde_json::from_str` 解析，错误保留行列号；
  - 用一次 `load_folder("content")` 加载整个内置包。
- `ContentStats` 增加标签数量；启动日志写明命名空间列表。
- **贴图数组层数检查**：
  - 组装时读取设备的 `max_texture_array_layers`（主世界的 `RenderDevice` 资源；无渲染的测试环境没有这个资源，跳过检查）。
  - 层数（含动画帧）超过上限就报错，错误里写明实际层数、上限和动画最多的几张贴图。
  - 仍使用贴图数组，不引入 atlas：数组支持贪心合并的重复寻址、没有边缘渗色、动画只需换层号。atlas 留给以后的 2D 精灵（物品图标、界面）。

### 4.3 内容迁移

- 16 个方块、7 个模型、16 张贴图（连同 `LICENSE-kenney.txt`）、1 个动画、世界生成、快捷栏全部转换成新格式。
- 现有"方块提供贴图槽"的写法改成 MC 写法：每个方块有自己的模型文件，用 `parent` 指向基础模型并绑定贴图（例如 `horizon:block/log` 的 parent 是 `horizon:block/cube_column`）。
- 基础模型：`block`、`cube`、`cube_all`、`cube_column`、`cube_bottom_top`、`orientable`、`cross`、`slab`、`slab_top`。
- **十字草的几何会变**：MC 的 cross 模型是从 0.8 到 15.2、绕中心旋转 45° 并拉伸，不完全贴着对角线，比现在略窄。这是采用 MC 格式后的预期变化，用截图确认，不要求逐面一致。
- 旧的 `blocks/`、`models/`、`textures/blocks/`、`worldgen.ron`、`hotbar.ron` 和 RON 加载器全部删除，不保留两套格式。

### 4.4 下游

- 世界生成：`WorldgenIds::resolve`、矿物和方块引用改用 `ResourceLocation`。
- 玩家：快捷栏和放置判断（§3.5）。
- 测试夹具：`voxel-world/tests/common`、`voxel-player/tests/common`、`voxel-mesh` 和 `voxel-worldgen` 的 benches 及测试，都改用新数据类型构建注册表。

## 5. 错误处理

- 所有内容错误在启动的组装阶段报出，进入现有的 `ContentFailure` 流程。错误信息包含文件路径或 ID，以及出错的字段或值。
- 新增的错误类型：
  - ID 非法；
  - 继承链循环 / 过深；
  - 贴图变量未解析 / 成环；
  - 状态未匹配到任何变体；
  - 不支持的特性（multipart、权重随机、`required` 标签项）；
  - 标签循环 / 引用缺失；
  - 方块缺少状态文件或数据文件；
  - 元素旋转角度非法；
  - 贴图数组层数超过设备上限。

## 6. 测试

**`voxel-block`**
- `ResourceLocation`：解析与默认命名空间；非法字符报错；`Display` 往返一致。
- 模型：
  - 继承覆盖贴图、子 `elements` 替换父 `elements`；
  - 循环与超深链报错；
  - 变量成环报错。
- 自动 UV：六个面的结果与 §3.1 表格一致（用一个非整块元素，如台阶）。
- 元素旋转：MC cross 模型（0.8..15.2，45°，`rescale`）烘焙后的角点 x、z 恰为 0.05 / 0.95（误差 1e-5）；非法角度报错。
- 方块状态：部分键匹配、无属性 `""`、未匹配报错、`multipart` 和数组值报错。
- 宽松与严格：MC 格式的未知字段被忽略；`BlockDataFile` 的未知字段报错。
- 标签：嵌套展开、循环报错、缺失引用报错、`has_tag` 查询。
- 旋转方向：`orientable` 在 `facing=east` 时正面朝东；横放原木（x:90, y:90）的端面朝东。与现有测试保持一致。

**`voxel-assets`**
- 内置内容整体加载成功，方块、状态、贴图层、动画数量与迁移前相同。
- mcmeta 的 `frametime` 换算为毫秒，不支持的字段只警告。
- 层数检查：上限设为小于实际层数时报错，信息里含层数和上限；没有 `RenderDevice` 时不检查。

**集成**
- 迁移前后对同一批区块（固定种子）生成网格：除十字草外，`solid` 和 `translucent` 的顶点数据逐项一致。实现方式：迁移前先导出参考数据，迁移后比对，比对完删除参考文件。
- `horizon:replaceable`：能在水和草丛上放置方块，不能在石头上放置。
- `static_chunk` 和 tour 截图与迁移前一致（十字草略窄）。
- `cargo test --workspace` 全绿，`cargo clippy -- -D warnings` 无警告。
