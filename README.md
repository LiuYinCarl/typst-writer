# typst-writer

[![CI](https://github.com/LiuYinCarl/typst-writer/actions/workflows/ci.yml/badge.svg)](https://github.com/LiuYinCarl/typst-writer/actions/workflows/ci.yml)
[![Release](https://github.com/LiuYinCarl/typst-writer/actions/workflows/release.yml/badge.svg)](https://github.com/LiuYinCarl/typst-writer/releases)

macOS 优先的原生 Typst 编辑器：GPUI（Zed 同款 UI 框架）驱动的分栏写作界面，
进程内实时预览、tinymist 语言智能、数学符号面板。

> 状态：M1 可运行骨架完成。设计依据见 [RESEARCH.md](RESEARCH.md)，
> 开发约定见 [AGENTS.md](AGENTS.md)。

## 下载安装

前往 [Releases](https://github.com/LiuYinCarl/typst-writer/releases)，每次代码
合入 `main` 都会自动发布一个新版本（见 AGENTS.md「发布纪律」），提供三平台产物：

| 平台 | 产物 | 说明 |
|---|---|---|
| macOS（Apple Silicon） | `typst-writer-*-aarch64-apple-darwin.tar.gz` | 内含 `Typst-writer.app`；未公证，首次打开前 `xattr -dr com.apple.quarantine /Applications/Typst-writer.app` |
| Linux（x86_64） | `typst-writer-*-linux-x86_64.tar.gz` | X11/Wayland 双后端；运行时依赖 libwayland/libxkbcommon/libfreetype/libfontconfig |
| Windows（x86_64） | `typst-writer-*-windows-x86_64.zip` | 解压后运行 `typst-writer.exe` |

## 特性（当前实现）

- 原生 macOS 窗口外观：统一标题栏（文档名 + 所在目录 + 未保存圆点）内嵌
  图标工具栏（悬停显示快捷键提示，诊断按钮带错误/警告数量角标），
  明暗外观跟随系统（`TW_THEME=dark|light` 可强制）
- 左右分栏布局，预览侧可切换（左写右预 / 右写左预），分隔条可拖拽；
  输入区与预览区支持独立缩放（页脚步进器 / ⌘+/⌘−/⌘0 / ⌘滚轮与捏合手势）
- 进程内 typst 编译 + 位图渲染的实时预览（典型文档编译约 3-15ms，页级缓存），
  页面以纸张形态呈现（描边 + 落影），状态栏与预览页脚反映编译状态与耗时
- 随包附带的 tinymist 语言服务器提供语法检查（波浪线 + 底部诊断导航器：
  严重度图标、计数摘要、点击跳行）、补全、hover、跳转定义
- 数学符号面板（数据源为官方 codex crate，1155 个符号）：滑入式检查器面板，
  搜索框、胶囊分类筛选、瓦片网格（悬停星标收藏、插入成功角标确认），
  收藏与最近使用分组；点击直接插入 Unicode 字符并回到输入焦点
- 预览点击 → 源码光标跳转（typst-ide jump_from_click）；页脚实时显示光标行列
- PDF 导出；新建 / 打开 / 保存（原生文件对话框）；窗口标题随文档与未保存
  状态同步（`名字 — 已编辑`）
- Typst 语法高亮（tree-sitter-typst，queries 随语法包内嵌）

## 快捷键

| 命令 | 快捷键 |
|---|---|
| 新建 / 打开 | ⌘N / ⌘O |
| 存储 / 存储为 | ⌘S / ⇧⌘S |
| 导出 PDF | ⇧⌘E |
| 切换预览位置 | ⇧⌘R |
| 符号面板 / 诊断面板 | ⇧⌘Y / ⇧⌘M |
| 重新编译 | ⌥⌘R |
| 放大 / 缩小 / 实际大小 | ⌘= / ⌘− / ⌘0（作用于聚焦侧；⌘滚轮与捏合同效） |

## Agent CLI

AI agent 原生：人能通过菜单、快捷键和对话框做的每一件事，都能用命令行做——
`typst-writer agent status`、`agent toggle-split`、`agent insert-table --rows 2 --cols 3`、
`agent diagnostics`……命令与 GUI 走同一条分发路径，完整参考见
[docs/agent-commands.md](docs/agent-commands.md)；无头导出用
`agent compile 文档.typ --out out.pdf`。

## 架构

| crate | 职责 |
|---|---|
| `tw-text` | 文本底座：字节/UTF-16/行列坐标换算（单点真理）、文档统计、原子写 |
| `tw-markup` | 纯逻辑：格式化/插入/大纲等 Typst 标记变换，无 GPUI |
| `tw-typst-engine` | 进程内 typst：World 实现、专用线程编译、页面位图、双向跳转、PDF |
| `tw-lsp` | tinymist LSP 客户端：JSON-RPC over stdio、诊断/补全/hover/格式化 |
| `tw-symbols` | 符号目录：codex 枚举、分类、搜索、收藏 |
| `tw-app` | GPUI 应用壳：分栏、预览、符号面板、诊断列表、菜单与快捷键 |

## 安装

```sh
# 依赖：Rust >= 1.92（edition 2024）、Xcode + Metal Toolchain（macOS）
git clone <repo-url> && cd typst-writer
cargo build --release -p tw-app
```

发布的安装包已内置 tinymist，语言智能开箱即用。从源码构建时没有随包副本，
应用会回退到 PATH 查找（macOS：`brew install tinymist`；未找到时仍可编辑、
预览与导出，诊断来自进程内编译器）。

## 快速开始

```sh
cargo run -p tw-app --bin typst-writer
```

## 开发

```sh
cargo test --workspace     # 测试（571 项，含属性测试与 headless UI 测试）
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
scripts/coverage.sh        # 覆盖率门禁（library crates 阈值 85%）
```

当前实测：**library crates 行覆盖率 97.0%**（2026-12-26）。`tw-app`（GPUI UI 壳）
的源码不计入覆盖率口径，理由见 AGENTS.md；其界面由 `tests/ui_render/` 下的 headless
无障碍树测试覆盖（真实 WorkspaceView + 交互模拟）。

## 许可证

Apache-2.0
