### 现象

在 Windows 上运行时，后台不停弹出一个终端窗口。手动关掉后它很快又打开；还会出现窗口自己关掉、随后又打开的情况。预期：GUI 编辑器不应在桌面弹出任何控制台窗口。

### 复现步骤

1. Windows 上启动 typst-writer（release 版，`windows_subsystem = "windows"`）。
2. 观察任务栏 / 桌面：出现一个属于 tinymist 子进程的控制台窗口。
3. 关掉它 → 约 1 秒后再开一个；若该机器上 tinymist 启动失败，则窗口自动关闭又重开，直到重连预算（3 次，等待 1 s / 2 s / 4 s）耗尽。

### 复现结论

无法本地复现（真机-only：开发机为 macOS，无 Windows 环境；用户在 Windows 实机稳定复现）。根因由代码与微软文档确定，见下。

### 期望 vs 实际

- 期望：语言服务器子进程在后台静默运行，没有可见窗口。
- 实际：每次 spawn tinymist 都弹出一个控制台窗口；重连会再弹。

### 根因（代码级）

- `crates/tw-app/src/main.rs:3`：release 版主程序是 GUI 子系统进程，自身没有控制台。
- `crates/tw-lsp/src/transport.rs:48-54`：tinymist（控制台程序）用默认创建标志 spawn。按微软文档，创建标志为 0 时子进程「继承父进程的控制台」，而 GUI 进程没有控制台可继承，系统于是新建一个——「新建控制台会产生一个新的控制台窗口」。
- 重开：关掉窗口即杀掉 tinymist → `LspEvent::Exited` → `schedule_lsp_reconnect` → 重新 spawn；启动失败时先拆连接（关 stdin，窗口随之关闭）再重连，呈现为自动关了又开。
- 修复：Windows 上 spawn 时加 `CREATE_NO_WINDOW`（0x08000000）。

### 环境

- 版本 / build：main @ 61d5909 之前的全部 release（自 tinymist 随包附带起）
- 系统 / 设备：Windows（用户实机）
- 入口：GitHub Release 的 `typst-writer-<版本>-windows-x86_64.zip`

### 证据

- 见 docs/bugs/2027-01-01-lsp-console-window-windows/（spawn 点代码摘录与微软文档原文）。

### 疑似模块

LSP / 进程启动（tw-lsp）

### 其他

- 修复后请在 Windows 上确认状态栏语言服务器一格停在「tinymist 已连接」；若显示「tinymist 不可用：tinymist 未能启动，已停止重试」，请附应用数据目录下的 `logs/lsp-stderr.log`。
- 来源：2027-01-01 用户 Windows 实机反馈。
