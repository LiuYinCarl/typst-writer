# [bug] 界面：Windows 标题栏工具栏按钮落入拖动命中区，点击变成拖窗口且无响应

## 现象

Windows 上点击标题栏右侧工具栏按钮（切换预览位置、显示/隐藏编辑器、显示/隐藏预览、
符号面板、目录树、独立公式、诊断面板、导出 PDF）时，按钮没有响应，鼠标按住时窗口开始跟随
移动，操作体感卡顿、不流畅。通过面板页脚的隐藏按钮把编辑器折叠后，工具栏的「显示编辑器」
也无法恢复。

## 复现步骤

1. 在 Windows 上启动 `typst-writer`（v0.1.0-r127，Windows x86_64）。
2. 保持窗口最大化或还原状态，鼠标移到标题栏右侧工具栏按钮上单击。
3. 观察：窗口进入移动状态 / 指针移动时窗口跟着走；编辑器、预览的显示状态不变。
4. 对照：通过 `typst-writer agent toggle-editor-pane` 直接分发动作时，面板状态正常切换。

## 期望

点击工具栏按钮只执行对应命令（显示/隐藏编辑器、显示/隐藏预览、切换预览位置等），
不移动窗口；标题栏空白与文件标题区域仍可拖动窗口，窗口按钮仍可最小化/最大化/关闭。

## 实际

工具栏按钮位于 `gpui_component::TitleBar` 的 `WindowControlArea::Drag` 区域内。
GPUI 的 Windows 命中测试把该区域返回为 `HTCAPTION`，点击被系统按标题栏按下处理，
`DefWindowProc` 进入模态移动循环并吞掉释放消息，按钮的 click 永远不完成。

## 环境

- OS：Windows（x86_64）
- 版本：typst-writer v0.1.0-r127（commit 4ec118a）
- 相关依赖：gpui 0.3.0 / gpui-component 1.0.0 / gpui_platform_windows 0.3.0

## 修复方向

`crates/tw-app/src/title_bar.rs` 不再使用把全部子元素包进 Drag 命中区的 `TitleBar`，
改为应用自绘标题栏：只有标题空白区注册 `WindowControlArea::Drag`，工具栏和自绘的最小化/
最大化/关闭按钮与拖动区同级；窗口按钮分别注册 `Min`/`Max`/`Close` 命中区。新增 UI 测试
断言工具栏按钮位于拖动区之外。
