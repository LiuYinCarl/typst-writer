# [bug] 测试：真实 tinymist 补全回环在负载下偶发超时

issue: #87（https://github.com/LiuYinCarl/typst-writer/issues/87）

## 复现结论

偶发（flaky）：当日 5 次全量运行失败 1 次；单独重跑 3/3 通过。

## 证据清单

- 01-flaky-run.txt：失败那轮的输出、单独重跑结果、测试的等待方式与客户端请求超时。

## 观察

- 失败断言：`typing a trigger character must open the menu with server items (open=false, items=0)`，等满 10 秒真实时间后失败；失败那轮整个 ui_render 二进制跑了 10.56 秒（平时约 4 秒）。
- 测试本身已有 10 秒轮询，但 tw-lsp 客户端每个请求的超时是 5 秒：机器负载高时 tinymist 首个补全请求若超过 5 秒，请求已在客户端超时，菜单永远不会打开，测试再等也只是等到自己的截止时间。
- 同日其余 4 次全量运行（含同一测试）均通过；触发该次的改动（pin 槽位重构）不触及补全链路。

## 疑似模块

测试 / LSP 客户端请求超时
