# [bug] 编辑器：补全菜单不弹出——请求位置用了词首而非光标

issue: #54（https://github.com/LiuYinCarl/typst-writer/issues/54）

## 复现结论

立案假设（请求位置词首导致候选为空）被探针实测推翻：词首/光标两种位置 tinymist
均返回 figure 条目（词首 232 条通用项含 figure 系列；光标位精确 3 条）。

真实 tinymist 进程的 headless 端到端测试证明完整链路可用：真实键入 `#fig` →
菜单真实弹出、候选为服务端返回（tests/ui_render/completions.rs
`tinymist_completions_arrive_when_typing_a_trigger`，7b6a156 合入，无 tinymist
环境自动跳过）。

## 证据清单

- `01-completion-menu-macos.png`：macOS 实机截屏（completion-demo 演示程序，
  真实应用窗口 + 真实 tinymist 桥接 + 程序内唤起），`#fig` 下弹出 figure 系列
  候选，状态栏显示「tinymist 已连接」。
- 真机不可见的剩余嫌疑转 needs-info：Windows 环境 tinymist 是否安装（应用不
  自带语言服务器）、文档是否已保存、tinymist 冷启动时延、TW_LOG=1 日志。
