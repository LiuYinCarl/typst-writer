### 现象

`scripts/coverage.sh` 用 `cargo llvm-cov --workspace --exclude tw-app` 出覆盖率。`--exclude` 让 cargo 不再构建 tw-app，但 cargo-llvm-cov 仍把 `target/llvm-cov-target` 里能找到的**全部** workspace 二进制（含 tw-app 的 `typst-writer` / `image-probe` / `text-probe` / `tw_app-*` / `ui_render-*`）作为 `-object` 交给 `llvm-cov report`。library crate 的源码一变，这些 tw-app 二进制不会重建，里面静态链接的是**改动前**各 library crate 的 coverage mapping；报表把新旧两套 mapping 求并集，旧 mapping 的行全是 0 计数。

结果：library 一改代码，覆盖率立刻大幅下降，且「未覆盖」的行号对不上当前源码（落在注释、空行、右花括号上）。只有碰巧 tw-app 的二进制与当前源码同龄时数字才是对的。

### 复现步骤

1. 在 `main` 上记下 `scripts/coverage.sh` 的 TOTAL 行覆盖率。
2. 改动任一 library crate 的源码并合并（不改 tw-app），例如给 `crates/tw-text/src/coords.rs` 增加函数。
3. 再跑 `scripts/coverage.sh`。

### 复现结论

已复现（2026-12-26 实测，见证据）。

### 期望 vs 实际

- 期望：覆盖率只统计当前源码的 mapping；tw-app 的源码不计入报表，但不能带着过期 mapping 参与统计。
- 实际：合并 8 个修复分支后同一份代码，`coverage.sh` 报 library 行覆盖率 85.40%（阈值 85，差一点就红）；改为 `--ignore-filename-regex 'crates/tw-app/'`（tw-app 照常构建、源码不计入报表）后是 96.84%。

### 环境

- 版本 / build：main @ 879fa62（合并 #57 #59 #61 #62 #63 #65 #66 #74 之后）
- 系统 / 设备：macOS 27.2（darwin 27.2.0 arm64）
- cargo-llvm-cov 0.9.4，rustc 1.100（build-dir 布局）
- 入口：`make coverage` / `make gate`

### 证据

- 见 docs/bugs/2026-12-26-coverage-stale-objects/

### 疑似模块

构建与脚本（覆盖率门禁）

### 其他

- 关联 #78（覆盖率口径）。阈值 85 是按真实水平留的余量；这个问题会让下一次改动之后门禁随机变红，或让真实的覆盖率下滑被误读为工具噪声。
- 来源：2026-12-26 修复批次合并后的门禁复核。
