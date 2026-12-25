# [bug] 预览：编译落地在 UI 线程转换全部页面位图，引擎事件队列满时丢弃最新结果

issue: #66（https://github.com/LiuYinCarl/typst-writer/issues/66）

## 复现结论

已复现（静态核实：代码审读；卡顿程度与队列丢弃未做实测）。

## 证据清单

- 前台转换：`crates/tw-app/src/workspace.rs:1034-1043`，`cx.spawn(async move |this, cx| { ... let pages = output.pages.iter().map(bridge::page_to_render_image).collect::<Result<Vec<_>, _>>() ...`——转换发生在 `this.update` 之前，运行在 GPUI 前台执行器（主线程）上。`bridge::rgba_to_bgra`（`crates/tw-app/src/bridge.rs:17-24`）是整块 `to_vec` 加逐像素 `swap(0, 2)`。
- 对照：同文件的图片复制走 `cx.background_spawn`（`workspace.rs:1619-1623`），注释写明「slow volumes must not freeze the window」。
- 规模来源：引擎每次编译渲染全部页面（`crates/tw-typst-engine/src/actor.rs:202-221`），页面位图总量与页数成正比。
- 丢最新：引擎事件通道为 `bounded::<EngineEvent>(EVENT_CAPACITY)`（`crates/tw-typst-engine/src/lib.rs:66-67`，容量 16，`actor.rs:22`），发送处是 `let _ = events_tx.try_send(EngineEvent::Compiled(...))`（`actor.rs:149`）——满时失败即丢，丢的是刚产生的新输出。
- 应用侧转发：`spawn_engine_pump` 用独立线程把事件搬进 futures 的 unbounded 通道（`workspace.rs:1024-1032`），所以正常情况下引擎通道不会积压；丢弃只在转发线程长时间得不到调度时发生。

## 疑似模块

渲染 / 图形 + 界面 / UI（预览）
