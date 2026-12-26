### 现象

暖色主题只换掉了全局表面（标题栏、目录树、预览区、状态栏都是暖昼纸色），编辑器的代码区仍然是组件库默认高亮主题的底色：亮色纯白 `#ffffff`，暗色近黑 `#0a0a0a`，与整个窗口两个色系。

### 复现步骤

1. 启动应用打开任意 `.typ` 文档（亮色或暗色均可）。
2. 对比编辑器代码区与目录树 / 预览区的底色。

### 复现结论

已复现（用户在安装后的构建上指出并附截图；代码级根因见下）。

### 期望 vs 实际

- 期望：编辑器表面是主题的一部分（亮色暖纸、暗色暖炭），语法色与当前观感保持一致。
- 实际：亮色纯白、暗色近黑。

### 根因（代码级）

- 编辑器绘制读 `Theme::editor_background()`：`highlight_theme.style.editor_background`，缺省回落 `input_background()`（`gpui-component` `theme/mod.rs`）。
- `apply_config` 只在主题文件带 `highlight` 段时才替换高亮主题（`theme/schema.rs:1093`）；`crates/tw-app/assets/themes/warm.json` 没有该段，于是暖昼的 `highlight_theme` 保持 `ThemeColor::default()` 的 **Default Light**（`editor.background: #ffffff` + 全套默认语法色），暖夜保持 Default Dark（`#0a0a0a`）。这正是组件默认亮色高亮套（截图里语法色与默认逐项一致）。
- `warm.json` 的 `colors` 段里写的 `editor.background` 等键（`#fbf8ee` 等）落进 `ThemeColor` 字段，编辑器绘制不读它们——写了但没人消费。

### 环境

- 版本 / build：main @ 711b0ce（2026-12-26 安装版）
- 系统 / 设备：macOS 27.2.0 arm64（与平台无关）
- 入口：本地构建

### 证据

- 见 docs/bugs/2026-12-26-editor-surface-not-themed/（用户截图与 gpui-component 1.0.0 的默认主题高亮段摘录）。

### 疑似模块

界面 / 主题

### 其他

- 修复方向：按 Zed 主题格式给两个主题补 `highlight` 段——编辑器表面键用 `colors` 段里已有的暖色设计值（`#fbf8ee` / `#262220`），语法与状态色沿用组件默认套（保持现有观感不变）；`colors` 段的无消费键移除。
- 来源：2026-12-26 用户安装后反馈。
