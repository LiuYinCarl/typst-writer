# 修复验证：#52 预览拖拽平移

日期：2026-12-20（分支 bugfix/52-preview-drag-pan，macOS arm64 headless）

本机 GPUI 窗口不接收合成鼠标按下事件（2026-12-18 已验证），活体点击/拖拽复现不可行；
验证走 headless UI 测试探针（真实 WorkspaceView + 真实事件分发）。

## 探针正确性（修复前，main @ ec602f4 树 + 探针测试）

```
$ cargo test -p tw-app --test ui_render preview_pan
test preview_pan::a_press_release_below_the_threshold_jumps_to_the_source ... ok
test preview_pan::preview_pan_moves_the_viewport_and_never_jumps_the_caret ... FAILED
test preview_pan::a_settled_pan_reverse_syncs_the_editor_without_bouncing ... FAILED
test result: FAILED. 2 passed; 3 failed -> 修正点选区后 2 failed（pan 测试红 = 现象复现）
```

两个 pan 测试在未修复代码上失败，失败原因即用户报告的现象：拖动后滚动偏移不变。
点击守卫测试两阶段均绿（旧实现按下即跳源、新实现释放判定，行为等价）。

## 修复后

```
$ cargo test -p tw-app --test ui_render preview_pan
test preview_pan::a_press_release_below_the_threshold_jumps_to_the_source ... ok
test preview_pan::preview_pan_moves_the_viewport_and_never_jumps_the_caret ... ok
test preview_pan::a_settled_pan_reverse_syncs_the_editor_without_bouncing ... ok
test result: ok. 4 passed; 0 failed
```

## 门禁

- cargo clippy -p tw-app --all-targets -- -D warnings：通过
- cargo test --workspace：全绿
- scripts/coverage.sh：TOTAL 行覆盖 97.02%（阈值 85），通过
- cargo fmt：已套用

## 根因（两层，均有测试钉住）

1. 输入层：预览滚动区没有任何拖拽平移处理器（grep 证据见 evidence.md）；页面
   on_mouse_down 即跳源，与平移手势天然冲突。
2. 布局层（调试中发现，比输入层更深）：滚动内容盒被拉伸为视口宽度，缩放页面的
   横向溢出只是视觉溢出，从不进入滚动 extent——paint 钳制把一切横向偏移归零，
   连滚轮横向滚动也到不了两侧（`overflow_scroll` 注释宣称的双轴可达在横向不成立）。
   修复：内容盒显式取「最宽页显示宽与面板内容宽的较大者 + 内边距」并 flex_none，
   溢出由此进入滚动 extent；测试以 `preview_scroll_max_x > 0` 钉住该契约。

调试过程中的方向语义记录：gpui 滚动偏移域为 [-max, 0]，向右拖（内容右移露出左侧）
在 x=0 起点本就被钳制为无效果；测试最终取「向左拖露出右侧溢出」的自然手势方向。
