# Bug 工作流：提报 -> 确认 -> 修复 -> 归档

本文约定「用户在 agent 会话里报告 bug」之后发生的全部动作。提 bug 与修 bug 的
代码 / 文档改动一律走 worktree 认领流程，本文只讲 bug 特有的部分。

GitHub 侧需要的资产：issue 表单 `.github/ISSUE_TEMPLATE/bug_report.yml`、标签
`bug` / `confirmed` / `needs-info` / `fixing` / `fixed` / `wontfix`（清单以 skill 的
`assets/labels.tsv` 为准，缺失时 `ensure-labels.sh` 会幂等补建，不用手配）。

## 一句话流程

确认复现 -> 证据入 `docs/bugs/` -> `gh issue create` 立案 -> （攒批）拉清单修复
-> issue 评论贴根因 / 步骤 / 验证结果 -> merge 回主干 -> 关闭 issue。

## 提报

1. **确认 bug 存在。** 能本地复现的当场复现（对应测试 / 脚本 / 模拟器），复现方式
   写进 issue。无法复现（真机-only、依赖用户数据等）也照常立案：复现结论标
   「无法复现」，写清已尝试的手段，标签用 `needs-info`，不要为了立案而谎报已复现。
2. **证据落库。** GitHub API 不支持给 issue 直接传附件，所以截图、日志、触发问题
   的数据等统一存进仓库 `docs/bugs/<日期>-<短名>/`（目录名由 `bug-new.sh` 生成，
   建后不改名；随 worktree 提交合入主干），issue 正文用仓库相对路径引用即可内联
   渲染：`![说明](docs/bugs/<目录>/文件.png)`。截图裁到关键区域，避免仓库膨胀。
3. **立案。** 标题 `[bug] <模块>：<一句话现象>`；先跑一次 `ensure-labels.sh` 补齐缺失
   标签（`bug-new.sh --create` 会自动做），再按 `.github/ISSUE_TEMPLATE/bug_report.yml`
   的字段把正文存一份到证据目录（`issue-body.md`），关闭后与证据一起存档。

   ```sh
   gh issue create --title "[bug] 导出：选 A4 后闪退" \
     --body-file docs/bugs/<目录>/issue-body.md --label bug,confirmed
   ```

4. **打标签**：`bug` 必打；复现结论对应 `confirmed` 或 `needs-info`（两者互斥，
   立案阶段不带 `fixing` / `fixed` / `wontfix`）。

## 修复（bug 攒批后）

1. 拉清单：`gh issue list --label bug --state open`，和用户确认本轮修哪些。
2. 每个 bug 一个认领 + worktree：分支名 `bugfix/<issue#>-<短名>`
   （例 `bugfix/42-export-crash`），认领提交写明 issue 编号；同时
   `gh issue edit <#> --add-label fixing`。
3. 按项目规范完成 修复 -> 检查（自检命令以本仓库 AGENTS.md / Makefile 为准）。
4. **过程存档**：`gh issue comment <#>` 贴上根因、改动点（文件级）、验证步骤与
   结果（跑了哪些测试 / 脚本、关键输出摘要；修复前后对比截图入 `docs/bugs/`）。
5. `git merge --no-ff` 回主干后，在同一条评论补 merge commit hash，然后关闭：

   ```sh
   gh issue close <#> --comment "已修复，合入 <merge-commit-hash>，验证记录见上。"
   gh issue edit <#> --add-label fixed
   ```

6. 不修的也要留痕：信息不足 -> `needs-info` + 评论里列出缺什么；决定不修 ->
   `wontfix` 并说明原因，不要静默挂着。

## 标签约定

标签分 `type`（issue 是什么）与 `state`（流程走到哪）；`type` 只有 `bug`，`state`
的互斥与打标时机如下：

| 标签 | 分类 | 含义 | 打标时机 |
|---|---|---|---|
| `bug` | type | 缺陷本体 | 立案即打，必备 |
| `confirmed` | state | 已确认可复现；与 `needs-info` 互斥 | 复现成功 |
| `needs-info` | state | 信息不足，等补充；与 `confirmed` 互斥 | 无法复现 / 缺关键信息 |
| `fixing` | state | 已认领、修复进行中 | 认领分支后 |
| `fixed` | state | 已修复并合入主干，随关闭保留（检索存档靠它） | 关闭时 |
| `wontfix` | state | 经决定不修；与 `fixed` 互斥 | 决定不修关闭时 |

标签缺失不用手建：skill 的 `scripts/ensure-labels.sh` 按清单幂等补建；
`bug-new.sh --create` 与 `bug-close.sh` 会自动调用。

## 与其它流程的关系

- 修 bug 的代码改动完全走 worktree 认领 + 检查流程；涉及生成物（工程文件、代码、
  锁文件）时合并后要重跑对应命令。
- `docs/bugs/` 只进证据材料，不进代码；issue 关闭后保留作存档，不清理。
- 存档检索：修过的 bug 用 `gh issue list --label fixed --state closed`；动手修新
  bug 前先搜历史 issue，避免重复立案。
- 根因模式与验证纪律见 skill 的 `references/root-cause-patterns.md`。
