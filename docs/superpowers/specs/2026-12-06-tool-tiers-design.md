# 工具等级

照原版 1.21.11 给工具分木、石、铁三级：木镐挖不出铁矿，要先做石镐。同时把石头的掉落改成原版的圆石，石质工具和熔炉改用圆石合成。

不做：金、钻石、下界合金、铜工具；精准采集、时运和掉落表；圆石台阶、楼梯和墙。

## 原版规则

原版每种工具材料有一个“挖了不掉落”的方块标签（`ToolMaterial.incorrectBlocksForDrops`），工具组件按顺序有两条规则：

1. 方块在这个标签里：不算对的工具，不掉落，这条规则不给速度。
2. 方块在工具的 `mineable` 标签里：用工具的速度挖，并且掉落。

所以木镐挖铁矿时，速度仍然是木镐的 2 倍，但按“不对的工具”计时（每点硬度 5 秒，不是 1.5 秒），挖完不掉东西：3 × 5 ÷ 2 = 7.5 秒。石镐挖铁矿是 3 × 1.5 ÷ 4 = 1.125 秒，掉粗铁。

方块不需要工具（`requires_tool` 为假）时，不管用什么挖都掉落，和现在一样。

## 标签

照原版的层级，只加用得上的：

| 标签 | 内容 |
|---|---|
| `#horizon:needs_stone_tool` | 铁矿 |
| `#horizon:incorrect_for_wooden_tool` | `#horizon:needs_stone_tool` |

原版石质和铁质工具挖不出的方块（钻石矿、黑曜石等）这里还没有，所以它们暂时没有这个标签。以后加这些方块时，再照原版补 `needs_iron_tool`、`incorrect_for_stone_tool` 等标签。煤矿、石头、圆石、熔炉都不在里面，木镐能挖。

## 物品数据

工具数据加一个可选字段 `incorrect_for_drops`，写方块标签。木镐、木斧、木锹都写 `horizon:incorrect_for_wooden_tool`（原版同一材料的工具共用这个标签）。标签不存在时，加载内容报错，和 `mineable` 一样。

## 圆石

新方块 `horizon:cobblestone`，照原版：硬度 2，需要工具，镐挖（加进 `#horizon:mineable/pickaxe`），贴图从 Squareful 原样复制 `block/cobblestone.png`。

石头的掉落改成圆石，石台阶仍然掉自己。

## 配方

照原版：

- `#horizon:stone_tool_materials`（石镐、石斧、石锹）和 `#horizon:stone_crafting_materials`（熔炉）的内容从石头改成圆石。
- 新增烧炼配方：圆石烧成石头，200 刻。
- 石台阶仍然用石头合成。

## 测试

- 挖掘：木镐挖铁矿 7.5 秒、不掉落；石镐照旧掉粗铁；木镐挖石头掉圆石。
- 内容加载：工具引用不存在的 `incorrect_for_drops` 标签时报错；随包内容里木质工具的标签包含铁矿、石头掉圆石、新配方存在。
