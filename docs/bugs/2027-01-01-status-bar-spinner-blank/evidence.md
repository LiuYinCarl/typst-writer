# [bug] 状态栏：编译中的加载图标不显示

issue: #86（https://github.com/LiuYinCarl/typst-writer/issues/86）

## 复现结论

已复现（资源层：macOS 上单元级探针，`Assets` 对 `icons/loader.svg` 返回 `None`，
对照项 `check.svg` 返回内容；与平台无关）。

## 发现经过

2027-01-01 排查「Windows 上窗口控制按钮不可见」时，核对应用用到的 gpui-component
控件按名请求的全部图标，发现同一根因的另一处：状态栏的 `Spinner::new()`。

## 证据清单

- 01-icon-coverage-report.txt：探针输出——`loader.svg` 为 `served=false`。
- 02-spinner-request.txt：
  - `crates/tw-app/src/status_bar.rs:78-84`：`CompileStatus::Compiling` 时渲染
    `Spinner::new()`。
  - gpui-component 1.0.0 `src/spinner.rs:22-28`：`Spinner` 的默认图标是
    `IconName::Loader` → `icons/loader.svg`。
  - 应用资源表里只有 `loader-circle.svg`（bb7d4a1 加入）；gpui-component 1.0.0 源码中
    没有任何 `IconName::LoaderCircle` 引用，应用自身也没用到——加的是个没人请求的图标。
- 03-svg-missing-asset.txt：gpui 0.3.0 `src/elements/svg.rs:191-199`——资源加载失败时
  什么都不画。

## 根因链

同「窗口控制按钮不可见」：手挑的图标表漏了组件实际请求的路径，且没有门禁。
编译中时状态栏只剩「编译中」文字，旋转图标一直是空白的；因为文字还在，不显眼。

## 修复方向

补 `loader.svg`，与窗口按钮图标一起走同一条门禁测试。

## 疑似模块

状态栏 / 资源表（tw-app assets）
