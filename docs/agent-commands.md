<!-- 由 make agent-docs 从命令注册表生成；勿手改（快照测试逐字节比对）。 -->

# Agent 命令参考

`typst-writer agent <命令> [参数]` —— 人能通过菜单 / 快捷键 / 对话框做的每一件事，AI 都能用命令行做。命令与 GUI 走同一条分发路径：通用动作经 gpui 动作注册表分发（与按键、菜单点击相同），参数化命令调用对话框确认后走的同一批下游方法。

需要应用正在运行（先 `typst-writer [文档]` 启动）；每条命令回复一行 JSON `{"ok":…}`。无头命令 `agent compile` 不需要实例。

## 参数化与读取命令

| 命令 | 参数 | 说明 | 替代的对话框动作 |
|---|---|---|---|
| `open` | --path <路径> | 以新标签页打开文档（替代「打开…」对话框） | `typst_writer::Open` |
| `open-recent` | --path <路径> | 以新标签页打开最近列表中的文档（OpenRecent 是参数化动作，无法按名构造） | `typst_writer::OpenRecent` |
| `save-as` | --path <路径> | 把焦点文档写到指定路径（替代「存储为…」对话框） | `typst_writer::SaveAs` |
| `set-text` | --text <值>（可选） --file <路径>（可选） | 把焦点文档的缓冲整体替换为新文本（--text 与 --file 二选一，至少给一个；不经磁盘；digest 与已存内容一致时不标脏；触发 LSP 同步与一次编译） | — |
| `insert-text` | --text <值> | 在焦点文档光标处插入文本（与链接插入同一条 apply_format 通路） | — |
| `goto-line` | --line <非负整数> | 把光标跳到指定行（1 起，替代「跳转到行…」输入框） | `typst_writer::GotoLine` |
| `insert-table` | --rows <非负整数> --cols <非负整数> | 在焦点文档选区插入表格骨架（替代表格对话框） | `typst_writer::InsertTable` |
| `insert-link` | --url <值> --text <值>（可选） | 在焦点文档选区插入链接（替代链接对话框；空文字时显示地址） | `typst_writer::InsertLink` |
| `insert-image` | --file <路径> --strategy <值>（可选） | 把图片复制到文档旁 assets/ 并插入引用；文档须已保存；同名不同内容时需 --strategy（overwrite 覆盖，rename 编号改名） | `typst_writer::InsertImage` |
| `text-color` | --named <值>（可选） --hex <值>（可选） --clear | 包裹/清除文字颜色（替代颜色调色板）：--named red / --hex ff5500 / --clear 三选一 | `typst_writer::TextColor` |
| `font-family` | --name <值> | 设置字体（替代字体选择对话框）：有选区时用 #text(font: ...) 包裹选区，无选区时写入/更新文档的 #set text(font: ...)；--name 取自 `fonts` 命令 | `typst_writer::FontFamily` |
| `export-pdf` | --out <路径> --timeout <非负整数>（可选） | 重新编译预览入口并把 PDF 写到指定路径（替代「导出 PDF…」对话框；异步，成功或失败的回复在写盘完成后送达；--timeout 秒数默认 60，上限 600） | `typst_writer::ExportPdf` |
| `export-png` | --dir <路径> --overwrite | 重新编译预览入口并把每页 PNG 写到目录（异步，成功或失败的回复在写盘完成后送达）；目标目录已有同名文件时需 --overwrite | `typst_writer::ExportPng` |
| `pin-tree-root` | --dir <路径> | 打开指定目录：目录树以它为根并记住它，下次启动恢复（替代「打开目录…」的目录选择对话框） | `typst_writer::PinTreeRoot` |
| `new-file` | --path <路径> | 在 --path（完整路径，父目录须已存在）新建空文件并刷新目录树；名字不合法或已存在则拒绝 | — |
| `new-folder` | --path <路径> | 在 --path（完整路径，父目录须已存在）新建文件夹并刷新目录树；名字不合法或已存在则拒绝 | — |
| `rename` | --from <路径> --to <值> | 把 --from 指向的文件/文件夹改名为 --to（新名字，不是路径）；已打开的标签页与最近列表跟随 | — |
| `delete` | --path <路径> --recursive | 把 --path 移到系统回收站；有未保存修改的文件拒绝；删文件夹须加 --recursive | — |
| `new-from-template` | --id <值> | 按模板新建文档（先 `agent templates` 查 id） | `typst_writer::NewFromTemplate` |
| `quit` | --force | 退出应用；有未保存文档时默认拒绝并列出它们，--force 才真正退出 | `typst_writer::Quit` |
| `text` | --raw | 焦点文档的当前缓冲文本（--raw 由客户端原样输出纯文本而非 JSON，便于管道；JSON 信封在去掉 --raw 时返回） | — |
| `status` | — | 文档列表（标签/脏/路径/统计）、活动与副组指针、视图开关、分屏、编译与 LSP 状态、预览入口固定 | — |
| `diagnostics` | — | 当前文档生效的诊断（LSP 优先，引擎兜底） | — |
| `outline` | — | 当前文档的大纲条目（层级/标题/字节偏移） | — |
| `recent-files` | — | 「打开最近」列表 | — |
| `templates` | — | 内置模板的 id 与名称 | — |
| `fonts` | — | 当前可用的字体家族（嵌入字体 + 本机系统与用户字体） | — |
| `symbol-search` | --query <值> --limit <非负整数>（可选） | 符号目录模糊搜索（与符号面板同一打分） | — |

## 通用动作命令

下列动作可直接 `agent <kebab 名>` 分发（与菜单 / 快捷键同路径），参数一律无。完整注册表名（如 `typst_writer::ToggleBold`）也可直接作为命令名：

| 命令 | 动作 |
|---|---|
| `about` | `typst_writer::About` |
| `accept-completion` | `typst_writer::AcceptCompletion` |
| `align-center` | `typst_writer::AlignCenter` |
| `align-left` | `typst_writer::AlignLeft` |
| `align-right` | `typst_writer::AlignRight` |
| `block-math` | `typst_writer::BlockMath` |
| `blockquote` | `typst_writer::Blockquote` |
| `bullet-list` | `typst_writer::BulletList` |
| `clear-formatting` | `typst_writer::ClearFormatting` |
| `clear-recent-files` | `typst_writer::ClearRecentFiles` |
| `close` | `typst_writer::Close` |
| `code-block` | `typst_writer::CodeBlock` |
| `copy` | `input::Copy` |
| `cursor-back` | `typst_writer::CursorBack` |
| `cursor-forward` | `typst_writer::CursorForward` |
| `cut` | `input::Cut` |
| `find` | `typst_writer::Find` |
| `goto-outline` | `typst_writer::GotoOutline` |
| `heading-1` | `typst_writer::Heading1` |
| `heading-2` | `typst_writer::Heading2` |
| `heading-3` | `typst_writer::Heading3` |
| `heading-demote` | `typst_writer::HeadingDemote` |
| `heading-promote` | `typst_writer::HeadingPromote` |
| `inline-math` | `typst_writer::InlineMath` |
| `insert-horizontal-rule` | `typst_writer::InsertHorizontalRule` |
| `insert-outline` | `typst_writer::InsertOutline` |
| `new` | `typst_writer::New` |
| `open-typst-docs` | `typst_writer::OpenTypstDocs` |
| `ordered-list` | `typst_writer::OrderedList` |
| `paste` | `input::Paste` |
| `pin-preview-entry` | `typst_writer::PinPreviewEntry` |
| `redo` | `input::Redo` |
| `refresh-preview` | `typst_writer::RefreshPreview` |
| `replace` | `typst_writer::Replace` |
| `reveal-in-finder` | `typst_writer::RevealInFinder` |
| `save` | `typst_writer::Save` |
| `select-all` | `input::SelectAll` |
| `set-theme-dark` | `typst_writer::SetThemeDark` |
| `set-theme-light` | `typst_writer::SetThemeLight` |
| `set-theme-system` | `typst_writer::SetThemeSystem` |
| `show-completions` | `input::ShowCompletions` |
| `split-horizontal` | `typst_writer::SplitHorizontal` |
| `split-vertical` | `typst_writer::SplitVertical` |
| `toggle-auto-save` | `typst_writer::ToggleAutoSave` |
| `toggle-bold` | `typst_writer::ToggleBold` |
| `toggle-diagnostics` | `typst_writer::ToggleDiagnostics` |
| `toggle-editor-pane` | `typst_writer::ToggleEditorPane` |
| `toggle-highlight` | `typst_writer::ToggleHighlight` |
| `toggle-italic` | `typst_writer::ToggleItalic` |
| `toggle-line-numbers` | `typst_writer::ToggleLineNumbers` |
| `toggle-live-preview` | `typst_writer::ToggleLivePreview` |
| `toggle-preview-pane` | `typst_writer::TogglePreviewPane` |
| `toggle-preview-side` | `typst_writer::TogglePreviewSide` |
| `toggle-scroll-sync` | `typst_writer::ToggleScrollSync` |
| `toggle-soft-wrap` | `typst_writer::ToggleSoftWrap` |
| `toggle-split` | `typst_writer::ToggleSplit` |
| `toggle-strike` | `typst_writer::ToggleStrike` |
| `toggle-symbols` | `typst_writer::ToggleSymbols` |
| `toggle-tree` | `typst_writer::ToggleTree` |
| `toggle-underline` | `typst_writer::ToggleUnderline` |
| `undo` | `input::Undo` |
| `unpin-preview-entry` | `typst_writer::UnpinPreviewEntry` |
| `unpin-tree-root` | `typst_writer::UnpinTreeRoot` |
| `zoom-in` | `typst_writer::ZoomIn` |
| `zoom-out` | `typst_writer::ZoomOut` |
| `zoom-reset` | `typst_writer::ZoomReset` |

## 无头命令（不需要运行中的实例）

| 命令 | 参数 | 说明 |
|---|---|---|
| `compile` | `<输入.typ> [--out <out.pdf>] [--png-dir <目录>]` | 无头编译 Typst 源（不需要运行中的实例）；相对 include/import/图片按输入文件所在目录解析；PDF 写 --out，每页 PNG 写 --png-dir；编译错误以 JSON 列出 |

## 说明

- 带值参数支持 `--flag value` 与 `--flag=value` 两种写法；值以 `--` 开头时用后者（或改用 JSON 请求）。布尔 flag 不带值。
- 参数值默认按字符串传递；只有标注为 `<非负整数>` 的参数会解析为数字，非法数字直接报错，不会静默回退。
- `set-text` 的 `--text` 与 `--file` 二选一，至少给一个（`--file` 由客户端读取后作为文本发送）。
- `text --raw` 是 JSON 信封的例外：客户端原样打印缓冲文本，便于管道；不带 `--raw` 时返回普通 JSON 回复。
- `export-pdf` / `export-png` 是异步命令：回复在写盘完成（成功或失败）后送达，客户端会等待；`--timeout` 只影响 PDF 编译等待，默认 60 秒，上限 600 秒。
- 客户端与服务端对单行请求都有 1 MiB 上限；超限返回明确错误，不截断、不静默断开。

`agent help` 由同一份命令注册表生成，内容与本表同步。
