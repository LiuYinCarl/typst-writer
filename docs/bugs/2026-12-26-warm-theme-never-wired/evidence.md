# [bug] 主题：暖色主题对（暖昼/暖夜）从未接线，应用实际使用默认主题

issue: #57（https://github.com/LiuYinCarl/typst-writer/issues/57）

## 复现结论

已复现（静态核实：代码审读 + git 历史；未做真机截图）。

## 证据清单

- 零调用点：`grep -rn --include='*.rs' "theme::install\|theme::apply\|crate::theme\|WarmThemes\|WARM_THEMES" crates/tw-app | grep -v "src/theme.rs"` 无输出。
- 历史核实：`git log --all --oneline -S"theme::install"` 与 `-S"theme::apply"` 均无提交——这两个调用在仓库任何引用上都不曾出现或消失。
- `git show --stat 6abea7f`：合并提交只新增 `crates/tw-app/assets/themes/warm.json`（125 行）与 `crates/tw-app/src/theme.rs`（103 行），`lib.rs` 不在变更列表。
- `git grep -n "theme" 6abea7f -- crates/tw-app/src/lib.rs`：当时 `apply_theme_preference`（151-157 行）即为不含暖色换入的三分支 match，与 HEAD 一致。
- HEAD 位置：`crates/tw-app/src/theme.rs:34`（`install`）、`theme.rs:54`（`apply`）无调用者；实际入口 `crates/tw-app/src/lib.rs:164-171`（`apply_theme_preference`）、`lib.rs:630-648`（`run` 内主题初始化）、`crates/tw-app/src/workspace.rs:2513`（视图菜单 `set_theme_mode`）。
- `theme.rs:77` 的单测只调用 `theme::apply` 本身，不经过应用入口，所以接线缺失时仍然全绿。

## 疑似模块

界面 / UI（主题接线）
