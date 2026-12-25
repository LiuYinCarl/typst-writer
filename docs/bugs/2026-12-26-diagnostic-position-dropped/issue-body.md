### 现象

`tw_text::utf16_pos_to_byte`（`crates/tw-text/src/coords.rs:65`）对越界位置——行号超出、列超过行尾、落在代理对中间——返回 `None`，而所有调用方对 `None` 都是无声处理，一条诊断就此从界面上消失：

- 编辑器波形线：`apply_doc_diagnostics` 里 `bridge::byte_range_to_lsp_range(text, range)?` 跳过该条（`crates/tw-app/src/workspace.rs:1419-1427`）。
- 诊断面板：`convert_engine_diagnostics` 换算失败即 `continue`（`workspace.rs:3359`），跨文件条目用 `?` 丢弃（`workspace.rs:3390`）。
- 面板点击：`utf16_pos_to_byte` 为 `None` 时不做任何动作（`crates/tw-app/src/diagnostics_panel.rs:124-137`）。

预期：只要诊断本身有效，界面就应尽量保留它；确实无法定位的条目以「无位置」形式可见。

### 复现步骤

1. 让文档产生一条诊断，然后继续编辑，使该诊断的范围端点落在新的多字节字符中间或行尾之外（诊断在重新编译 / 服务端推送前仍是旧位置）。
2. 观察波形线与诊断面板：该条缺失；或面板有这一行但点击无反应。

### 复现结论

已复现（复现方式：代码审读；未做真机操作）。

### 期望 vs 实际

- 期望：按 LSP 约定把越界的列钳到行尾、越界的行钳到末行；无法定位的条目在面板中保留并标注「无位置」。
- 实际：换算失败即静默丢弃。

### 环境

- 版本 / build：main @ 0a7366c
- 系统 / 设备：与平台无关
- 入口：本地 Debug / Release 均如此

### 证据

- 见 docs/bugs/2026-12-26-diagnostic-position-dropped/

### 疑似模块

界面 / UI（诊断）

### 其他

- 来源：2026-12-26 全量代码 review。
