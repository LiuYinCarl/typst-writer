# [bug] LSP：Windows 上后台不停弹出并重开终端窗口

issue: #84（https://github.com/LiuYinCarl/typst-writer/issues/84）

## 复现结论

无法本地复现（开发机为 macOS，无 Windows 环境：无虚拟机、无交叉工具链；Windows
产物只能由 Release 流水线构建）。用户在 Windows 实机稳定复现。根因由代码与微软文档
确定，见下。

## 用户报告（2027-01-01，原文）

> 在 Windows 上用的时候，它不停地在后台打开一个终端，我觉得很烦，关掉之后它又会打开，然后自己关掉又打开这样子

## 证据清单

- 01-spawn-site.txt：spawn 点与重连策略的代码摘录。
  - `crates/tw-app/src/main.rs:3`：release 版主程序是 GUI 子系统进程，自身没有控制台。
  - `crates/tw-lsp/src/transport.rs:48-54`：tinymist（控制台程序）以默认创建标志 spawn；
    全仓库没有任何 `creation_flags` / `CREATE_NO_WINDOW`。
  - 其余 spawn 点只有 `explorer`（GUI 程序，打开文档 URL 与「在资源管理器中显示」），
    不会产生控制台。
- 02-ms-console-docs.txt：微软文档原文摘录。

## 根因链

1. GUI 进程没有控制台；用创建标志 0 启动一个控制台程序时，子进程继承不到控制台，
   系统为它新建一个，而「新建控制台会产生一个新的控制台窗口」。tinymist 正是控制台
   程序，所以每次 spawn 都弹出一个终端窗口。
2. 「关掉之后它又会打开」：关掉那个控制台窗口等于杀掉 tinymist → `LspEvent::Exited`
   → `LspLink::note_exit` → `schedule_lsp_reconnect` → 重新 spawn → 新窗口。重连预算
   3 次（等待 1 s / 2 s / 4 s），所以会连续重开若干次后才停下。
3. 「自己关掉又打开」：任何一次启动失败（如 `initialize` 超时或出错）都会先拆掉现有
   连接（关掉 tinymist 的 stdin，进程退出，窗口随之关闭），再按退避重连（新窗口）。
   若用户机器上 tinymist 每次都启动失败，就会呈现为窗口自动关了又开、开到预算耗尽。

## 修复方向

`StdioTransport::spawn` 在 Windows 上给 `Command` 加 `CREATE_NO_WINDOW`（0x08000000，
`std::os::windows::process::CommandExt::creation_flags`）：子进程照常以管道通信，但
没有可见控制台窗口。

## 待用户确认（修复后）

状态栏语言服务器一格应停在「tinymist 已连接」。若显示「tinymist 不可用：tinymist
未能启动，已停止重试」，说明服务器本身在该机器上启动失败，请提供应用数据目录下的
`logs/lsp-stderr.log`。

## 疑似模块

LSP / 进程启动（tw-lsp）
