# Hanabi 粒子迁移实施计划

按[设计稿](../specs/2026-12-08-hanabi-particles-design.md)在当前检出目录实施。使用 Bevy 0.20.1、Hanabi 0.20.0 和项目 WESL。游戏事件继续沿用 `MiningDebris`。发射器持有批次参数，GPU 持有逐粒状态。

- [x] **共享体素环境。** 在 `voxel-world/src/particles/terrain/` 管理 GPU 可读的局部方块状态、光场与注册表碰撞盒。绑定给效果更新阶段，按 Y、X、Z 轴扫掠。验证未加载边界、跨格、半砖、伸出原格的围栏和重新采光。
- [x] **碎屑表面。** 在 `voxel-world/src/particles/surface.rs` 从注册表几何和内容包纹理生成效果网格与材质绑定。验证各面 UV、透明纹素筛选及生物群系染色。GPU 着色源使用 `.wesl`。
- [x] **发射与生命周期。** 在 `particles/mod.rs` 和 `particles/effect.rs` 接入三种事件及 Hanabi 资产；替换 `drops` 中的 CPU 生成和逐粒更新。验证同帧多次发射、末击、不同视角、到期和退局。把原逐粒查询的无渲染测试改为发射入口断言，打制预览结合真实渲染验收。
- [x] **真实验收。** 生产插件的离屏 GPU 测试覆盖运动、灯光、轮廓、清理与帧耗时。运行相关 crate 测试、格式和 Clippy。以私有 Wayland 会话运行 `avatar`、`avatar_preview`，记录采样条件、截图和实测结果。
