issue: #91（https://github.com/LiuYinCarl/typst-writer/issues/91）

# [bug] 界面：Windows 标题栏工具栏按钮落在拖动命中区，点击变成拖窗口且无响应

## 复现结论

已复现（代码级 + Windows 发布版运行环境核实；Windows 真机鼠标点击未能由本会话注入）。

环境：Windows，`typst-writer v0.1.0-r127`（main @ 4ec118a）。

- 用户在 Windows 上报告：标题栏工具栏里「切换编辑区和预览区」等功能有 bug，整体操作不流畅。
- 触发路径：标题栏右侧工具栏的 8 个按钮——切换预览位置（`btn-side`）、符号面板、显示/隐藏编辑器、显示/隐藏预览、目录树、独立公式、诊断、导出 PDF。
- 预期：点击后立即执行对应命令，编辑器/预览的隐藏、恢复与换边正常。
- 实际：这些点击落在窗口拖动（caption）命中区，被系统当成按住标题栏拖动窗口，按钮的
  `on_click` 收不到 release，命令不执行；窗口跟随指针移动，表现为「点不动 / 拖窗口 /
  很卡」。编辑器被折叠后无法用同一个工具栏按钮恢复。

## 证据清单

- `01-titlebar-drag-chain.txt`：gpui-component 1.0.0 / gpui 0.3.0 / gpui_platform_windows 0.3.0
  的源码摘录与行号，完整链路见 `evidence.md`。
- 本地运行 `agent status` 证实进程与动作分发正常（`toggle-editor-pane` 通过 agent 直接分发
  可以改变状态，说明不是状态机问题，而是 Windows 鼠标命中路径问题）。
- 新增 UI 测试 `title_bar_toolbar_sits_outside_the_window_drag_region`
  （`crates/tw-app/tests/ui_render/pane_visibility.rs`）钉住「拖动区不覆盖工具栏与窗口按钮」。

## 疑似模块

界面 / UI（标题栏、Windows 输入命中测试）

## 验证（Windows，rustc 1.101.0，debug 构建）

- `cargo test -p tw-app --test ui_render pane_visibility::`：9 passed，含新增
  `title_bar_toolbar_sits_outside_the_window_drag_region` 与既有的
  `toolbar_buttons_toggle_their_panes_round_trip`。
- `cargo test -p tw-app --lib assets::tests`：9 passed；窗口控制图标改由
  `Lucide` 表提供，组件库图标扫描门禁仍绿。
- `cargo clippy -p tw-app --lib -- -D warnings`：通过。
- `cargo build -p tw-app` 后以隔离 `TW_APP_DATA_DIR` 启动 Windows debug 版：
  `agent status` 正常，`toggle-preview-side` / `toggle-editor-pane` /
  `toggle-preview-pane` 往返后状态符合预期，标题栏渲染未触发缺图标断言。
- `cargo test -p tw-app --test ui_render` 全量在 Windows 上 122 passed、7 failed；
  失败项均为既有 macOS 假设（快照 CRLF、`cmd-*` 按键、撤销平台按键与选区语义），
  与标题栏改动无关。
- 未做 Windows 真机鼠标点击复验：本会话无法向该应用注入前台鼠标输入；根因链由
  依赖源码行号与新布局断言（拖动区右边界在工具栏左边界之前）固定。
