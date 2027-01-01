### 现象

Windows 上窗口右上角的最小化 / 最大化（还原）/ 关闭三个按钮看不见：鼠标移上去能点、功能有效，但按钮本身完全显示不出来。

### 复现步骤

1. Windows 上启动 typst-writer。
2. 看窗口右上角：只有标题栏底色，没有三个控制按钮的图形。
3. 把鼠标移到对应位置：点击仍然能最小化 / 最大化 / 关闭。

### 复现结论

已复现（资源层：macOS 上单元级探针，应用 `AssetSource` 对这 4 个按钮请求的图标路径全部返回 `None`，对照项正常；视觉症状仅 Windows 绘制这组按钮，用户实机确认）。

### 期望 vs 实际

- 期望：三个窗口控制按钮始终可见，图标颜色跟随主题。
- 实际：按钮区域空白，只剩命中区。

### 根因（代码级）

- 按钮由 gpui-component 1.0.0 的 `TitleBar` 在非 macOS 平台自绘，图标为 `IconName::WindowMinimize / WindowMaximize / WindowRestore / WindowClose`，即 `icons/window-*.svg`（`title_bar.rs:213-219`）。
- 应用没用 gpui-kit-assets 的 `bundled` 特性（避免拖入 HTTP 客户端），而是在 `crates/tw-app/src/assets.rs` 手挑了一份图标表；这 4 个文件从未加进去，`Assets::load` 返回 `None`。
- gpui 0.3.0 的 svg 元素在资源加载失败时直接 `return`（`elements/svg.rs:196-199`），什么都不画。
- 点击仍有效：Windows 上命中测试把已注册的控制区映射为 `HTMINBUTTON / HTMAXBUTTON / HTCLOSE`（`gpui_platform_windows-0.3.0/src/events.rs:991-998`），与绘制无关。
- 与主题对比度无关：图标颜色继承标题栏的前景色（暖色两套对比度都足够）。
- macOS 用系统红绿灯、不画这组按钮，所以此前从未暴露。

### 环境

- 版本 / build：main @ 61d5909 之前的全部 release
- 系统 / 设备：Windows（用户实机）
- 入口：GitHub Release 的 `typst-writer-<版本>-windows-x86_64.zip`

### 证据

- 见 docs/bugs/2027-01-01-window-controls-invisible-windows/（探针输出、资源表与 gpui-component / gpui 源码摘录）。

### 疑似模块

界面 / 资源表（tw-app assets）

### 其他

- 修复方向：补齐 4 个图标，并加门禁测试——应用用到的 gpui-component 控件按名请求的每个图标都必须在表里。同根因另有一处（状态栏 spinner 不显示），另立案跟踪。
- 来源：2027-01-01 用户 Windows 实机反馈。
