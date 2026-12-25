# [bug] 测试：real_documents 首轮运行出现一次测试数据读取失败的偶发失败

issue: #60（https://github.com/LiuYinCarl/typst-writer/issues/60）

## 复现结论

偶现（本机 10 次全量 / 定向运行中出现 1 次，冷构建后的首轮；之后未再复现）。

## 证据清单

- 首轮运行输出（2026-12-26，macOS 27.2.0 arm64，debug 构建）：

  ```text
       Running tests/real_documents.rs
  test physics_equation_sheet_compiles_with_packages ... FAILED
  test differential_equations_notes_compiles_with_local_template ... FAILED
  thread 'physics_equation_sheet_compiles_with_packages' panicked at crates/tw-typst-engine/tests/real_documents.rs:21:29:
  thread 'differential_equations_notes_compiles_with_local_template' panicked at crates/tw-typst-engine/tests/real_documents.rs:21:29:
  test result: FAILED. 1 passed; 2 failed; 0 ignored
  ```

- `real_documents.rs:21` 是 `source_of` 的 `std::fs::read_to_string(path).unwrap_or_else(|e| panic!("failed to read {}: {e}", ...))`，即读取 `eq-sheet.typ` 与 `diff-eq/diff-eq.typ` 失败；同一轮里第三个用例（读取 `nudt-paper/thesis.typ`）通过。
- 之后的运行全部通过：`cargo test -p tw-typst-engine --test real_documents -- --test-threads=1`（3/3），定向重跑 8 次（8/8），`scripts/coverage.sh` 全量运行（3/3）。
- 未留存的信息：当时用于过滤输出的 grep 只保留了 `test result` / `FAILED` / `panicked` 行，panic 消息里的 IO 错误种类没有记录下来。

## 疑似模块

构建与脚本（测试代码）
