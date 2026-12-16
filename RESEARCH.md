# Typst Writer 可行性调研报告

- **日期**：2026-12-16
- **目标**：评估开发一款原生 Typst 桌面编辑器的可行性——UI 采用 Zed 的 GPUI 方案，接入 tinymist 作为语法检查 / 语言智能后端，支持数学符号 / 希腊字母选取面板，支持左右分栏（预览侧可切换），编辑体验对标 Zed。
- **调研方式**：crates.io / GitHub / docs.rs / 官方文档站直接查证，关键数据均标注来源。

---

## 0. 结论速览（TL;DR）

**方案整体可行，且正处于一个好时机窗口。**

| 需求 | 可行性 | 关键依据 |
|---|---|---|
| GPUI 做 UI | ✅ 高 | GPUI 已独立成仓库并发布 crates.io（v0.3.0，Apache-2.0）；macOS 是其最成熟平台（Metal 原生） |
| "Zed 级"编辑体验 | ✅ 中高 | 不复制 Zed 代码（GPL 红线），改用 gpui-kit（Apache-2.0，23k stars）自带的 Rope 内核编辑器组件（Tree-sitter 高亮 + LSP 集成、200K 行规模）；需 spike 验证 |
| tinymist 语法检查 | ✅ 高 | tinymist 是官方语言服务器，外部进程 LSP 是官方支持形态，Zed 扩展约 150 行即可接入 |
| 原生实时预览 | ✅ 高 | 进程内嵌入 typst 编译器，典型文档编译 9–15ms（官方数据），typst-render 直出位图 → GPUI 纹理；有 gpui-pdf 先例 |
| 左右分栏 + 侧可切换 | ✅ 低成本 | gpui-kit 自带可拖拽 Dock/分栏组件，切换 = 交换两侧顺序 |
| 数学符号 / 希腊字母面板 | ✅ 低成本 | 官方 codex crate 是符号唯一事实来源（900+ 条目，机器可读） |
| 双向跳转（预览↔源码） | ✅ 中 | typst-ide 官方提供 `jump_from_click` / `jump_from_cursor` |

**最大风险 Top 3**：
1. **GPUI pre-1.0，API 持续破坏性变更**（官方明示），且 crates.io 发布节奏慢（0.2.2→0.3.0 隔了 13.5 个月）；
2. **gpui-kit editor 的未知项**（多光标？中文排版细节？）——需立项前 spike 验证；
3. **上游版本 treadmill**：typst 约 7–9 个月一个 minor 且带 breaking changes，Myriad 编辑器（同类项目）正是因此弃坑删库，本项目必须承诺跟进节奏或锁定版本。

**建议下一步**：先做 1–2 周的 M0 spike（走通骨架），再决定全面投入（详见 §6）。

---

## 1. 需求拆解

| # | 需求（用户原话） | 技术问题 |
|---|---|---|
| R1 | 采用 Zed 的方案（GPUI） | GPUI 的成熟度 / 许可 / 平台支持 / 文档生态 |
| R2 | 接入 TinyMIST（tinymist）作为语法检查器 | LSP 外部进程 vs 进程内嵌入库 |
| R3 | 数学符号、希腊字母选择，"类似富文本编辑器" | 符号数据源、面板交互设计、与补全的关系 |
| R4 | 左右分栏，预览侧可切换 | 分栏布局组件、状态持久化 |
| R5 | 编辑体验像 Zed | 编辑器控件来源（自研 vs 复用）、语法高亮、IME 中文输入 |
| R6 | （分栏隐含）实时预览 | typst 编译器嵌入、渲染管线、增量策略 |

---

## 2. 核心技术选型

### 2.1 UI 框架：GPUI ✅（推荐）

**现状（2026-12）**
- GPUI 已从 Zed 主仓库拆分为独立仓库 [zed-industries/gpui](https://github.com/zed-industries/gpui)（7.2k stars，调研当天仍有提交），crates.io 发布 **v0.3.0**（2026-12-09，总下载 80 万）。仓库模块化为 `gpui` + `gpui_platform` + 独立渲染器 crate（`gpui_renderer_metal` / `_d3d11` / `_wgpu`）；`gpui` 与 `gpui_platform` 必须成对同步升级。
- **许可**：Apache-2.0，闭源商用合法可行。
- **官方稳定性声明**：pre-1.0，"releases can include breaking API changes"，无 MSRV 承诺。官方维护版本说明与迁移指南（仅 Unreleased 一节就有 12 条迁移项）。

**平台支持**：macOS（Metal 原生，最成熟）✅ / Windows（D3D11，成熟）/ Linux（wgpu，可用但有毛边）/ Web（WASM）/ iOS（实验性）。**macOS 优先的选型与 GPUI 的强项完全重合。**

**文档与生态**
- 官方文档站 [gpui.rs](https://gpui.rs) 结构清晰但深度有限（文本 / 绘图 / 图片 / 滚动无专门章节）；docs.rs 文档覆盖率 94.7%；约 46 个官方示例是主要学习材料。
- **gpui-kit**（原 gpui-component，[longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)，**23k stars**，Apache-2.0，v1.0.0）是生态支柱：75+ 组件，含 `input/editor`（Rope 内核、Tree-sitter 高亮、LSP 诊断 / 补全 / hover）、`dock`（可拖拽嵌套分栏）、`table` / `list` / `dialog` / `menu` / `highlighter` / `theme` 等，为 Longbridge 商业桌面端而生。crates.io 合计下载 220 万+。
- 生产级第三方应用先例：Cap（录屏，26.6k stars）、Delta（Zed Industries 自家产品）、GitComet、DBDelve 等；官方维护 awesome-gpui 目录（约 300 个项目）。

**文本编辑与 IME**
- GPUI 核心只提供文本排版原语（TextSystem / ShapedLine / WrappedLine / StyledText）与 IME 桥接层（`EntityInputHandler`，接系统输入法），**不含官方文本输入 Widget**。
- IME：macOS 走 NSTextInputClient，机制与 Zed 同源，Zed 大规模用户验证过中文输入可用；历史 IME bug 修复响应积极，但长尾问题持续存在（当前 gpui 仓库约 17 个 open IME issue，多为日语 / Option 键组合等边缘场景）。Linux / Windows 的 IME 问题比 macOS 多。

**绘图与预览承载能力**
- 任意 2D：`Path` / `PathBuilder`、`canvas`、渐变、阴影等（官方 painting / paths_bench 示例）。
- 位图纹理：`img()` 接受内存位图（`RenderImage`），窗口级 ImageAtlas 分块上传、视口外不上传——对滚动性能有利。A4@2x（≈1700×2200px）远低于 Metal 纹理上限（16k）。
- 长文档滚动：`uniform_list` 虚拟化是框架一等公民；**gpui-pdf 项目已实现"页虚拟化 PDF 查看器（缩放 / 搜索 / 有界内存）"**，证明整页位图文档查看器模式可行。

### 2.2 编辑器控件：基于 gpui-kit editor 定制（不要复制 Zed）

**GPL 红线（重要）**：Zed 主仓库主体是 GPL-3.0-or-later，`crates/editor`（Zed 的编辑器控件本体）的 Cargo.toml 明确标注 GPL-3.0-or-later。**把 Zed 编辑器代码搬进本项目 = 强制整个项目 GPL 开源**；参考其交互设计 / 算法思路合法，抄代码不行。gpui 与 gpui-kit 均为 Apache-2.0，无此约束。

**推荐**：以 gpui-kit 的 `input` 模块（`editor.rs` / `textarea.rs` / `search.rs` / `syntax_context.rs` / `language_config.rs`）为基础定制 Typst 编辑器：
- 已具备：Rope 缓冲（200K 行规模验证）、Tree-sitter 语法高亮、LSP 诊断 / 补全 / hover 集成、撤销、搜索、滚动、行号 gutter。
- 待验证（列入 spike）：多光标、CJK 断行与混排质量、IME 细节、超大文件表现。

**Plan B**：若 gpui-kit editor 不满足关键需求，以 GPUI 官方 `input.rs` 示例（完整文本框：选区 / 剪贴板 / IME / 词边界）为蓝本自研轻量编辑器（单光标 + 撤销 + 软换行为主）。Typst 写作场景对多光标依赖较低，此路径成本可控但明显更高。

### 2.3 语言服务：tinymist 以外部 LSP 进程接入 ✅（强烈推荐）

> 注：正确名称是 **tinymist**（微霭，"tiny mist"），Typst 官方语言服务器（typst-lsp 继任者），Apache-2.0，3.7k stars，VS Code 扩展装机 26.5 万+。

**能力全景**（README + ServerCapabilities 源码双重确认）：补全（符号 / 函数签名 / 字体 / 包 / 文件路径 / label / snippet）、编译诊断推送、hover、跳转定义、引用、重命名、代码动作、**内置格式化**（typstyle / typstfmt，无需单独安装）、语义 token（full+delta）、大纲、字数统计 / 页数、折叠、inlay hint、签名帮助、code lens（导出按钮）、颜色选择器等；扩展能力走 `workspace/executeCommand`（PDF/PNG/SVG 导出、多文件项目 pinMain、模板画廊、性能剖析等）。

**集成方式**：独立进程 `tinymist lsp`（stdio JSON-RPC）。VS Code / Zed / Neovim / Helix / Emacs 全走这条路；官方设计原则即 "Minimal Editor Frontends"（前端薄、能力在 server）。**最佳参照实现是 Zed 的 Typst 扩展（约 150 行 Rust）**：PATH 找 `tinymist`，找不到就从 GitHub Releases 下载对应平台二进制并缓存，启动 `["lsp"]`，配置透传。

**必须注意的实现细节**：
- 位置编码被 tinymist 硬编码为 **UTF-16**——编辑器内部若是字节偏移，必须做 UTF-16 ↔ byte 转换层；
- 文本同步为**增量**（didChange INCREMENTAL）；
- 诊断经 `textDocument/publishDiagnostics` **推送**；
- 格式化能力是动态注册的（initialize 后需稍等再暴露菜单）；
- 大文档痛点有官方解法：**syntax-only 模式**（v0.14.2+，停编译保语法检查），应做成自动降级策略。

**外部 LSP vs 进程内嵌入库对比**：

| 维度 | 外部进程 LSP（推荐） | 进程内嵌入 tinymist-* crate |
|---|---|---|
| 官方支持 | ✅ 唯一官方形态 | ❌ 无嵌入 API / 稳定性承诺 |
| 隔离性 | 崩溃可重启；升级换二进制 | 与主进程同生共死 |
| 版本依赖 | 无 Rust 依赖，跟随 tinymist 发版 | 全部子 crate 依赖 Myriad 的 typst fork（`tinymist/v0.15.1` tag，暴露私有 API）；`tinymist` 主 crate 停在 0.15.2 未再发版 |
| 与本项目内嵌 typst 的共存 | 两套编译互不干扰（各进程 comemo 独立） | ❌ 两套 typst 类型不互通（官方版 vs fork） |
| comemo 线程模型 | server 进程内部自行处理 | 嵌入方必须自己遵守专用线程约束 |
| 工作量 | LSP 客户端 + UTF-16 换算（约 1–2 人周） | 重写 server 编排层，高风险 |

**结论**：语言智能全部走外部 tinymist；进程内嵌入只允许"取件用"（如参考 `tinymist-world` / `tinymist-vfs` 的 World 实现），不作为整体架构。

### 2.4 预览渲染：进程内 typst 编译 + typst-render 位图（三条路线对比）

| 路线 | 说明 | 评估 |
|---|---|---|
| **A. 进程内 typst + typst-render（推荐）** | 实现 `typst::World`（7 个必需方法）→ `typst::compile` → `typst-render` 按页出 RGBA 位图（sk::Pixmap）→ GPUI `img()` 纹理，页级缓存 | ✅ 依赖最短、全官方 crate、延迟最低、可拿 Document/Frame 做双向跳转；与竞品形成"原生 GPU 预览"差异化 |
| B. tinymist preview（WS 服务 + 浏览器 / webview） | server 推增量 SVG delta，前端 WASM 渲染 | ❌ 依赖 webview（GPUI 无内置 webview，嵌 WKWebView 复杂）或跳浏览器，体验割裂；不满足"原生内嵌预览"目标 |
| C. typst.ts / reflexo 增量向量渲染 | 向量 IR + 增量 delta，为浏览器 / WASM 设计 | ❌ 原生侧只有 vec2svg，没有位图渲染器；reflexo-typst 0.8.0-rc3 依赖 typst 0.14（落后一版）；docs.rs 构建失败；旧 typst-ts crate 停更于 2024-07。桌面同进程场景收益为负 |

**路线 A 的关键事实**：
- typst 0.15.1（2026-07-17，MSRV 1.92），全家桶（typst-syntax / typst-render / typst-svg / typst-pdf / typst-ide / typst-assets）版本对齐发布；
- `World` trait 7 个方法全部必实现（library / book / main / source / file / font / today）；官方明确"编译器自身不做缓存，World 实现者最清楚何时变"→ 字体跨编译常驻缓存，源文件用内存 shadow 覆盖未保存内容；
- **字体零配置**：`typst-assets` 内嵌默认字体三件套（Libertinus Serif 正文 + New Computer Modern Math 数学 + DejaVu Sans Mono 代码），另用 fontdb 枚举系统字体；
- **性能**：官方口径"打字时毫秒级编译"，典型文档约 **9–15ms**；增量靠 comemo 记忆化（常驻 World + 每次全量重编译 + 缓存命中），tinymist 预览即此模式（注意 comemo 是 thread-local 缓存，**编译须固定专用线程**）；
- **双向跳转**：官方 `typst-ide` 直接提供 `jump_from_click`（预览点击 → 源码位置）与 `jump_from_cursor`（光标 → 预览位置），无需第三方组件；
- **API 稳定性**：官方未承诺稳定，0.14 / 0.15 均含 breaking changes（minor 级）；应精确锁版本（`=0.15.x`），升级按 typst 的 minor 节奏（7–9 个月）做适配。

### 2.5 语法高亮：tree-sitter-typst（随 gpui-kit）+ typst-syntax 兜底

- gpui-kit editor 的高亮管线基于 Tree-sitter，因此**主路线用 tree-sitter-typst grammar**：社区三个实现中 [SeniorMars/tree-sitter-typst](https://github.com/SeniorMars/tree-sitter-typst)（171★，2026-07 活跃）最完整（外部扫描器处理 raw 定界符 / 数学词、injections、folds）；Zed 官方扩展用的 uben0 版已停滞（2025-04）。
- 官方 `typst-syntax` crate 提供 `parse` + `highlight`（语义 tag），与编译器 100% 同源、零 FFI，可作为**语义 token（来自 tinymist）与 grammar 冲突时的兜底 / 校准源**，也是诊断前即时反馈的最快来源。
- typst 文档体量小（全量编译才 9–15ms），tree-sitter 增量解析优势不重要；选 tree-sitter 主要因为 gpui-kit 生态现成。

### 2.6 数学符号 / 希腊字母面板：codex crate

- 符号唯一事实来源是官方 **[typst/codex](https://github.com/typst/codex)** crate（0.3.0，typst-library 的 sym 模块即由它生成）：编程枚举全部符号（名称 → Unicode 字符 → 变体 → 文档字符串），约 **900+ 条目**（希腊字母、箭头、运算符、关系符、几何、乐谱等，含 `arrow.*` 等变体族），与编译器版本天然一致。
- 面板交互建议（对标富文本编辑器体验）：
  - 分类侧栏（希腊 / 箭头 / 运算 / 关系 / 几何 / 货币…）+ 大字号符号网格预览；
  - 模糊搜索（符号名、Unicode、别名）；
  - **点击直接插入 Unicode 字符本身**（typst 数学模式原生接受 Unicode，所见即所得）；hover 显示 typst 名称（如 `alpha`），右键 / 快捷键可插入名称形式；
  - 收藏 + 最近使用置顶；`\` 或符号按钮触发时与 tinymist 的符号补全互补（补全覆盖"打字流"，面板覆盖"浏览 / 探索流"）；
  - 进阶（M3）：接 [Detypify](https://github.com/QuarticCat/detypify)（tinymist 同款）做手写识别输入。
- 备选数据源：运行时从 typst Library 的 sym 模块反射导出；detypify 的 JSON 清单。均不如 codex 正源。

---

## 3. 竞品与生态位

| 项目 | 形态 / 技术栈 | 预览方式 | 状态（2026-12） | 可借鉴 / 教训 |
|---|---|---|---|---|
| typst.app | 官方 Web SaaS（闭源） | 内嵌双栏实时 | 主力产品，9–15ms 编译 | 错误"一键修复"交互、演示模式 |
| VS Code + tinymist | LSP + 扩展（26.5 万装机） | HTTP 服务 + webview / 浏览器 | 主流方案，活跃 | tinymist 能力清单的基准；预览仍要 webview |
| Zed Typst 扩展 | tree-sitter + tinymist | **无内嵌预览**（跳浏览器 127.0.0.1:23635） | 215★，维护中 | LSP 接入最佳参照（~150 行）；暴露"无原生预览"缺口 |
| Myriad（Enter-tainer） | Tauri + typst.ts | 内嵌 webview | **已弃坑，仓库已删除** | 教训：追上游版本的维护成本杀死小编辑器 |
| typst-preview 独立版 | — | — | **已废弃**（并入 tinymist） | 同上 |
| katvan | C++/Qt6 + Rust 直嵌编译器 | 内嵌 | 192★，维护中 | 证明"直嵌编译器"路线可行（非 LSP） |
| TyX | Tauri + Lexical/MathLive + typst WASM | 内嵌 | 216★，早期 | 结构化编辑方向探索 |
| typforge | **纯 Rust + GPUI**，WYSIWYG | 内嵌 | 20★，极早期 | 同路线先行者，验证可行 |
| Gmark | Rust + GPUI | — | 108★ | GPUI + Typst 导出先例 |
| typstwriter / typstify 等 | 各类 | — | 均小规模 | — |

**关键判断**：
1. **"纯原生、进程内、GPU 加速的 Typst 实时预览编辑器"目前没有成熟产品**——VS Code / Zed 路线的预览都要 webview 或跳浏览器，Myriad 已死，GPUI 系先行者（typforge 等）都极早期。这是本项目最清晰的差异化空位。
2. 同类小编辑器弃坑率高，主因是**追上游 typst 版本的成本**。对策：精确锁版本、把"语言智能"外包给 tinymist 二进制（他们替我们扛 fork 维护）、只在预览管线直接依赖 typst 官方 crate（升级面最小）。
3. **命名撞车提醒**：GitHub 已存在 `solvixx/typst-writer`（2★，GPUI Typst 编辑器早期项目），与本目录同名。建议立项时确认最终名称（换名或接受共存）。

---

## 4. 推荐总体架构

```
┌────────────────────────── GPUI 单窗口（macOS Metal）──────────────────────────┐
│                                                                              │
│  ┌─────────────────┐   可拖拽分隔条    ┌─────────────────────────────┐        │
│  │  编辑器面板      │ ◄──────────────► │  预览面板（侧可切换/可隐藏）   │        │
│  │  gpui-kit editor │                  │  页虚拟化 uniform_list       │        │
│  │  + tree-sitter-  │                  │  页位图缓存 + 缩放           │        │
│  │    typst 高亮    │                  │  点击 → jump_from_click      │        │
│  └────────┬────────┘                  └──────────────▲──────────────┘        │
│           │ 缓冲区(增量变更)                           │ RenderImage(按页)      │
│  ┌────────▼─────────────────┐              ┌──────────┴───────────┐          │
│  │  LSP 客户端(tower-lsp)    │              │  预览引擎(进程内)      │          │
│  │  UTF-16 ↔ byte 换算      │              │  TypstWorld(7方法)    │          │
│  └────────┬─────────────────┘              │  内存shadow未保存内容  │          │
│           │ stdio JSON-RPC                 │  typst-assets+fontdb  │          │
│  ┌────────▼─────────────────┐              │  专用编译线程+comemo   │          │
│  │  tinymist lsp 子进程      │              │  typst::compile       │          │
│  │  诊断/补全/hover/格式化    │              │  typst-render→Pixmap  │          │
│  │  typstyle 内置            │              └──────────────────────┘          │
│  └──────────────────────────┘                                               │
│                                                                             │
│  符号面板（codex 数据）：分类/搜索/收藏/最近使用 → 插入 Unicode 或名称          │
│  侧栏：大纲(tinymist documentSymbol) / 字数统计 / 诊断列表                     │
└─────────────────────────────────────────────────────────────────────────────┘
```

**关键决策清单**：

| 决策点 | 选择 | 理由 | 备选 |
|---|---|---|---|
| UI 框架 | GPUI（crates.io 0.3.0，锁定版本） | macOS 最强、Apache-2.0、生态成型 | egui / Tauri（体验差距大） |
| 编辑器控件 | gpui-kit editor 定制 | Apache-2.0、现成 Rope+高亮+LSP | 官方 input.rs 蓝本自研（成本高） |
| 语法检查/语言智能 | tinymist 外部进程 LSP | 官方形态、隔离、升级即换二进制 | 进程内嵌入（无支持，fork 类型冲突） |
| 预览渲染 | 进程内 typst + typst-render 位图 → GPUI 纹理 | 全官方依赖、9–15ms、可双向跳转 | tinymist preview+webview / typst.ts（均不满足） |
| 高亮 | tree-sitter-typst(SeniorMars) + tinymist 语义 token | 随 gpui-kit 管线；语义 token 校准 | 纯 typst-syntax 自绘 |
| 符号数据 | codex crate | 官方正源、版本一致 | 运行时反射 / JSON 清单 |
| 双向跳转 | typst-ide 官方 API | 官方维护、与编译器同版本 | 自研 span 索引（没必要） |
| 大文档降级 | 防抖编译 + syntax-only 自动切换 | tinymist 官方认可模式 | — |
| 许可红线 | 不复制 Zed crates/editor 任何代码 | GPL 传染 | 参考设计（合法） |

---

## 5. 风险清单与缓解

| # | 风险 | 概率 | 影响 | 缓解 |
|---|---|---|---|---|
| 1 | GPUI pre-1.0 破坏性 API 变更；crates.io 发布慢（0.2.2→0.3.0 隔 13 个月） | 高 | 中 | 锁定 gpui/gpui_platform 成对版本；必要时 git 依赖 pin commit；UI 层薄封装隔离；升级前读迁移指南 |
| 2 | gpui-kit editor 关键能力未知（多光标 / CJK 排版 / IME 细节） | 中 | 高 | **M0 spike 先行验证**（§7）；Plan B 自研轻量编辑器 |
| 3 | 上游 typst/tinymist 版本 treadmill（Myriad 弃坑主因） | 高 | 高 | 锁 `=0.15.x`；语言智能外包给 tinymist 二进制；每 7–9 个月一个适配窗口，列入常规维护 |
| 4 | macOS IME 长尾 bug（gpui 约 17 个 open issue，多为边缘场景） | 中 | 中 | 与 Zed 同源机制已被大规模验证；跟踪 gpui IME issues；必要时 git 依赖带补丁 |
| 5 | 双重编译 CPU（tinymist 诊断 + 进程内预览各编一次） | 中 | 中 | 两者分进程、comemo 独立、均有防抖；大文档自动切 syntax-only；实测后调防抖阈值 |
| 6 | tree-sitter-typst grammar 跟随语言演进滞后 | 中 | 低 | 语义 token（tinymist）为主的高亮校准；社区 SeniorMars 版活跃 |
| 7 | GPL 传染（误抄 Zed editor 代码） | 低 | 高 | 团队规范：只参考设计不抄代码；代码审查把关 |
| 8 | 文档薄（文本/绘图/图片/滚动无官方指南） | 确定 | 低 | 46 个官方示例 + docs.rs(94.7%) + gpui-kit 源码 + gpui.rs Discord 为学习材料，预留读源码时间 |

---

## 6. 里程碑建议

| 阶段 | 内容 | 验收标准 | 量级 |
|---|---|---|---|
| **M0 Spike（先做）** | 走通骨架：gpui-kit editor + typst 高亮 + tinymist LSP（诊断/补全）+ 进程内编译单页渲染进窗口 + 中文 IME 实测 | ① 打中文不乱 ② 补全/红色波浪线可用 ③ 修改源码 ≤50ms 预览更新 ④ gpui-kit editor 多光标/CJK 结论明确 | 1–2 人周 |
| **M1 MVP** | 完整单文件体验：分栏布局（侧可切换、分隔条拖拽）、实时预览（防抖 + 页缓存）、诊断列表、hover、跳转定义、格式化（typstyle）、PDF 导出、符号面板 v1（分类 + 搜索 + 插入） | 能舒服地写一篇带公式的小文档并导出 PDF | 4–6 人周 |
| **M2 打磨** | 双向跳转与滚动联动、语义 token 高亮校准、大纲/字数统计、多文件项目（pinMain）、模板/新建向导、设置持久化、大文档 syntax-only 自动降级 | 日常写作无感知延迟；5–50 页文档流畅 | 6–8 人周 |
| **M3 差异化** | Detypify 手写符号输入、包管理 UI（Typst Universe 缓存）、错误"一键修复"（代码动作）、演示模式、（远期）Windows/Linux 适配 | 形成对 VS Code 方案的明确体验优势 | 持续 |

**依赖版本基线（M0 起）**：`gpui`/`gpui_platform` 0.3.0（成对锁定）、`gpui-component`（gpui-kit）1.0.0、`typst` =0.15.1 精确锁、`typst-render`/`typst-syntax`/`typst-ide`/`typst-assets` 0.15.1、`codex` 0.3.0、tinymist 二进制 v0.15.14（GitHub Releases）。

---

## 7. M0 Spike 待验证问题清单

1. gpui-kit editor：是否支持多光标？CJK 混排断行质量？中文 IME（preedit 下划线、候选窗位置）？撤销粒度？
2. SeniorMars tree-sitter-typst 在 gpui-kit 高亮管线中的接入成本与效果（数学模式 `$...$` 高亮正确性）？
3. tinymist stdio 接入：初始化参数、UTF-16 位置换算正确性、诊断延迟体感；补全触发字符列表对齐。
4. 进程内 typst：World 实现（含内存 shadow 覆盖未保存内容）工作量；专用编译线程 + comemo 的接入方式；真实文档（含图片、数学、中文）编译与渲染耗时曲线；多页内存占用。
5. Pixmap → GPUI `RenderImage` 的上传路径与滚动帧率；页虚拟化滚动的内存上界策略。
6. `jump_from_click` / `jump_from_cursor` 在中文文档中的位置换算正确性。
7. codex 符号枚举 → 面板分类数据的生成脚本；Unicode 直接插入在 typst 数学模式中的编译正确性。
8. 双进程（tinymist + 自身编译）同时开时的整机 CPU 占用实测；防抖阈值取值。

---

## 8. 关键参考

- GPUI：[zed-industries/gpui](https://github.com/zed-industries/gpui) · [gpui.rs](https://gpui.rs)（文档/平台/迁移指南）· [docs.rs/gpui](https://docs.rs/gpui) · [awesome-gpui](https://github.com/zed-industries/awesome-gpui)
- 组件库：[longbridge/gpui-kit](https://github.com/longbridge/gpui-kit) · [gpui-kit.com](https://gpui-kit.com)
- 许可：Zed 主仓库 README（GPL-3.0-or-later 主体 + Apache 组件）；`zed/crates/editor/Cargo.toml`（GPL）
- tinymist：[Myriad-Dreamin/tinymist](https://github.com/Myriad-Dreamin/tinymist) · [官方文档](https://myriad-dreamin.github.io/tinymist/) · [Zed 扩展参照实现](https://github.com/zed-extensions/typst) · [syntax-only 模式](https://myriad-dreamin.github.io/tinymist/feature/syntax-only-mode.html)
- Typst 嵌入：[docs.rs typst::World](https://docs.rs/typst/latest/typst/trait.World.html) · [docs.rs typst-ide](https://docs.rs/typst-ide/latest/typst_ide/) · [typst/typst-assets](https://github.com/typst/typst-assets) · [0.15.0 changelog](https://typst.app/docs/changelog/0.15.0/) · [Evolving Typst](https://laurmaedje.github.io/posts/evolving-typst)
- 符号：[typst/codex](https://github.com/typst/codex) · [sym 文档页](https://typst.app/docs/reference/symbols/sym/) · [QuarticCat/detypify](https://github.com/QuarticCat/detypify)
- 语法：[typst-syntax](https://docs.rs/typst-syntax/latest/typst_syntax/) · [SeniorMars/tree-sitter-typst](https://github.com/SeniorMars/tree-sitter-typst) · [uben0/tree-sitter-typst](https://github.com/uben0/tree-sitter-typst)（Zed 在用，已停滞）
- 竞品：[typst.app](https://typst.app/) · [IgKh/katvan](https://github.com/IgKh/katvan) · [tyx-editor/TyX](https://github.com/tyx-editor/TyX) · [Flint6872/typforge](https://github.com/Flint6872/typforge) · [Enter-tainer/typst-preview](https://github.com/Enter-tainer/typst-preview)（已废弃）
