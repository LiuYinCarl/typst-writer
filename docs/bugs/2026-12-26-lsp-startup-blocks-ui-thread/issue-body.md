### 现象

语言服务器链路在启动与故障时有三处缺口，均在 `crates/tw-app/src/workspace/lsp.rs`：

1. **UI 线程阻塞**：窗口构造期在主线程同步调用 tinymist 的 `initialize` 请求，默认超时 5 秒。tinymist 冷启动慢或挂起时，窗口在首帧之前卡住。
2. **失败静默**：`tw_lsp::spawn` 失败时 `Err(_) => return`，没有日志、没有界面提示；Release 构建默认不安装日志后端（`TW_LOG` 未设置时 `log` 记录全部丢弃）。
3. **不重连**：服务进程退出后 `LspEvent::Exited` 只清空状态与 providers，`spawn_lsp` 全仓只有启动时的一个调用点，之后补全、hover、语义高亮不再恢复。

预期：启动不因语言服务器卡顿；不可用时用户可见；意外退出后有恢复路径。

### 复现步骤

1. 阻塞：调用链唯一——`WorkspaceView::with_storage`（`workspace.rs:755`）→ `spawn_lsp`（`lsp.rs:8`）→ `client.initialize`（`lsp.rs:41`）→ `request`（`tw-lsp/src/client.rs:676`）→ `reply_rx.recv_timeout(request_timeout)`（`client.rs:698`），全程位于 `run()` 里 `open_window` 回调的主线程。
2. 静默：PATH 与可执行文件同目录都没有 tinymist 时启动——`lsp.rs:31` 直接返回，无任何输出，界面上也没有状态提示。
3. 不重连：手动结束 tinymist 进程——补全与诊断消失且不再恢复。

### 复现结论

已复现（复现方式：代码审读 + 调用点检索，命令与输出见证据目录；阻塞时长未做真机计时）。

### 期望 vs 实际

- 期望：`initialize` 在后台任务里完成，结果回到 UI 线程后再接线；spawn / initialize 失败至少写 `log::warn!` 并在状态栏给出可见提示；`Exited` 之后有受限次数的自动重连（或手动重连入口）。
- 实际：同步阻塞、静默失败、无恢复。

### 环境

- 版本 / build：main @ 0a7366c
- 系统 / 设备：与平台无关
- 入口：本地 Debug / Release 均如此

### 证据

- 见 docs/bugs/2026-12-26-lsp-startup-blocks-ui-thread/

### 疑似模块

网络 / 接口（语言服务器） + 界面 / UI

### 其他

- 关联 #54：Windows 未安装 tinymist 时「补全不弹出」且无任何提示，正是第 2 点的用户可见后果。
- 来源：2026-12-26 全量代码 review。
