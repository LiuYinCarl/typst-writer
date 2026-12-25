### 现象

全量 review 时在本机执行 `cargo test --workspace`，首轮 `tw-typst-engine` 的 `tests/real_documents.rs` 有 2 例失败：`physics_equation_sheet_compiles_with_packages` 与 `differential_equations_notes_compiles_with_local_template`。panic 位置 `real_documents.rs:21:29`，即 `source_of` 里 `std::fs::read_to_string` 读取测试数据文件失败，不是编译错误。随后单线程重跑 3/3 通过，其后 8 次定向重跑与一次覆盖率全量运行也都通过，未能复现。失败时的 IO 错误文本（`failed to read …: {e}`）被当时的输出过滤器丢弃，根因不明。

### 复现步骤

1. 冷构建后执行 `cargo test --workspace`。
2. 观察 `real_documents` 是否在 `source_of` 处 panic。

### 复现结论

偶现（出现条件：本机 10 次全量 / 定向运行中出现 1 次，且是冷构建后的首轮；之后未再复现）。

### 期望 vs 实际

- 期望：测试数据读取稳定；偶发失败时保留完整错误信息以便定位。
- 实际：一次本地读取失败让门禁变红，而错误文本没有留存。

### 环境

- 版本 / build：main @ 0a7366c，debug 构建
- 系统 / 设备：macOS 27.2.0 arm64
- 入口：本地 `cargo test --workspace`

### 证据

- 见 docs/bugs/2026-12-26-real-documents-flaky-read/

### 疑似模块

构建与脚本（测试代码）

### 其他

- 若再次出现，请保留完整的 panic 行（含 IO 错误种类），再判断是文件系统瞬时错误还是测试并发问题。
- 来源：2026-12-26 全量代码 review。
