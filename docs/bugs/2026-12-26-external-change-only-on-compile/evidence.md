# [bug] 文件：外部修改检测只在编译落地时触发，关闭实时预览后基本失效

issue: #65（https://github.com/LiuYinCarl/typst-writer/issues/65）

## 复现结论

已复现（静态核实：代码审读 + 调用点检索；未实机操作）。

## 证据清单

- 唯一调用点：`grep -rn "refresh_external_changes" crates/tw-app/src` 只命中 `workspace.rs:1137`（引擎事件泵 `spawn_engine_pump` 的 `EngineEvent::Compiled` 处理里）与 `workspace/external_change.rs:15`（定义）。
- 设计说明自述权宜：`crates/tw-app/src/workspace/external_change.rs:8-14`——「Runs on compile landings ... the UI toolkit keeps window-activation notifications private, so there is no public re-focus hook to hang this on」。
- 失效条件：`crates/tw-app/src/workspace.rs:1333` 的编译提交受 `self.settings.live_preview` 约束；关闭后编辑不再产生编译落地，也就不再比对磁盘状态。唯一例外是切换标签页（`workspace/documents.rs:173` 无条件 `submit_entry`）。
- 比对本身很轻：`DiskSnapshot::stat`（`external_change.rs:155-161`）只是一次 `metadata()`，按定时器或焦点事件复跑的代价很小。

## 疑似模块

导出 / 文件（外部修改感知）
