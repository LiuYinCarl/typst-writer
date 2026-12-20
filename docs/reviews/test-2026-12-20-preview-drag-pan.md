# 测试评审：预览拖拽平移（issue #52 修复）

- 日期：2026-12-20
- 分支：bugfix/52-preview-drag-pan
- 结论：pass（无 open P0/P1）

## 自动化覆盖审核

| 行为 | 测试 | 结果 |
|---|---|---|
| 按住左键拖动平移（双轴，含越界方向钳制） | `preview_pan::preview_pan_moves_the_viewport_and_never_jumps_the_caret` | 先红后绿 |
| 低于阈值按下-释放仍是点击跳源 | `preview_pan::a_press_release_below_the_threshold_jumps_to_the_source` | 红绿两阶段均绿（守卫） |
| 平移稳定后反向同步编辑器、光标不动、不弹回 | `preview_pan::a_settled_pan_reverse_syncs_the_editor_without_bouncing` | 先红后绿 |
| 缩放溢出进入滚动范围（max_x > 0 布局契约） | 同第一个测试内的 `preview_scroll_max_x` 断言 | 先红后绿 |
| 回归：既有 112 个 headless UI 测试 + 全 workspace 测试 | `cargo test --workspace` | 全绿 |
| 点击跳源的测试点选区（短行左侧列才命中字形） | 测试注释已记录与 `reverse_jump_target` 相同的知识 | - |

## 先红后绿证据（探针正确性）

- 修复前（仅探针提交在树上）：`cargo test -p tw-app --test ui_render preview_pan` →
  两个 pan 测试 FAILED（偏移不动 = 用户报告的现象），点击守卫测试 ok。
- 修复后：4 passed; 0 failed。
- 修复内容分两层，均有测试钉住：手势层（按下锚定、阈值提升、释放判定、越界外清理）、
  布局层（内容盒宽度 = 最宽页 + 内边距，flex_none 防收缩，max_x 断言）。

## 确定性

- 时间敏感路径走 `advance_clock`（settle 防抖）注入时钟；无 sleep 等待成功信号以外的用途。
- 测试点位/文档文本固定，无随机；`wait_for_version`/`wait_for_bounds` 轮询外部编译线程，
  与既有 preview_follow 测试同一模式。

## 手工验证清单

见 `docs/testing/cases/2026-12-20-preview-drag-pan.md`。重点：Windows 真机路径
（本仓库 CI 无 Windows GUI 自动化，发布构建只覆盖编译正确性）。

## 备注

- `agent-worktree-claim` 引用的 `references/review-gates.md` 与 `review-record.py`
  校验脚本在本机 skill 包中不存在，记录为手写格式；后续接入时可补跑机器校验。
