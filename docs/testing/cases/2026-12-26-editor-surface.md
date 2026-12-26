# 测试用例：编辑器表面跟随暖色主题（#82）

- 对比范围：`d5f8793..5aea35a`
- 生成时间：2026-12-26
- 关联 issue / PR：#82

## 改动清单

| 文件 | 变更 | 覆盖分组 | 说明 |
|---|---|---|---|
| `crates/tw-app/assets/themes/warm.json` | 修改 | 编辑器表面 | 两个主题各补 `highlight` 段（编辑器表面用暖色值，语法/状态色沿用默认套）；`colors` 段无消费者的 editor.* 键移除 |
| `crates/tw-app/src/theme.rs` | 修改 | 编辑器表面 | 新增回归测试 |

## 用例

### CASE-01 编辑器表面与主题同色系

- 覆盖：`crates/tw-app/assets/themes/warm.json`、`crates/tw-app/src/theme.rs`
- 前置条件：调试构建已就绪；`TW_APP_DATA_DIR=/tmp/tw-editor-theme-check`（避免动真实设置）。
- 步骤：
  1. `TW_THEME=light TW_APP_DATA_DIR=/tmp/tw-editor-theme-check make run`，打开任意 `.typ` 文档。
  2. 观察编辑器代码区与目录树 / 预览区的底色。
  3. `TW_THEME=dark TW_APP_DATA_DIR=/tmp/tw-editor-theme-check make run`，再看一遍。
- 预期：
  1. 编辑器代码区是暖纸色（接近 `#fbf8ee`），与全窗暖昼色系一致；不再是纯白。
  2. 编辑器底为暖炭（接近 `#262220`），与全窗暖夜一致；不再是近黑 `#0a0a0a`。
  3. 两种模式下语法高亮颜色与修复前相同（蓝标题、绿字符串、红数字），活动行与行号在两种底色上都可读。
- 自动化：`theme::tests::editor_surface_follows_the_warm_pair`（旧 json 上红：亮色解析为纯白 `l: 1.0`）。

## 未覆盖 / 说明

- 语法与状态色沿用组件默认套，无行为变化，由 CASE-01 第 3 步目检覆盖。
