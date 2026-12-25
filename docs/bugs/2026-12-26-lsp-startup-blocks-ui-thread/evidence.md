# [bug] LSP：启动在 UI 线程同步等待 initialize，spawn 失败静默返回且退出后不重连

issue: #58（https://github.com/LiuYinCarl/typst-writer/issues/58）

## 复现结论

已复现（静态核实：代码审读 + 调用点检索；阻塞时长未做真机计时）。

## 证据清单

- 调用点唯一：`grep -rn "spawn_lsp(" crates/tw-app/src` 只有 `workspace.rs:755`（调用）与 `workspace/lsp.rs:8`（定义），没有任何重连路径。
- 阻塞链路：`crates/tw-app/src/workspace/lsp.rs:41` 在 `spawn_lsp` 里同步调用 `client.initialize`；`crates/tw-lsp/src/client.rs:676` 的 `request` 在 `client.rs:698` 执行 `reply_rx.recv_timeout(self.inner.request_timeout)`，默认值 5 秒（`client.rs:144`）。`spawn_lsp` 由 `crates/tw-app/src/workspace.rs:755` 在 `with_storage` 构造期调用，而 `with_storage` 位于 `lib.rs:623` 的 `run()` 中 `open_window` 回调内（主线程）。
- 静默失败：`lsp.rs:29-32` 对 `tw_lsp::spawn` 的结果是 `Err(_) => return`，错误值被丢弃、无日志。
- 日志默认关闭：`crates/tw-app/src/logger.rs` 只在 `TW_LOG` 设置时安装后端，否则 `log::warn!` 等记录全部丢弃。
- 不重连：`lsp.rs:123-135` 的 `LspEvent::Exited` 分支置 `self.lsp = None` 并清空 providers，没有后续动作。

## 疑似模块

网络 / 接口（语言服务器） + 界面 / UI
