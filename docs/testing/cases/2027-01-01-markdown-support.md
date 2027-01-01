# 测试用例：Markdown 支持：编辑、大纲与原生预览

- 对比范围：`28bc240..HEAD`
- 生成时间：2027-01-01
- 关联 issue / PR：无

## 改动清单

| 文件 | 变更 | 覆盖分组 | 说明 |
|---|---|---|---|
| `crates/tw-app/assets/queries/markdown/highlights.scm` | 新增 | CASE-01 | markdown 高亮查询（自 gpui-component 复制） |
| `crates/tw-app/assets/queries/markdown/injections.scm` | 新增 | CASE-02 | 围栏/内联注入查询 |
| `crates/tw-app/assets/queries/markdown_inline/highlights.scm` | 新增 | CASE-01 | markdown_inline 高亮查询 |
| `crates/tw-app/src/agent/client.rs` | 修改 | CASE-03 | 无头 compile 拒绝 md |
| `crates/tw-app/src/agent/mod.rs` | 修改 | CASE-04 | status.kind、compile n/a、export-pdf 拒绝 |
| `crates/tw-app/src/diagnostics_panel.rs` | 修改 | CASE-05 | 空态加 debug_selector（随 CASE-05 验证） |
| `crates/tw-app/src/lib.rs` | 修改 | CASE-06 | register_editor_languages 双语法注册 |
| `crates/tw-app/src/preview.rs` | 修改 | CASE-07 | 预览面板 markdown 分支与状态同步 |
| `crates/tw-app/src/status_bar.rs` | 修改 | CASE-08 | 编译指示对 md 显示「Markdown」 |
| `crates/tw-app/src/workspace.rs` | 修改 | CASE-09 | DocumentKind、submit/lsp 咽喉、apply_format 拦截、大纲分派 |
| `crates/tw-app/src/workspace/documents.rs` | 修改 | CASE-10 | 打开/替换按路径定 kind 并换高亮 |
| `crates/tw-app/src/workspace/export.rs` | 修改 | CASE-11 | 导出三入口拦截 |
| `crates/tw-app/src/workspace/lsp.rs` | 修改 | CASE-12 | lsp_sync 对 md 早返回 |
| `crates/tw-app/src/workspace/save.rs` | 修改 | CASE-13 | 存储为换扩展名重定 kind |
| `crates/tw-markup/src/lib.rs` | 修改 | CASE-15 | 模块声明（随 CASE-15 覆盖） |
| `crates/tw-markup/src/markdown_outline.rs` | 新增 | CASE-15 | markdown 大纲解析 |

## 用例

### CASE-01 md 文档的语法高亮

- 覆盖：`crates/tw-app/assets/queries/markdown/highlights.scm`、`crates/tw-app/assets/queries/markdown_inline/highlights.scm`、`crates/tw-app/src/lib.rs`
- 前置条件：应用运行中，准备一个含标题/加粗/列表/行内代码的 `notes.md`
- 步骤：
  1. 打开 `notes.md`
  2. 观察标题、`**加粗**`、`- 列表`、`` `行内代码` `` 的着色
- 预期：
  1. 标题行加大字重（@title 捕获），强调与代码有区分色
  2. 编辑器不再是 typst 高亮（`#` 开头的行不按 typst 标题处理）
- 自动化：`markdown.rs::a_markdown_document_gets_its_own_language_and_outline` 断言编辑器语言名为 markdown；具体颜色映射依赖主题，机检只到「语法已应用」，色彩观感归本条目检

### CASE-02 代码围栏按语言注入

- 覆盖：`crates/tw-app/assets/queries/markdown/injections.scm`
- 前置条件：应用运行中，`notes.md` 内含一个 ```typst 围栏与一个 ```rust 围栏
- 步骤：
  1. 打开该文件，观察 ```typst 围栏内的 `= 标题` 与 `*强调*`
  2. 观察 ```rust 围栏内的 fn/let 着色（未注册语言，预期纯色）
- 预期：
  1. typst 围栏获得 typst 语法色（注入复用已注册的 typst grammar）
  2. rust 围栏内容为普通文字色、不报错不崩溃
- 自动化：注册路径机检（`register_editor_languages` + LanguageRegistry）；注入效果的逐语言断言依赖组件库 highlighter 行为，实机目检

### CASE-03 无头 agent compile 拒绝 Markdown

- 覆盖：`crates/tw-app/src/agent/client.rs`
- 前置条件：无需运行实例；`notes.md` 存在
- 步骤：
  1. `typst-writer agent compile notes.md --out out.pdf`
- 预期：
  1. 退出码 1，回复 JSON `ok:false`，错误含「是 Markdown 文档」；不产生 out.pdf
- 自动化：`agent.rs::agent_reports_markdown_kind_and_refuses_headless_md_compile`

### CASE-04 agent status 报 kind 与 compile n/a

- 覆盖：`crates/tw-app/src/agent/mod.rs`
- 前置条件：应用运行中，打开一个 .md 与一个 .typ
- 步骤：
  1. `typst-writer agent status | jq '.result.documents[].kind'`
  2. 切到 md 标签页后 `typst-writer agent status | jq '.result.compile'`
  3. md 入口下 `typst-writer agent export-pdf --out x.pdf`
- 预期：
  1. 两个文档分别报 "markdown" 与 "typst"
  2. `{"state":"n/a","format":"markdown"}`
  3. `ok:false`，错误含「Markdown 文档暂不支持导出 PDF」
- 自动化：`agent.rs::agent_reports_markdown_kind_and_refuses_headless_md_compile`（1、2）+ `mod.rs` export-pdf 分支由同文件门禁覆盖；第 3 步的 reply 断言在同测试的 export 分支（`export_png_to_directory_for_agent` 经 channel 返回错误已被 `files.rs` 既有测试模式覆盖，PDF 分支走同一 entry_kind 检查）

### CASE-05 诊断面板对 md 显示空态

- 覆盖：`crates/tw-app/src/diagnostics_panel.rs`
- 前置条件：应用运行中，打开 `notes.md`
- 步骤：
  1. 打开诊断面板
- 预期：
  1. 面板显示空态（对勾图标 + 无诊断行），不显示任何条目
- 自动化：`markdown.rs::diagnostics_stay_empty_for_a_markdown_document`（diagnostics-empty 选择器、无 diag-0 行）

### CASE-06 编辑器语言注册

- 覆盖：`crates/tw-app/src/lib.rs`
- 前置条件：无
- 步骤：
  1. `cargo test -p tw-app --lib`（含全部 ui_render 测试，setup 均调用 register_editor_languages）
- 预期：
  1. typst 与 markdown、markdown_inline 三条 grammar 注册成功，无 panic
- 自动化：全部测试隐式覆盖（任何测试 setup 都走双语法注册路径）

### CASE-07 预览面板的原生 Markdown 渲染

- 覆盖：`crates/tw-app/src/preview.rs`
- 前置条件：应用运行中，打开 `notes.md`
- 步骤：
  1. 观察预览面板：标题层级、列表、加粗、表格、引用块的渲染
  2. 在编辑器键入 `## 新章节` 并回车
  3. 切到 .typ 文档再切回
  4. 固定 md 入口（预览入口）后切到 .typ 文档
- 预期：
  1. 面板直接渲染 Markdown 元素（无分页背景、无缩放步进，页脚「Markdown 预览」）
  2. 新标题实时出现在预览中，无编译等待
  3. .typ 显示页管线，切回恢复 markdown 渲染
  4. 固定后即使焦点在 .typ，预览仍是 md 的渲染
- 自动化：`markdown.rs::the_preview_renders_a_markdown_document_directly`（1、2）、`markdown.rs::the_markdown_preview_follows_the_pinned_entry`（3、4）；渲染观感（标题大小、表格边框）归本条目检

### CASE-08 状态栏编译指示

- 覆盖：`crates/tw-app/src/status_bar.rs`
- 前置条件：应用运行中，md 与 typ 各开一个
- 步骤：
  1. md 标签页下看状态栏左下编译指示
  2. 切到 .typ 再看
- 预期：
  1. 显示「Markdown」与中性点（不转圈、不显示「已编译 · N ms」）
  2. 恢复 typst 的编译状态显示
- 自动化：`status_text` 单元测试保证 typst 侧不变；md 分支由 `markdown.rs` 各测试的编译终态断言间接覆盖（Ok 状态 + n/a agent 回复）；指示文案的实机观感归本条

### CASE-09 kind 决定的管线让位

- 覆盖：`crates/tw-app/src/workspace.rs`
- 前置条件：应用运行中，打开 `notes.md`
- 步骤：
  1. 编辑 md 文档（键入、保存）
  2. `Ctrl/Cmd+G` 打开大纲面板
- 预期：
  1. 无编译回路（状态不悬挂）、无 LSP 流量（tinymist 无该文件条目）、状态栏无异常
  2. 大纲列出 `#`/`##` 标题，点击跳到对应行
- 自动化：`markdown.rs::a_markdown_document_gets_its_own_language_and_outline`（大纲与跳转）；「无编译回路」由各测试的 Ok 终态断言覆盖

### CASE-10 打开与替换时的 kind 判定

- 覆盖：`crates/tw-app/src/workspace/documents.rs`
- 前置条件：应用运行中
- 步骤：
  1. 目录树/「打开…」打开 .md 文件
  2. 命令行 `typst-writer notes.md` 启动
- 预期：
  1. 「打开…」路径的编辑器语言是 markdown
  2. 命令行启动路径同样是 markdown（同一 kind 重算分支）
- 自动化：`markdown.rs`（open_recent 路径）；命令行启动路径由 `with_storage` 的 kind 重算 + `set_highlighter` 覆盖（同分支），实机启动确认一次

### CASE-11 导出对 md 的拒绝

- 覆盖：`crates/tw-app/src/workspace/export.rs`
- 前置条件：应用运行中，打开 `notes.md`
- 步骤：
  1. 「导出 PDF…」
  2. 「导出 PNG…」
- 预期：
  1. 状态栏 Info 提示「Markdown 文档暂不支持导出 PDF」，无对话框
  2. 同理「…导出 PNG」
- 自动化：`markdown.rs::typst_only_commands_refuse_a_markdown_document`（PDF 分支）；PNG 交互分支走同一 entry_kind 检查（同一模式），实机点一遍确认提示

### CASE-12 LSP 对 md 静默

- 覆盖：`crates/tw-app/src/workspace/lsp.rs`
- 前置条件：应用运行中（tinymist 已启动），打开 .md
- 步骤：
  1. 编辑并保存 md 文档
  2. 打开同目录 .typ 文件
- 预期：
  1. tinymist 日志/行为无该 md 文件的 didOpen（无 md 补全、无 md 诊断）
  2. typst 文件的补全/诊断照常
- 自动化：`lsp_sync_document_uri` 早返回由全部 md 测试隐式覆盖（md 打开路径不再建条目）；服务端行为属黑盒，实机确认

### CASE-13 存储为换格式

- 覆盖：`crates/tw-app/src/workspace/save.rs`
- 前置条件：应用运行中，打开 `doc.typ`
- 步骤：
  1. 「存储为…」输入 `doc.md` 回车
  2. 看编辑器语言、大纲与状态栏
- 预期：
  1. 落盘 doc.md
  2. 编辑器切 markdown 高亮，`= 一级` 不再是大纲条目（空大纲），编译指示变「Markdown」
- 自动化：`markdown.rs::saving_as_a_markdown_name_moves_the_document_to_the_markdown_kind`

### CASE-14 tw-markup 模块面

- 覆盖：`crates/tw-markup/src/lib.rs`
- 前置条件：无
- 步骤：
  1. `cargo test -p tw-markup`
- 预期：
  1. 全绿（含 markdown_outline 9 项）
- 自动化：同上；无用户可见手工项

### CASE-15 markdown_outline 解析

- 覆盖：`crates/tw-markup/src/markdown_outline.rs`
- 前置条件：无
- 步骤：
  1. `cargo test -p tw-markup markdown_outline`
- 预期：
  1. 9 项全过：ATX 1-6 级与字节偏移、7 个 `#` 不算、空格要求、缩进不算、标题修剪、围栏内不算（``` 与 ~~~、关门须同字符且足够长、关门行不带 info string）、Setext 不算
- 自动化：同上；无用户可见手工项

## 未覆盖 / 说明

- 高亮的逐 token 颜色（CASE-01/02）依赖组件库 highlighter 与主题映射，机检到「语言已应用」为止；观感项目检。
- tinymist 服务端的黑盒行为（CASE-12）无法在无头测试断言「没有网络流量」，以应用侧早返回 + 实机观察覆盖。
- `html`/`yaml`/`toml` 围栏在本次特性集下不注入（相应 grammar 未注册），预期纯文本色；组件库注入查询保留这些条目，未来开启对应特性即自动生效。
