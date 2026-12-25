# [bug] 诊断：位置越界的诊断在换算失败时被静默丢弃

issue: #62（https://github.com/LiuYinCarl/typst-writer/issues/62）

## 复现结论

已复现（静态核实：代码审读；未做真机操作）。

## 证据清单

- 严格换算：`crates/tw-text/src/coords.rs:59-65`，文档写明 `pos.character` 超过行尾、落在多码元标量中间、行号越界时返回 `None`。
- 波形线跳过：`crates/tw-app/src/workspace.rs:1419-1427`，`.filter_map(|d| { let range = d.range.clone()?; let lsp = bridge::byte_range_to_lsp_range(text, range)?; ... })`，换算失败的诊断不进 `source`。
- 面板行跳过：`workspace.rs:3359` 的 `let Some(range) = bridge::byte_range_to_lsp_range(text, byte_range) else { continue; };`；跨文件条目 `workspace.rs:3390` 的 `other_file_target(file, d.range.clone(), other_file_text)?`。
- 点击无动作：`crates/tw-app/src/diagnostics_panel.rs:124-137`，`if let Some(byte) = tw_text::utf16_pos_to_byte(...) { this.jump_to_byte(...) }`，`None` 时没有任何反馈。
- 触发条件：LSP 诊断按版本推送，引擎诊断按编译落地更新，二者携带的都是「当时文本」的位置；用户继续输入后到下一次推送 / 编译之间，旧位置就可能落在多字节字符中间。

## 疑似模块

界面 / UI（诊断）
