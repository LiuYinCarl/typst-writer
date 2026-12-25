# [bug] 测试：engine_tests 在非 macOS 平台断言 font_dirs 为空，Linux 上必假

issue: #59（https://github.com/LiuYinCarl/typst-writer/issues/59）

## 复现结论

已复现（静态核实：代码审读；未在 Linux 实跑）。

## 证据清单

- 断言：`crates/tw-typst-engine/tests/engine_tests.rs:596-599`，`#[cfg(not(target_os = "macos"))] { assert!(config.font_dirs.is_empty()); }`。
- 实现：`crates/tw-typst-engine/src/config.rs:74-76`，`font_dirs_for` 的兜底分支（macOS / Windows 之外的一切平台）无条件 `dirs.push("/usr/share/fonts")` 与 `/usr/local/share/fonts`。
- 自相矛盾的测试：`config.rs:189` 的单元测试断言 Linux 结果包含 `/usr/share/fonts`。
- 门禁平台：`.github/workflows/ci.yml` 与 `release.yml` 的测试只在 `macos-15` 运行，所以该断言从未被执行到。

## 疑似模块

构建与脚本（测试代码）
