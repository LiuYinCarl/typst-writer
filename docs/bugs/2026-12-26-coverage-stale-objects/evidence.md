# [bug] 门禁：coverage.sh 的 --exclude 让过期的 tw-app 二进制污染覆盖率报表

issue: #80（https://github.com/LiuYinCarl/typst-writer/issues/80）

## 复现结论

已复现（2026-12-26 实测：同一份源码，两种调用方式相差 11 个百分点）。

## 证据清单

环境：macOS 27.2（darwin 27.2.0 arm64），rustc 1.100，cargo-llvm-cov 0.9.4，
`make coverage`（= `cargo llvm-cov --workspace --exclude tw-app --fail-under-lines 85 --summary-only`）。

- **旧口径的数字**（main @ 879fa62，合并 8 个修复分支之后，`make gate` 两次结果一致）：
  `TOTAL  Lines 6239  Missed 911  85.40%`（Regions 87.97%，Functions 87.15%）。阈值 85，
  `GATE_EXIT=0`，差 0.4 个百分点即红。
- **报表与源码对不上**：`tw-text/src/coords.rs` 被报 569 行、漏 131 行（76.98%），而该文件
  非测试部分只有约 270 行；标成未覆盖的行落在注释、空行和右花括号上
  （39、46、51、55、57、65-66、84、87-92、99-102、140-141、147-148、152-155、175-176、178-182、198、200-203、217-218、222-228、238-239、242、260、268）。
  同一报表里 `client.rs` 68.43%（漏 448 行）、`actor.rs` 52.22%、`outline.rs` 72.95%、
  `tw-typst-engine/src/lib.rs` 67.53%。
- **函数级计数为 0，但同一次运行里调用它们的测试是通过的**：lcov 导出里
  `coords::line_starts`、`coords::byte_to_utf16_pos`、`coords::utf16_pos_to_byte`、
  `ClientHandle::{hover,completion,request,notify,...}`、`actor::{run,compile_once,spawn}` 的
  `FNDA` 都是 0；而 `make gate` 的测试段 `coords::tests::ascii_positions ... ok`、
  `client::tests::requests_time_out_when_the_server_does_not_reply ... ok`。
- **tw-app 的 instrumented 二进制没有重建**：`target/llvm-cov-target/debug/{typst-writer,text-probe,image-probe}`
  与 `build/tw-app/*/out/{tw_app,ui_render}-*` 的 mtime 都是 `12-26 02:04`（合并之前），
  同一次运行里 library 的测试二进制是 `03:11:58` 新建的；coverage 段的 `Compiling` 只有
  `tw-typst-engine / tw-lsp / tw-text / tw-symbols / tw-markup`，没有 `tw-app`。
- **过期的二进制被交给报表**：`cargo llvm-cov -vv` 打印的命令为
  `llvm-cov report -instr-profile=.../typst-writer.profdata -object target/llvm-cov-target/debug/build/tw-app/244a2a97e51ae2da/out/text_probe -object .../tw-app/288d339a1581ba21/out/tw_app-... -object .../tw-app/4c5705247dd04642/out/image-probe -object .../tw-app/958a5d07dbc0289f/out/typst_writer-... ...`。
- **对照**：直接运行 `tw_text-<hash>` 测试二进制（`LLVM_PROFILE_FILE=/tmp/x-%p.profraw`，
  43 项全过），只拿它的 profraw 与它自己做 `llvm-cov report`：`coords.rs` 444 行、漏 6 行、
  98.65%；函数计数 `line_starts` 15657、`byte_to_utf16_pos` 29045。差异只能来自报表里多出来的
  旧 mapping。
- **修复后的数字**（同一提交，`cargo llvm-cov --workspace --ignore-filename-regex 'crates/tw-app/' --fail-under-lines 85 --summary-only`）：
  `Compiling tw-app` 出现，tw-app 的测试照常运行，`TOTAL  Lines 5505  Missed 174  96.84%`
  （Regions 97.10%），退出码 0；`coords.rs` 回到 444 行 / 98.65%，`client.rs` 96.14%，
  `outline.rs` 100%。
- **CI 同样暴露**：`.github/workflows/ci.yml` 的 coverage job 用 `Swatinem/rust-cache`
  缓存 `target` 后执行 `scripts/coverage.sh`，缓存恢复后 library 一变就会落到同样的情形。

## 根因

`--exclude tw-app` 让 cargo 不构建 tw-app，但 cargo-llvm-cov 仍把 `target/llvm-cov-target`
下的全部 workspace 二进制作为 `-object` 交给 `llvm-cov report`。tw-app 的二进制里静态链接着
构建当时各 library crate 的 coverage mapping；library 源码变更后这些二进制不重建，报表把
新旧两套 mapping 求并集，旧 mapping 的行全是 0。

## 疑似模块

构建与脚本（覆盖率门禁）
