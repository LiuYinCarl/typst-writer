# 测试用例：全量 review 修复批次二

- 对比范围：`f3e05ae..52bb0d6`（三个认领分支的合并）
- 生成时间：2026-12-26
- 关联 issue / PR：#58 #64 #67 #76

## 改动清单

| 文件 | 变更 | 覆盖分组 | 说明 |
|---|---|---|---|
| `crates/tw-app/src/workspace/lsp.rs` | 修改 | 语言服务器可见性 | 启动移出 UI 线程；失败可见；有界自动重连 |
| `crates/tw-app/src/providers.rs` | 修改 | 语言服务器可见性 | `LspStatus` 三态；无图例不装语义高亮 |
| `crates/tw-app/src/status_bar.rs` | 修改 | 语言服务器可见性 | 状态栏三态文案 |
| `crates/tw-app/src/workspace.rs` | 修改 | 语言服务器可见性 | 新状态字段与关停入口 |
| `crates/tw-app/src/semantic_tokens.rs` | 修改 | 语义高亮 | 图例按名映射，修饰符位序取自服务端 |
| `crates/tw-lsp/src/types.rs` | 修改 | 语义高亮 | `SemanticTokenLegend` 同时读取类型与修饰符 |
| `crates/tw-markup/src/insert.rs` | 修改 | 图片冲突 | 冲突三态判定与编号重命名落盘 |
| `crates/tw-app/src/workspace/export.rs` | 修改 | 导出覆盖 | PNG 写盘前查同名并询问 |
| `crates/tw-lsp/src/client.rs` | 修改 | 无行为改动 | 只改测试（#76） |
| `crates/tw-text/src/words.rs` | 修改 | 无行为改动 | 只删冗余测试（#76） |

## 用例

### CASE-01 语言服务器缺席时启动可见、窗口不卡

- 覆盖：`crates/tw-app/src/workspace/lsp.rs`、`crates/tw-app/src/status_bar.rs`
- 前置条件：调试构建已就绪（`make build`）。PATH 上没有 tinymist 的环境（或临时把
  PATH 里的 tinymist 改名）。用临时数据目录：每条命令前加
  `TW_APP_DATA_DIR=/tmp/tw-lsp-check`。
- 步骤：
  1. 启动应用并打开任意 `.typ` 文档，观察启动到首帧的时间与状态栏右端。
  2. 立即在编辑器里输入文字、滚动预览。
  3. 等待约 10 秒再看状态栏。
- 预期：
  1. 窗口立即出现且可操作，没有数秒的启动停顿；状态栏显示「tinymist 连接中」或
     （PATH 确实没有时）「tinymist 不可用：未找到 tinymist，补全与诊断不可用」。
  2. 输入与滚动全程流畅；编辑器的本地高亮与预览编译不受影响。
  3. 有 tinymist 的环境显示「tinymist 已连接」；没有的保持不可用文案。
- 自动化：`ui_render::lsp::startup_does_not_block_and_becomes_ready`（构造返回即未
  就绪、随后自行就绪）；spawn 失败文案由 `LspStatus` 状态机覆盖。

### CASE-02 语言服务器退出后自动恢复

- 覆盖：`crates/tw-app/src/workspace/lsp.rs`（重连路径）
- 前置条件：PATH 上有 tinymist；应用已启动且状态栏显示「tinymist 已连接」。记下
  tinymist 进程号（`pgrep -f tinymist`）。
- 步骤：
  1. 在终端执行 `kill <pid>` 结束 tinymist 进程。
  2. 观察状态栏，等待最多约 10 秒。
  3. 在编辑器键入 `#figu` 触发补全。
- 预期：
  1. 状态栏短暂显示「tinymist 连接中（第 2 次尝试）」。
  2. 一到两秒内自动恢复为「tinymist 已连接」，无需重启应用。
  3. 补全菜单照常弹出（重连后 provider 已重新接线）。
- 自动化：`ui_render::lsp::server_exit_recovers_through_the_automatic_reconnect`
  （shutdown 握手触发退出，假时钟推进退避）。备注：重连三次用尽后的「已停止重试」
  文案无法在真机稳定制造（需要连续四次启动失败），由退避表单测覆盖。

### CASE-03 插入同名不同内容的图片会先询问

- 覆盖：`crates/tw-app/src/workspace.rs`（插入图片流程）、`crates/tw-markup/src/insert.rs`
- 前置条件：文档已保存，文档目录下 `assets/figure.png` 已存在且被引用；另准备一张
  内容不同、同名 `figure.png` 的图片。
- 步骤：
  1. 「插入 → 图片…」选中那张同名图片。
  2. 在询问弹窗里选「取消」，重做步骤 1 后选「重命名」。
  3. 再重做步骤 1，选「覆盖」。
- 预期：
  1. 弹出警告询问，标题「assets 中已有同名图片」，默认按钮是「重命名」，提示里
     写明将存为「figure-2.png」。
  2. 取消：原 `assets/figure.png` 内容不变，文档没有新增引用。重命名：出现
     `assets/figure-2.png`（内容为所选图片），文档插入 `#image("assets/figure-2.png", width: 80%)`，
     原 `figure.png` 原样保留。
  3. 覆盖：`assets/figure.png` 被所选图片替换，引用仍是原名。
- 自动化：`ui_render::files::image_insert_asks_before_overwriting_a_same_name_file`、
  `image_insert_conflict_can_rename_or_overwrite`（旧代码上三条全红：静默覆盖无询问）。

### CASE-04 重新插入同一张图不打扰

- 覆盖：`crates/tw-app/src/workspace.rs`（SameContent 分支）
- 前置条件：沿用 CASE-03 的文档，`assets/figure.png` 与某张图片内容一致。
- 步骤：
  1. 「插入 → 图片…」选中那张内容相同的图片。
  2. 观察是否出现询问弹窗，再看文档与 `assets/`。
- 预期：
  1. 没有询问弹窗，也没有文件重写。
  2. 文档直接插入 `#image("assets/figure.png", width: 80%)`，`assets/figure.png` 内容不变。
- 自动化：`ui_render::files::image_insert_does_not_ask_for_an_identical_or_fresh_name`。

### CASE-05 导出 PNG 到已有同名文件的目录会先问

- 覆盖：`crates/tw-app/src/workspace/export.rs`
- 前置条件：目标目录里已放一个与导出名相同的文件（内容任意，如文本）。
- 步骤：
  1. 「文件 → 导出 PNG」选择该目录。
  2. 在询问里选「取消」。
  3. 重新导出一次，选「覆盖」。
- 预期：
  1. 弹出询问，标题「目标目录已有同名 PNG」，提示点名将被覆盖的文件。
  2. 取消：旧文件原样保留，状态栏提示「已取消 PNG 导出」。
  3. 覆盖：旧文件被导出的 PNG 替换（以 PNG 签名开头）。
- 自动化：`ui_render::files::png_export_asks_before_replacing_existing_files`。
- 说明：全新目录的导出不询问，直接写入（既有用例
  `png_export_compiles_the_current_editor_when_live_preview_is_paused` 继续覆盖）。

### CASE-06 语义高亮观感

- 覆盖：`crates/tw-app/src/semantic_tokens.rs`、`crates/tw-app/src/providers.rs`（无图例不装 provider）、`crates/tw-lsp/src/types.rs`（图例读取）
- 前置条件：tinymist 已连接（状态栏「已连接」），打开一个含标题、粗体、斜体、
  数学与代码块的文档，暗色主题（`TW_THEME=dark` 可强制）。
- 步骤：
  1. 逐段目检标题、`*粗体*`、`_斜体_`、`$数学$`、代码块与注释的颜色与字重。
  2. 切到浅色主题再看一遍同一文档。
- 预期：
  1. 标题有色、粗体加粗、斜体倾斜，与升级前观感一致（映射按名进行，正常情况下
     与旧版逐项相同）；没有错位着色的片段。
  2. 浅色主题下同样成立。
- 自动化：`semantic_tokens::tests` 全套（打乱顺序的图例解析到同样的样式；空图例
  返回 None）、`providers::tests::install_providers_skips_semantic_tokens_without_server_legend`。
  真机截图待屏幕解锁后补。

## 未覆盖 / 说明

- `crates/tw-lsp/src/client.rs`、`crates/tw-text/src/words.rs`：只改测试（#76），
  没有行为变化；注入证据见测试评审记录。
- 状态栏「不可用」的三条文案只在对应状态下出现，headless 无法构造「四次启动
  失败」的场景，以 `LspStatus` 状态机与退避表的单元测试代替。
- `crates/tw-app/tests/ui_render/main.rs`、`files.rs` 的测试装配改动没有独立用户
  可见行为，由上面用例间接覆盖。
