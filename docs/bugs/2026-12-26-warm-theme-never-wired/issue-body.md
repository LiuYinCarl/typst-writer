### 现象

f7c6cca 引入的暖色主题对——「暖昼」（奶油纸亮色 `#faf6ea`）与「暖夜」（琥珀炭暗色 `#262220`）——从未在应用里生效：`crates/tw-app/src/theme.rs` 的 `install` 与 `apply` 在整个 workspace 没有任何调用点。启动、`TW_THEME` 环境变量、视图菜单的外观切换走的都是 `lib.rs::apply_theme_preference`，它只做 `Theme::change` / `Theme::sync_system_appearance`，不换入暖色对，界面显示的是 gpui-component 的默认主题。预期：暖色对是两种模式的全局主题（合并提交 `6abea7f` 的说明与 `theme.rs` 的模块文档都是这样描述的）。

### 复现步骤

1. 启动应用（`make run`），或用 `TW_THEME=dark` / `TW_THEME=light` 强制外观。
2. 对照 `crates/tw-app/assets/themes/warm.json`：暗色背景应为 `#262220`，亮色背景应为 `#faf6ea`。
3. 实际是默认主题的冷灰与纯黑。
4. 代码侧核实：`grep -rn --include='*.rs' "theme::install\|theme::apply\|crate::theme" crates/` 只命中 `theme.rs` 自身。

### 复现结论

已复现（复现方式：代码审读 + git 历史核实，命令与输出见证据目录；真机截图待补）。

### 期望 vs 实际

- 期望：`run()` 在 `gpui_component::init` 之后调用 `theme::install`；所有外观切换经 `apply_theme_preference → theme::apply` 换入暖色对。
- 实际：`theme::install` 从未被调用；`apply_theme_preference`（`crates/tw-app/src/lib.rs:164`）不含暖色换入。合并提交 `6abea7f` 只新增了 `warm.json` 与 `theme.rs` 两个文件，没有改动 `lib.rs`——接线从交付那一刻起就缺失。

### 环境

- 版本 / build：main @ 0a7366c（自 f7c6cca / 合并 6abea7f 起）
- 系统 / 设备：与平台无关
- 入口：本地 Debug / Release 均如此

### 证据

- 见 docs/bugs/2026-12-26-warm-theme-never-wired/

### 疑似模块

界面 / UI（主题接线）

### 其他

- `theme.rs` 的单测 `warm_pair_projects_warm_backgrounds_for_both_modes` 只验证函数本身，接线缺失时依然全绿。
- 来源：2026-12-26 全量代码 review。
