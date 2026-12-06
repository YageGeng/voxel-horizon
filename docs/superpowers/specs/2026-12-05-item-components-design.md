# 物品数据组件与工具耐久

现在一组物品只有“什么物品、几个”两样信息（`ItemStack { item, count }`）。两把石镐永远一模一样，工具挖多久都不会坏。

这一轮照 Minecraft Java 版 1.20.5 起的**数据组件**做法，给物品加上组件系统，第一个用上它的是**工具耐久**：石镐、石斧、石锹挖方块会磨损，用完就坏。以后的自定义名字、装着东西的箱子物品等，都沿用同一套结构。

不做：工具损坏时的碎裂粒子和声音（游戏还没有物品粒子和音效）、攻击扣耐久（还没有战斗）、修复和附魔、铁砧、提示框里显示耐久数值、其他组件（名字、内容物等）。

## 原版的做法

- **原型组件**：每种物品有一组默认组件，比如 `minecraft:max_stack_size`、`minecraft:tool`、`minecraft:max_damage`。
- **堆叠补丁**：每组物品只记录和默认值不同的组件，比如这把镐的 `minecraft:damage`。存档里写成 `components: {"minecraft:damage": 12}`，默认值不写。
- **合并**：只有物品相同、组件也完全相同的两组才能叠在一起（`isSameItemSameComponents`）。
- **耐久**：
  - 带 `tool` 组件的物品挖掉一个硬度不为 0 的方块，耐久消耗 `damage_per_block`（默认 1）。不管是不是对口的工具都扣；草、花这类瞬间破坏的方块不扣。
  - `damage` 达到 `max_damage` 时物品损坏，这一格清空。
  - 石质工具的 `max_damage` 是 131。
  - 有耐久的物品不能叠放：`max_stack_size` 必须是 1。
- **耐久条**：物品图标底部画一条 13 像素宽、2 像素高的黑底，上面是 1 像素高的彩条。
  - 彩条宽度 `round(13 − damage × 13 / max_damage)`。
  - 颜色是色相 `剩余比例 / 3` 的 HSV 纯色：满耐久是绿色，快坏时是红色。
  - 没有磨损（`damage` 为 0）时不画。

## 设计

**原型组件**放在物品定义里：
- 物品 JSON 新增 `max_damage`（可选，正整数）。
- 注册时校验：有 `max_damage` 的物品 `max_stack_size` 必须是 1，否则加载内容包报错。
- `Item` 句柄像现在带 `max_stack_size` 一样带上 `max_damage`，容器和堆叠判断有效性时不用查注册表。原有的 `Item::new` 不变，新增 `with_max_damage`。

**堆叠组件**是新类型 `ItemComponents`，即原版的组件补丁：
- 目前只有 `damage: u16`，默认 0。
- 它可以按位复制（`Copy`），所以 `ItemStack` 仍然是 `Copy`，背包、箱子、掉落物的代码不受影响。以后加入名字、内容物这类不能按位复制的组件时，再把 `ItemStack` 改成 `Clone`。
- 名字避开 Bevy 的 ECS `Component`。

**`ItemStack`**：
- 新增字段 `components`，并新增构造函数 `ItemStack::new(item, count)`，不带组件。现有的结构体字面量都改用它。
- 新增 `stacks_with`：物品和组件都相同才算同一种。
- `is_valid` 增加两条：不可损坏的物品 `damage` 必须为 0；可损坏的物品 `damage` 必须小于 `max_damage`。

**合并、拾取、转移**统一改用 `stacks_with`：
- `ItemStack::merge`：容器插入和地上掉落物合并都走它。
- 容器找可放入格子的 `destinations`。
- 两个格子之间的转移。
- 拾取：新建空格时保留来源的组件，这样捡起磨损的工具后磨损还在。

**挖掘**：`MinedBlock::commit` 成功挖掉方块后，如果手里选中的物品带 `tool` 并且有 `max_damage`，而方块硬度不为 0，就让 `damage` 加 1。达到上限时清空这一格，并记一条日志。

**存档**：
- `SavedStack` 新增 `components` 对象，目前只有 `damage`，默认值不写，例如 `{"item": "horizon:stone_pickaxe", "count": 1, "components": {"damage": 12}}`。
- 读档时得到无效的堆叠（数量或 `damage` 超过上限）直接丢弃。
- 游戏还在内部开发，不兼容旧存档和改过的内容包。

**界面**：
- 物品格子底部画耐久条。快捷栏、背包和箱子面板共用 `hud/slot.rs`；拖动中跟着鼠标的预览（`hud/preview.rs`）也画。
- 尺寸按原版的 16 像素图标等比换算。

**内容**：石镐、石斧、石锹加 `"max_damage": 131`。

## 测试与验收

- `voxel-inventory`：
  - 不同磨损的同种物品不合并；
  - 相同磨损的可以合并；
  - 拾取保留磨损；
  - 转移时，不同组件的两组互换位置，不会合并；
  - `is_valid` 的边界。
- `voxel-assets`：可叠放又有 `max_damage` 的物品加载报错；真实内容包里三把工具的上限是 131。
- `voxel-world`：带磨损的掉落物和箱子物品存档后读回，磨损不变。
- `voxel-player`：
  - 用镐挖石头，镐的 `damage` 加 1；
  - 挖草不扣；
  - 最后一点耐久用完，镐从格子里消失；
  - 背包存档读回后磨损不变。
- 实机（隔离 KWin）：快捷栏里磨损的镐画出耐久条，颜色和宽度随磨损变化。

## 结果

- 全部测试通过（`cargo test --workspace`），clippy 和 fmt 无警告。新增或扩展的测试：
  - `voxel-inventory`：`stacks_with_different_wear_stay_apart`、`wear_breaks_a_tool_at_its_limit`；
  - `voxel-assets`：`max_damage_needs_a_single_item_slot`，并在真实内容包里断言三把石质工具的上限是 131；
  - `voxel-world`：`chests_stacks_and_fluid_ticks_come_back` 增加了箱子里和地上的磨损镐；
  - `voxel-player`：`mining_wears_the_pickaxe_until_it_breaks`，以及背包存档读回后磨损不变。
- 实机（隔离 KWin，1280×720）：镐、斧、锹分别磨损 10、70、125 后，快捷栏和背包面板依次画出长绿条、半长黄条和 1 格红条，和原版公式一致。
- 拖动预览和格子用同一段耐久条代码，但没有单独截图验证。
