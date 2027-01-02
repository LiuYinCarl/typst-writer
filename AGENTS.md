# AGENTS.md

AI 代理与贡献者的开发说明。事实与命令以本文件为准。

## 项目概览（五项决策）

1. **语言与最低版本**：Rust，edition 2024，MSRV 1.92（由 typst 0.15 决定；本地工具链 1.100）。
2. **依赖管理器**：cargo（workspace，`crates/*` 多 crate 布局）。
3. **许可证**：Apache-2.0（默认选择，如需闭源商用可改，修改时同步 Cargo.toml `license` 字段）。
4. **CI 平台与目标平台**：GitHub Actions。门禁（lint/test/coverage）在 `macos-15`
   上执行（macOS 是 GPUI 一级平台，也是本项目首发平台）；`cargo-deny` 与平台无关，
   固定跑在 `ubuntu-24.04`（也是为了少占一个常被饥饿的 macOS runner，见 #81）。
   Release 流水线额外在 `ubuntu-24.04` 与 `windows-latest` 上构建，产出三平台二进制
   （见「发布纪律」）。Linux/Windows 的单元测试门禁待 GPUI 支持稳定后加入，
   当前由发布构建覆盖编译正确性。
5. **发布渠道**：GitHub Releases（公开仓库 LiuYinCarl/typst-writer），见下方「发布纪律」。

## 目录结构

```
crates/
  tw-text/          文本底座：字节/UTF-16/行列坐标换算（LSP 位置换算单点真理）、文档统计、原子写
  tw-markup/        纯逻辑：格式化/插入/大纲等 Typst 标记变换，无 GPUI
  tw-typst-engine/  进程内 typst：World 实现、专用线程编译、页面位图渲染、双向跳转、PDF 导出
  tw-lsp/           tinymist LSP 客户端：JSON-RPC over stdio、诊断/补全/hover/格式化、UTF-16 位置换算
  tw-symbols/       符号面板数据：codex 符号枚举、分类、模糊搜索、收藏/最近使用
  tw-app/           GPUI 应用壳（bin: typst-writer）：分栏布局、预览面板、符号面板、诊断列表
                    （examples/ 下的 image-probe、text-probe 为手动构建的调试探针）
```

## 常用命令

日常一律走 Makefile（`make help` 看全部）；底层等价命令如下。

```sh
make build                         # 编译 debug 版（= cargo build --workspace）
make run ARGS=path/to/doc.typ      # 启动应用并打开文档
make check                         # 快速类型检查
make test                          # 全部测试（= cargo test --workspace）
make clippy                        # lint 门禁（-D warnings）
make fmt-check                     # 格式门禁
make coverage                      # 覆盖率门禁（library crates，阈值 85）
make gate                          # 完整门禁链（fmt-check + clippy + test + coverage + deps-deny，需 cargo-deny）
make deps-dup                      # 盘点依赖图多版本 crate + 关键锁定不变量
make deps-deny                     # cargo-deny 依赖政策（许可证/公告/来源，见 deny.toml）
make deps-update                   # cargo update 后自动复跑 deps-dup + gate
make bench                         # 性能测试套件（release，预算门禁；ARGS 可传 --full/--json/--baseline）
make perf-full                     # 性能测试套件全量（含 1MB 大文档压力场景）
make smoke SECONDS=10              # 构建 + 冒烟启动（scripts/smoke.sh）
scripts/coverage.sh 90             # 临时提高覆盖率阈值
```

## 覆盖率口径

- 门禁对象：`--workspace` 的全部 library crate（`scripts/coverage.sh` 以
  `--ignore-filename-regex` 把 tw-app 的源码排除在报表之外；不能用 `--exclude`，
  否则 tw-app 不重建，其过期二进制会把 library 的旧 coverage mapping 带进报表）。
- `tw-app`（GPUI UI 壳）的源码不计入报表：其代码绑定窗口/GPU 状态，无法在单元测试环境
  执行；可抽出的纯逻辑应放到对应 library crate 中接受测试（settings、导出文件名、
  bridge 换算等仍在 tw-app 的纯逻辑，随架构类重构逐步迁入库 crate）。它的测试照常
  构建并运行，所以其对 library crate 的覆盖也计入。agent CLI 的参数解析、无头编译等
  纯逻辑由单元测试和 `tests/ui_render/agent.rs` 覆盖，但它们位于 tw-app，**不计入**
  覆盖率百分比；过滤正则同时匹配 `/` 与 `\`（Windows 路径），不会漏掉 tw-app。
- 门禁只对行覆盖设阈值。cargo-llvm-cov 的分支覆盖需要 nightly 编译器，
  因此门禁保持 stable；分支数据走独立观察脚本 `scripts/coverage-branches.sh`
  （`+nightly`，不设阈值、不进 CI），积累几轮数字后再决定是否加
  `--fail-under-branches` 门禁。
- 工具：cargo-llvm-cov；阈值写死在 `scripts/coverage.sh`（默认 85，按实测留余量上调）。

## 版本锁定纪律（重要）

- typst 全家桶（typst / typst-assets / typst-ide / typst-layout / typst-pdf / typst-render）使用 `=0.15.1`
  精确锁定（typst-layout 只被 tw-typst-engine 直接依赖，在它自己的 Cargo.toml 里锁定同一版本），
  升级时必须整体同步升级并跑全量测试（上游 minor 含破坏性变更）。
- gpui 升级必须与 gpui_platform 系 crate 成对进行；gpui-component 1.0.0 官方依赖
  `gpui =0.3.0`，升级 gpui 前先确认 gpui-component 是否已跟进。
- tinymist 通过 release.yml 的 `TINYMIST_VERSION` 锁定随包版本（当前 `v0.15.14`，
  与 typst 0.15 同代）；升级时核对该锁与 typst 版本的配套关系并跑全量测试。

## Agent CLI（AI 原生命令行）

- 形态：`typst-writer agent <命令> [参数]` 驱动运行中的实例（loopback TCP + 随机
  token，端点文件在 `app_data_dir/agent-endpoint.json`，由 `TW_APP_DATA_DIR` 隔离）；
  `agent compile <in.typ> [--out out.pdf] [--png-dir dir]` 无头执行；`agent help` 与
  `docs/agent-commands.md` 是命令参考（后者由 `make agent-docs` 从注册表生成）。
  参数在注册表里显式标注类型：只有数字型参数解析为 `u64`（非法值直接报错），其余
  一律保持字符串（`--text 123`、`--hex 123456`、`--to 123` 不会被“长得像数字”强转）；
  带值参数支持 `--flag value` 与 `--flag=value`，值以 `--` 开头时必须用后者。
- **异步与限制**：`export-pdf` / `export-png` 返回异步结果，写盘完成后才送达真实
  `ok`/错误；命令在 modal 对话框打开时一律拒绝（只读命令除外）。插入表格的行列数
  限制为 1..=20（与表格对话框一致）；协议单行请求上限 1 MiB，超限客户端提前报错、
  服务端返回明确 JSON 错误。服务端每连接独立线程（上限 64 并发），回复超时 630 秒，
  客户端读超时 660 秒（客户端 >= 服务端）。
- **端点与 token**：端点文件原子写入；Unix 权限收紧为 0600；token 在 Unix 取
  `/dev/urandom`、Windows 取 `BCryptGenRandom`（CSPRNG，直接 FFI，不新增 crate）。
  关闭/删除端点时校验 token 与 pid，只删除属于本实例的文件；客户端连接失败不会盲删
  端点文件，多实例时以最后发布的端点为准。
- 三层命令与 GUI 同一条分发路径：通用动作经 gpui 动作注册表按名分发（与按键/菜单
  点击相同）；参数化命令调用对话框确认后走的同一批下游方法；读取命令（status /
  diagnostics / outline / …）返回 JSON。`OpenRecent`（no_json）等对话框开启器一律由
  参数化命令替代，通用分发会拒绝并提示替代命令。
- **一致性纪律（机器门禁）**：`tests/ui_render/agent.rs` 两条 gate——(1) parity：人类
  可达动作必须可按名构造或有替代命令，替代指向已删除动作也红；(2) 文档快照：注册表
  变化后 `docs/agent-commands.md` 不同步即红。新增菜单动作后跑 `make agent-docs`；
  新增「打开 OS 对话框」类动作必须同时在 `agent::COMMANDS` 登记参数化命令与
  `replaces`，否则该对话框无法被 AI 驱动（评审项）。
  parity 的跨命名空间动作集合由 `app_menus` + `key_bindings` 的实际引用派生（不再
  靠手工白名单维护），另有一条测试断言派生集合等于预期的跨命名空间动作白名单。

## 领域约束

- tinymist 以外部子进程（`tinymist lsp`，stdio JSON-RPC）接入，位置编码硬编码 UTF-16；
  所有 LSP 位置 ↔ 编辑器字节偏移的换算必须经过 tw-text 的坐标工具，禁止散落手写换算。
- tinymist 二进制随发布产物附带：release 工作流按 `TINYMIST_VERSION` 下载并嵌入
  （macOS 在 `.app/Contents/MacOS`，Linux/Windows 与主程序同目录）；运行时经
  `tw_lsp::ServerCommand::from_environment` 优先取可执行文件同目录副本，PATH 仅作开发兜底。
- 子进程纪律：Windows release 的 `typst-writer.exe` 是 console 子系统进程，以便
  `typst-writer agent …` 在交互 cmd/PowerShell 中可见输出、被正确等待并返回退出码；
  非 agent 启动时会以 `TW_GUI_CHILD=1` 重新拉起一个 detached、无控制台的自身副本并
  立即退出。这个 GUI 子进程没有控制台，Windows 上 spawn 任何控制台程序（tinymist
  即是）都必须带 `CREATE_NO_WINDOW`（见 `tw_lsp::transport::server_command`），否则
  每次启动与每次重连都会在桌面弹出一个终端窗口；新增 spawn 点沿用该函数或同样处理。
  Release 构建在 Windows 上运行 `scripts/windows-agent-smoke.cmd` 验证 cmd 等待/退出码。
- typst 编译必须运行在专用线程（comemo 记忆化是 thread-local 的），禁止在多线程间共享
  同一 World 实例并发编译。
- 预览渲染管线：typst compile -> typst-render(Pixmap RGBA) -> GPUI RenderImage，页级缓存。
- 数学符号插入优先直接插入 Unicode 字符（typst 数学模式原生支持），名称形式作为备选。
- 图标资源：应用不启用 gpui-kit-assets 的 `bundled` 特性（会拖入 HTTP 客户端），
  `crates/tw-app/src/assets.rs` 自带图标表，缺了只会静默空白（窗口按钮、spinner 都出过
  这种事）。门禁是 `every_icon_the_component_library_requests_is_bundled`：测试运行时用
  `cargo metadata` 定位已编译的 gpui-component 源码，扫出其请求的全部 `IconName`，逐个
  断言已打包——升级 gpui-component 后若它改了图标名或新增控件，门禁自动变红。注意 GPUI
  的测试 App 用自己的空资源源，UI 测试不经过应用的 `Assets`，别指望靠渲染测试发现缺图标。

## 发布纪律（重要）

- **每次代码修改合入 `main` 后必须产出 release**：`.github/workflows/release.yml`
  在 push 到 `main` 时自动执行门禁（fmt / clippy / test + cargo-deny）→ 三平台矩阵构建 →
  打包并发布 prerelease（tag `v<版本>-r<run 编号>`）。不手动绕过；
  这是本仓库的既定规则，新增贡献者与代理必须遵守。
  覆盖率门禁只在 CI 执行（每轮发布不再多跑一次插桩全量测试）。
- **三平台产物**：macOS Apple Silicon（`Typst-writer.app`，ad-hoc 签名）、
  Linux x86_64（tar.gz，X11/Wayland 双后端）、Windows x86_64（zip）。
  Linux 构建需要 `pkg-config libwayland-dev libxkbcommon-dev
  libfreetype6-dev libfontconfig-dev`；Windows 直接 MSVC 构建。
- 稳定版发布：手动 push 纯 semver tag（`v0.1.0` 形式，无 `-r` 后缀），
  同一工作流以非 prerelease 发布；只有严格匹配 `^v[0-9]+\.[0-9]+\.[0-9]+$` 的 tag
  才关闭 prerelease，其他 `v*` tag（如 `v0.2.0-rc.1`）仍按 prerelease 发布。
- 构建未经公证；各平台安装说明模板在 `.github/release-body.md`。
- CI（`.github/workflows/ci.yml`）与 Release 是两条独立流水线；
  Release 自带门禁，不依赖 CI 结果。
- **runner 饥饿自愈**：GitHub 托管 macOS runner 紧张时，release 的门禁 / macOS
  构建 job 可能排队约 15 分钟后被平台取消（特征：job 零 step、无 runner 名）。
  `.github/workflows/release-retry.yml` 每 30 分钟检查 main HEAD 的 Release 运行，
  对「全部失败 job 均为零 step」的运行自动 `gh run rerun --failed`，单次运行最多
  重试到第 3 次尝试；出现真实 step 失败不自动重跑，留人工处理。

## 代码与提交约定

- 源码与注释不使用 emoji / 装饰性 unicode 符号；注释不引用 issue 编号。
- 提交信息遵循 Conventional Commits（`feat:` / `fix:` / `docs:` / `chore:` ...）。
- 合并前门禁全绿：fmt / clippy / test / coverage / cargo-deny（`make gate`）。
- 多代理并行开发时按 crate 目录划分所有权，不跨目录改动；workspace 级文件
  （根 Cargo.toml、CI、scripts）由主会话统一维护。

# <!-- bug-workflow: BEGIN -->
## Bug 流程

用户报告 bug 后按 docs/bug-workflow.md 走：先确认复现；

证据入 docs/bugs/（布局见该目录 README.md）；gh issue 立案；

修复后评论根因与验证结果再关闭。
