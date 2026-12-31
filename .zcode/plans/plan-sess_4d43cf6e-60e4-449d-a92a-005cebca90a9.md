# tinymist 随包附带（bundled）改造计划

## Context

当前 tinymist 是用户机器上的外部可选依赖：`tw-lsp` 默认 `program = "tinymist"` 靠 PATH 查找，找不到时静默降级（状态栏显示「tinymist 未连接，仅本地检查」）。这导致 #54（Windows 真机不弹补全）——开发机有 tinymist、用户机器没有。用户决定改为**随包附带**：三平台发布产物内嵌 tinymist 二进制，应用启动时优先使用随包副本，不再要求用户安装。

事实基础（已探明）：
- tw-lsp 的 `ServerCommand`（client.rs:24-39）是唯一定义点，tw-app 在 `workspace/lsp.rs:8-23` 用 `ClientConfig::default()` 全盘继承。
- release.yml 三平台打包全部内联（macOS .app 手工组装 + `codesign --force -s -`；Linux tar.gz；Windows PowerShell zip），无外部下载先例。
- tinymist v0.15.14（与仓库 typst =0.15.1 同代）发布裸二进制：`tinymist-darwin-arm64` / `tinymist-linux-x64` / `tinymist-win32-x64.exe`，且有 `sha256.sum` 供校验。

## 改动一：运行时解析（tw-lsp + tw-app）

**`crates/tw-lsp/src/client.rs`** — 新增：
- `pub fn bundled_server_binary_name() -> &'static str`：Windows 返回 `tinymist.exe`，其余 `tinymist`。
- `pub fn bundled_server_path() -> Option<PathBuf>`：`current_exe()` 同目录下找上述文件名（`is_file()` 确认）。内部拆出可测的纯函数 `bundled_server_path_in(dir: &Path)`。
- `impl ServerCommand { pub fn from_environment() -> Self }`：随包二进制存在 → `program` 用其绝对路径；不存在 → `Self::default()`（裸 `tinymist` 走 PATH，仅开发构建会走到这一支，保证 `make run` 与测试不破坏）。
- 单元测试：`bundled_server_path_in` 对存在文件/目录/缺失三种情形的行为；`from_environment` 在测试环境（无随包副本）回退到默认。

**`crates/tw-app/src/workspace/lsp.rs`** — `spawn_lsp` 改为显式：
```rust
let server_command = tw_lsp::ServerCommand::from_environment();
log::info!("tw-app: language server: {}", server_command.program);
let config = tw_lsp::ClientConfig { server_command, stderr, ..tw_lsp::ClientConfig::default() };
```

定位规则天然覆盖三平台产物布局：macOS `.app/Contents/MacOS/`、Linux/Windows 与主程序同目录。

## 改动二：release.yml 打包嵌入

**`.github/workflows/release.yml`**：
1. workflow 级 `env: TINYMIST_VERSION: v0.15.14`（版本锁定，升级需整体跑全量测试）。
2. 矩阵每项加 `tinymist_asset`：darwin → `tinymist-darwin-arm64`；linux → `tinymist-linux-x64`；windows → `tinymist-win32-x64.exe`。
3. build job 新增「download bundled tinymist」步骤（打包之前）：curl 从 `releases/download/${TINYMIST_VERSION}/` 下载到 `.tinymist/`，下载 `sha256.sum` 校验（macOS 用 `shasum -a 256 -c`，Linux/Windows bash 用 `sha256sum -c`，按 `command -v` 分支），`chmod +x`。
4. 三个打包分支各加一行拷贝并统一命名：
   - macOS：拷为 `Contents/MacOS/tinymist`；签名顺序改为先 `codesign --force -s -` 该二进制、再签 .app（嵌套二进制需先签内层）。
   - Linux：拷为包目录下 `tinymist`。
   - Windows：拷为包目录下 `tinymist.exe`。

## 改动三：文档同步

- **`README.md`**（73-74 行「可选：把 tinymist 放入 PATH」段）：改为「语言智能内置 tinymist，开箱即用」；第 7/32 行功能描述相应微调。
- **`.github/release-body.md`**（33-35 行）：同样改为内置说明，删除各平台自装指引。
- **`AGENTS.md`**：领域约束补「tinymist 二进制随发布产物附带，运行时优先取可执行文件同目录副本，PATH 仅作开发兜底」；版本锁定纪律补 tinymist `TINYMIST_VERSION` 锁定条目。

## 验证

1. `make gate`（fmt/clippy/test/coverage，新代码有单测覆盖）。
2. 补全端到端回归（`tw-app/tests/ui_render/completions.rs`，开发机经 PATH 兜底仍应通过）确认运行时改动无回归。
3. 手动：把 `$(which tinymist)` 拷到 `target/debug/` 旁，`make run` 确认状态栏「tinymist 已连接」；删除副本后走 PATH 兜底同样已连接。
4. 合入 main 后按发布纪律自动产出 release：下载三平台产物确认内含 tinymist 二进制，macOS .app 能启动且补全可用（这条是 CI 侧改动的最终验证）。
