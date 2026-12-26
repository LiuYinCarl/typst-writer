# [bug] 界面：编辑器表面不跟随主题，亮色白底暗色近黑

issue: #82（https://github.com/LiuYinCarl/typst-writer/issues/82）

## 复现结论

已复现（用户截图 + 代码走读：高亮主题未随暖色对替换）。

## 证据清单

- 01-user-report-light.png：用户报告的截图——亮色下编辑器纯白，目录树/预览区暖纸色。
- 02-gpui-component-default-highlight.json：gpui-component 1.0.0 `default-theme.json` 的
  highlight 段摘录——Default Light 的 `editor.background: #ffffff`、Default Dark 的
  `#0a0a0a`，与现象吻合。
- 根因链：`warm.json` 无 `highlight` 段 → `apply_config` 不替换高亮主题 →
  暖昼/暖夜各保持 Default Light/Dark 高亮套；`colors` 段的 editor.* 键无消费者。

## 疑似模块

界面 / 主题
