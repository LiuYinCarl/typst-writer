# [bug] 导航：跳转目标非法时仍写入光标历史

issue: #61（https://github.com/LiuYinCarl/typst-writer/issues/61）

## 复现结论

已复现（静态核实：代码审读；未做真机操作）。

## 证据清单

- `crates/tw-app/src/workspace/cursor_history.rs:59-65`：

  ```rust
  pub fn jump_to_byte(&mut self, byte: usize, window: &mut Window, cx: &mut Context<Self>) {
      let current = self.focus_doc().editor.read(cx).cursor_position();
      self.focus_doc_mut().cursor_history.record(current);      // 先记录
      let text = self.editor_text(cx);
      let Some(pos) = tw_text::byte_to_utf16_pos(&text, byte) else {
          return;                                                // 后校验，非法时直接返回
      };
  ```

- `record`（`cursor_history.rs:32-39`）会压栈并清空 forward 栈，所以这次无效跳转既多了一条 back，也会丢掉已有的 forward 历史。
- 非法目标的现实来源：大纲条目（`tw-markup` 的 `OutlineEntry::byte`）与预览点击（引擎 `jump_from_click` 的范围）都基于编译时的文本；文本改动后、重新解析前触发跳转，字节就可能落在多字节字符中间，`byte_to_utf16_pos` 返回 `None`。

## 疑似模块

界面 / UI（导航）
