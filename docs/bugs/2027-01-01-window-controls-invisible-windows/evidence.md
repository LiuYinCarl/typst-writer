# [bug] 界面：Windows 上最小化/最大化/关闭按钮不可见

issue: #85（https://github.com/LiuYinCarl/typst-writer/issues/85）

## 复现结论

已复现（资源层：macOS 上单元级探针，应用的 `AssetSource` 对 gpui-component
`TitleBar` 请求的 4 个图标路径返回 `None`，对照项 `check.svg` 返回内容；视觉症状只在
绘制这组按钮的平台上出现，即 Windows，用户实机确认，开发机无法截图）。

## 用户报告（2027-01-01，原文）

> 在 Windows 上，它右上角的打开、关闭、缩小这三个按钮看不清楚。虽然鼠标放上去之后可以点击这些功能，但完全看不清楚，这个需要处理一下

## 证据清单

- 01-icon-coverage-report.txt：探针输出——`window-minimize / window-maximize /
  window-restore / window-close.svg` 全部 `served=false`，对照项为 `true`。
- 02-title-bar-controls.txt：
  - `crates/tw-app/src/assets.rs` 的模块自述与完整资源表——自述称覆盖「gpui-component
    输入控件按路径请求的图标」，表里没有任何 `window-*` 条目，也没有任何门禁。
  - gpui-component 1.0.0 `src/title_bar.rs:213-219`：非 macOS 平台的窗口控制按钮请求
    `IconName::WindowMinimize / WindowMaximize / WindowRestore / WindowClose`；
    `:365-369`：macOS 直接不画。
  - gpui_platform_windows 0.3.0 `src/events.rs:984-999`：Windows 上点击经 `WM_NCHITTEST`
    由已注册的控制区映射到 `HTMINBUTTON / HTMAXBUTTON / HTCLOSE`，与绘制无关。
- 03-svg-missing-asset.txt：gpui 0.3.0 `src/elements/svg.rs:191-199`——资源加载失败时
  `return;`，什么都不画；图标颜色取 `style.text.color`，所以不是主题对比度问题。

## 根因链

1. 应用为了不引入 gpui-kit-assets `bundled` 特性带来的 HTTP 客户端，手挑了一份图标表
   （`crates/tw-app/src/assets.rs`），经自有 `AssetSource` 提供。
2. gpui-component 的 `TitleBar` 在 Windows（以及客户端装饰的 Linux）上自绘最小化 /
   最大化 / 关闭按钮，图标路径为 `icons/window-*.svg`。这 4 个文件从未被加进表里。
3. `Assets::load` 返回 `Ok(None)` → gpui 的 svg 元素直接 `return` → 按钮区域只剩标题栏
   底色。点击仍然有效，因为 Windows 的命中测试走的是已注册的控制区，不依赖绘制。
4. macOS 用系统红绿灯、根本不画这组按钮，所以一直没暴露；Windows 是首个绘制它们的平台。

## 修复方向

补齐 4 个 `window-*.svg`，并加一条门禁测试：应用实际用到的 gpui-component 控件按名
请求的每一个图标都必须能被 `Assets` 提供（同一根因还牵出状态栏 spinner，另立案）。

## 疑似模块

界面 / 资源表（tw-app assets）
