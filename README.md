# typst-writer

macOS 优先的原生 Typst 编辑器：GPUI（Zed 同款 UI 框架）驱动的分栏写作界面，
进程内实时预览、tinymist 语言智能、数学符号面板。

> 状态：M1 可运行骨架完成。设计依据见 [RESEARCH.md](RESEARCH.md)，
> 开发约定见 [AGENTS.md](AGENTS.md)。

## 特性（当前实现）

- 左右分栏布局，预览侧可切换（左写右预 / 右写左预），分隔条可拖拽；
  输入区与预览区支持独立缩放
- 进程内 typst 编译 + 位图渲染的实时预览（典型文档编译约 3-15ms，页级缓存）
- tinymist 外部进程提供语法检查（波浪线 + 底部诊断面板）、补全、hover、跳转定义
- 数学符号 / 希腊字母抽屉面板（数据源为官方 codex crate，1155 个符号）：
  分类浏览、模糊搜索、收藏与最近使用，点击直接插入 Unicode 字符；
  抽屉覆盖在输入区上，不占用预览区
- 预览点击 → 源码光标跳转（typst-ide jump_from_click）
- PDF 导出；新建 / 打开 / 保存（原生文件对话框）
- Typst 语法高亮（tree-sitter-typst，queries 随语法包内嵌）

## 架构

| crate | 职责 |
|---|---|
| `tw-text` | 文本底座：rope 封装、字节/UTF-16/行列坐标换算（单点真理） |
| `tw-editor-core` | 缓冲区模型：撤销/重做、事务、查找替换、字数统计 |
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

可选：把 `tinymist` 放入 PATH 以启用语言智能（应用启动时自动探测；
未找到时仍可编辑、预览与导出，诊断来自进程内编译器）。

## 快速开始

```sh
cargo run -p tw-app --bin typst-writer
```

## 开发

```sh
cargo test --workspace     # 测试（约 180 项，含属性测试）
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
scripts/coverage.sh        # 覆盖率门禁（library crates 阈值 85%）
```

当前实测：**library crates 行覆盖率 96.94%**（tw-text 99.2% / tw-editor-core
98.5% / tw-lsp 95.9% / tw-symbols 98.4% / tw-typst-engine 91.1%）。
`tw-app`（GPUI UI 壳）不计入覆盖率口径，理由见 AGENTS.md。

## 许可证

Apache-2.0
