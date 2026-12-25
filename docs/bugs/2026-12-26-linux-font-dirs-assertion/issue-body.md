### 现象

`crates/tw-typst-engine/tests/engine_tests.rs:596-599` 的 `public_types_are_nameable` 在 `#[cfg(not(target_os = "macos"))]` 分支断言 `config.font_dirs.is_empty()`。而 `crates/tw-typst-engine/src/config.rs:74-76` 的 `font_dirs_for` 在非 macOS / Windows 平台无条件压入 `/usr/share/fonts` 与 `/usr/local/share/fonts`，所以该断言在 Linux 上恒为假。同一个 crate 的单元测试 `font_dirs_cover_macos_windows_and_linux_locations`（`config.rs:189`）恰恰断言 Linux 包含 `/usr/share/fonts`，两处测试互相矛盾。

### 复现步骤

1. 阅读 `engine_tests.rs:596-599` 与 `config.rs:74-76`。
2. 在 Linux 上运行 `cargo test -p tw-typst-engine --test engine_tests public_types_are_nameable`（当前门禁只在 macos-15 跑测试，所以未在 Linux 实跑）。

### 复现结论

已复现（复现方式：代码审读，两处逻辑互斥；未在 Linux 实跑）。

### 期望 vs 实际

- 期望：非 macOS 分支的断言与各平台默认目录一致（Linux 含 `/usr/share/fonts`；Windows 取决于 `WINDIR` / `LOCALAPPDATA`）。
- 实际：断言与实现矛盾，Linux 测试门禁一旦加入即失败。

### 环境

- 版本 / build：main @ 0a7366c
- 系统 / 设备：Linux（断言目标平台）
- 入口：CI / 本地测试

### 证据

- 见 docs/bugs/2026-12-26-linux-font-dirs-assertion/

### 疑似模块

构建与脚本（测试代码）

### 其他

- AGENTS.md 写明「Linux/Windows 的单元测试门禁待 GPUI 支持稳定后加入」，届时必踩。
- 来源：2026-12-26 全量代码 review。
