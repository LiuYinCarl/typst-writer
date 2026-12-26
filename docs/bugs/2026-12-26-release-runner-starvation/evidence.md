# [bug] 发布：macOS job 领不到 runner，Release 被平台取消，r84 之后没有产出 release

issue: #81（https://github.com/LiuYinCarl/typst-writer/issues/81）

## 复现结论

已复现（GitHub Actions 运行记录 + job 注解；与本地环境无关）。

## 证据清单

- 运行记录（`gh run list`）：

  | 运行 | 提交 | 结果 |
  |---|---|---|
  | 51376608744 | 9aa8d08（2026-12-23） | gate / Linux / Windows 构建成功；macOS 构建 job 排队 15 分 02 秒后被取消，发布跳过 |
  | 51379591231 | 0a7366c（2026-12-23） | gate job 在运行创建约 1 小时 53 分后才进入排队，15 分 02 秒后被取消 |
  | 51836660203 | 5cdad75（2026-12-26） | gate job 15 分 01 秒后被取消；`gh run rerun --failed` 后成功，产出 v0.1.0-r88（2026-12-25 20:40Z） |

- 被取消 job 的共同特征：结论 `cancelled`、零个 step、无 runner 名——从未被
  runner 领走，不是执行失败。
- GitHub 注解（`gh api repos/LiuYinCarl/typst-writer/check-runs/<job-id>/annotations`）：

  ```text
  failure: The job was not acquired by Runner of type hosted even after multiple attempts
  notice: Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times.
  ```

- 时间线：v0.1.0-r84（2026-12-21）之后到 2026-12-25 之间没有 release 产出；
  该窗口内的三次失败此前未被发现。恢复手段为重跑 failed jobs（0 次额外重试
  即成功——排队窗口错开后 runner 正常发放）。
- CI（ci.yml）同样受影响：同窗口内 CI 的 macOS job 也以同样方式被取消。

## 疑似模块

发布 / CI（GitHub 托管 runner 容量）
