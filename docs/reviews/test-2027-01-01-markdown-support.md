# 测试评审：Markdown 支持（编辑、大纲与原生预览）

- 日期：2027-01-01
- 分支：feat/markdown-support（6b80457 / a94c220 / d10e57b）
- 结论：pass

## 自动化覆盖

| 行为 | 测试 | 红过的证据 |
|---|---|---|
| md 打开后编辑器语言为 markdown，大纲列出 `#` 标题并可跳转 | `markdown.rs::a_markdown_document_gets_its_own_language_and_outline` | 断言 `editor_language_for_testing == "markdown"`、outline-entry-1 点击跳到第 2 行 |
| 格式化命令对 md 拒绝（Info 提示）且不改缓冲、不标脏 | `markdown.rs::typst_only_commands_refuse_a_markdown_document` | |
| 导出 PDF 对 md 拒绝 | 同上 | |
| 诊断面板对 md 显示空态、无条目 | `markdown.rs::diagnostics_stay_empty_for_a_markdown_document` | |
| 存储为 `.typ`→`.md` 换格式：语言、大纲、编译态全跟随 | `markdown.rs::saving_as_a_markdown_name_moves_the_document_to_the_markdown_kind` | 断言编译态落定为 Ok（不悬挂 Compiling）、outline-empty 出现 |
| 预览面板对 md 走原生渲染、编辑实时到达、编译态保持终态 | `markdown.rs::the_preview_renders_a_markdown_document_directly` | 断言 markdown-preview 有界、preview-content（页管线）无界 |
| 固定 md 入口后预览跟随（跨标签切换） | `markdown.rs::the_markdown_preview_follows_the_pinned_entry` | 断言 pinned_entry 与面板分支 |
| agent status 每文档报 kind；md 入口 compile 报 n/a | `agent.rs::agent_reports_markdown_kind_and_refuses_headless_md_compile` | |
| 无头 agent compile 拒绝 .md、不产文件 | 同上 | 断言 exit 1 且 out.pdf 不存在 |
| markdown_outline 解析（ATX 级别/偏移、围栏 CommonMark 规则、Setext 排除） | `tw-markup markdown_outline` 9 项单元测试 | 评审中红过三轮后转绿：开门把 info string 首字符算进标记（` ```rust `→` ```r `，围栏永不闭合）、关门条件误杀带 info 的开门、一处测试期望自身写错——均为真缺陷，非断言迁就 |
| 管线咽喉（submit_entry / lsp_sync_document_uri 按 kind 早返回） | 全部 md 测试隐式覆盖（编译态终态、无 LSP 面板条目）+ 既有 typst 测试 152 项全绿（未回归） | |
| 依赖政策 | `make deps-deny`（advisories/bans/licenses/sources ok）+ `make deps-dup` 与 main 逐字一致 | |

## 评审中被自动化抓住的问题

1. **围栏标记长度计算把 info string 算进去**：` ```rust ` 的开门标记被算成 ` ```r `，之后任何 ` ``` ` 都关不上，后续所有行都被当作围栏内容（标题静默丢失）。按 CommonMark 重写：开门 = 至少三个同字符连跑（可带 info string），关门 = 同字符连跑不短于开门且行内无其他内容。
2. **关门条件误写为「整行同字符」**：与开门的 info string 规则冲突，` ```rust ` 连门都开不了。拆成开/关两条规则后修复。
3. 测试的固定标签下标被初始演示标签页挤位（documents[0] 是 untitled demo）——改为按标签文本定位，与既有测试实践一致。

## 门禁

`make gate` 在 d10e57b：fmt / clippy / test / coverage 全绿，行覆盖 96.82%（阈值 85）。`make smoke SECONDS=10` 通过。flaky 备注：一轮 gate 中 #87（tinymist 补全负载抖动）失败一次，复跑即绿，非本次改动引入。

## 手工验证清单

见 `docs/testing/cases/2027-01-01-markdown-support.md`（`testcase-doc.py check` 通过）：高亮逐 token 观感（CASE-01/02）、tinymist 黑盒行为（CASE-12）、命令行启动（CASE-10 第 2 步）、PNG 交互拒绝（CASE-11 第 2 步）为实机项；其余行为均有自动化断言。
