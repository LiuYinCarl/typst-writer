# [bug] 预览：放大后按住左键无法拖动平移（Windows 鼠标无法触达横向溢出内容）

issue: #52（https://github.com/LiuYinCarl/typst-writer/issues/52）

## 复现结论

已复现（复现方式：Windows 实测，报告人现场复现；macOS 未做活体实测，代码级确认同一缺失）。

代码级确认要点（2026-12-20，main @ 89d4a7f）：

- `crates/tw-app/src/preview.rs` 的 `preview-scroll` 滚动区：只有 `.overflow_scroll()`、
  `.track_scroll()`、`.on_scroll`（`is_zoom_scroll` 分流 Cmd/Ctrl 滚轮缩放）；
  `controls.rs::with_zoom_gestures` 加 `on_scroll` 缩放与 `on_pinch` 捏合。
- 每页只有 `.on_mouse_down(MouseButton::Left, ...)` 的点击跳源（mouse-down 即触发）。
- 全文件无 `on_drag` / mouse-move 平移路径；grep 证据：
  `grep -n "drag\|on_mouse\|on_pinch" crates/tw-app/src/preview.rs` 仅命中上述三处。
- 本机（macOS 27.2 arm64）GPUI 窗口不接收合成鼠标按下/键盘事件（此前已验证），
  活体点击复现被环境阻断；修复轮以 headless UI 探针断言现状（拖动后滚动偏移不变）。

## 证据清单

- 报告人 Windows 实测描述（会话记录，2026-12-20）：放大预览后长按左键无法拖动平移；
  macOS 未测试。
- 代码定位：`preview.rs` 滚动区无 pan 处理器（见上）；`overflow_scroll` 注释的
  双轴可达承诺与 Windows 桌面鼠标输入路径矛盾。

## 疑似模块

界面（tw-app 预览滚动区交互层）
