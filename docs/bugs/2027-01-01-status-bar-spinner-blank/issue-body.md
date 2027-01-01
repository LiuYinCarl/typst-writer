### 现象

编译进行中时，状态栏只显示「编译中」文字，旁边的加载旋转图标不显示（一直空白）。

### 复现步骤

1. 打开一个足够大的 `.typ` 文档触发一次耗时可见的编译（或暂停 / 恢复实时预览）。
2. 看状态栏编译状态一格：文字在，旋转图标缺失。

### 复现结论

已复现（资源层：macOS 上单元级探针，`Assets` 对 `icons/loader.svg` 返回 `None`，对照项正常；与平台无关）。

### 期望 vs 实际

- 期望：编译中显示旋转的加载图标。
- 实际：图标位置空白。

### 根因（代码级）

- `crates/tw-app/src/status_bar.rs:80`：`CompileStatus::Compiling` 时渲染 `Spinner::new()`；gpui-component 1.0.0 的 `Spinner` 默认图标是 `IconName::Loader` → `icons/loader.svg`（`spinner.rs:25`）。
- 应用的手挑图标表（`crates/tw-app/src/assets.rs`）里只有 `loader-circle.svg`（bb7d4a1 加入），而 gpui-component 1.0.0 源码里没有任何 `IconName::LoaderCircle` 引用——加的是一个没人请求的图标，真正请求的 `loader.svg` 一直缺着。
- gpui 的 svg 元素在资源加载失败时什么都不画（`elements/svg.rs:196-199`）。

### 环境

- 版本 / build：全部 release（自 bb7d4a1 起）
- 系统 / 设备：所有平台
- 入口：任意

### 证据

- 见 docs/bugs/2027-01-01-status-bar-spinner-blank/（探针输出与 Spinner 源码摘录）。

### 疑似模块

状态栏 / 资源表（tw-app assets）

### 其他

- 与「Windows 上窗口控制按钮不可见」同一根因（图标表漏项且无门禁），一并修复。
- 来源：2027-01-01 排查上述 bug 时发现。
