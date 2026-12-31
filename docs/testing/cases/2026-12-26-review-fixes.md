# 测试用例：全量 review 修复批次

- 对比范围：`6ef8948..HEAD`
- 生成时间：2026-12-26
- 关联 issue / PR：#57 #59 #61 #62 #63 #65 #66 #74 #80

## 改动清单

| 文件 | 变更 | 覆盖分组 | 说明 |
|---|---|---|---|
| `crates/tw-app/src/lib.rs` | 修改 | 外观主题 | 启动经 `theme::init` 装入暖色主题；动作注释更正 |
| `crates/tw-app/src/theme.rs` | 修改 | 外观主题 | 模块接入模块树；先换入暖色对再加载模式 |
| `crates/tw-app/src/settings.rs` | 修改 | 设置 | 逐字段容错加载，损坏文件留 `.bak` |
| `crates/tw-app/src/workspace/external_change.rs` | 修改 | 外部修改感知 | 每 2 秒轮询一次磁盘 |
| `crates/tw-app/src/workspace/cursor_history.rs` | 修改 | 光标历史 | 越界跳转不记录历史 |
| `crates/tw-app/src/bridge.rs` | 修改 | 诊断定位 | 新增钳制的字节范围到 LSP 范围换算 |
| `crates/tw-app/src/diagnostics_panel.rs` | 修改 | 诊断定位 | 点击行总是落到最近的有效位置 |
| `crates/tw-text/src/coords.rs` | 修改 | 诊断定位 | 新增钳制换算，严格版改写为等价形式 |
| `crates/tw-app/src/workspace.rs` | 修改 | 工作区 | 诊断行保留、位图转换移到后台、轮询装配 |
| `crates/tw-typst-engine/src/actor.rs` | 修改 | 编译落地 | 事件队列满时淘汰最旧事件 |
| `crates/tw-app/src/export.rs` | 修改 | 无行为改动 | 只改注释 |
| `crates/tw-app/src/templates.rs` | 修改 | 无行为改动 | 只改注释 |
| `crates/tw-lsp/src/client.rs` | 修改 | 无行为改动 | 只改注释 |
| `crates/tw-markup/src/format.rs` | 修改 | 无行为改动 | 只改注释 |
| `crates/tw-markup/src/outline.rs` | 修改 | 无行为改动 | 只改注释 |
| `crates/tw-app/src/providers.rs` | 修改 | 无行为改动 | 只收紧测试断言 |
| `crates/tw-text/src/stats.rs` | 修改 | 无行为改动 | 只收紧测试断言 |
| `crates/tw-typst-engine/src/config.rs` | 修改 | 无行为改动 | 只收紧测试断言 |
| `crates/tw-text/src/lib.rs` | 修改 | 无行为改动 | 导出新增的换算函数 |
| `crates/tw-typst-engine/src/lib.rs` | 修改 | 无行为改动 | 把事件通道接收端交给引擎线程 |

## 用例

### CASE-01 启动与切换外观都绘制暖色主题

- 覆盖：`crates/tw-app/src/lib.rs`（启动外观）、`crates/tw-app/src/theme.rs`
- 前置条件：调试构建已就绪（`make build`）。用临时数据目录启动，避免动到真实设置：每条命令前加 `TW_APP_DATA_DIR=/tmp/tw-theme-check`（目录不存在会自动创建）。
- 步骤：
  1. 执行 `TW_THEME=dark TW_APP_DATA_DIR=/tmp/tw-theme-check make run`，等主窗口出现。
  2. 退出应用，执行 `TW_THEME=light TW_APP_DATA_DIR=/tmp/tw-theme-check make run`。
  3. 退出应用，不带 `TW_THEME` 启动，在菜单「视图 → 外观」里依次选「深色」「浅色」。
  4. 上一步停在「深色」时退出，再次不带 `TW_THEME` 启动。
  5. 退出应用，执行 `TW_THEME=sepia TW_APP_DATA_DIR=/tmp/tw-theme-check make run`。
- 预期：
  1. 整窗是暖夜配色：背景为琥珀炭色（接近 `#262220`），不是纯黑；工具栏、侧栏、状态栏同一色系，没有冷灰色或纯黑的残留区域。
  2. 整窗是暖昼配色：背景为奶油纸色（接近 `#faf6ea`），不是纯白。
  3. 每选一次，整窗立即重绘为对应的暖色配色。
  4. 启动即为暖夜配色（上一步的选择被恢复）。
  5. 应用正常启动，外观跟随系统（系统为深色时是暖夜），不报错。
- 自动化：`theme::tests::startup_applies_the_launch_appearance_in_the_pair`（四种启动组合，全新主题层上背景即暖色）、`theme::tests::warm_pair_projects_warm_backgrounds_for_both_modes`、`theme::tests::apply_repaints_the_current_mode_in_the_pair`、`ui_render::workspace`（菜单切换后断言全局主题背景）。真机截图未取得：2026-12-26 复核时屏幕处于锁定状态，`screencapture` 只能得到全黑画面。

### CASE-02 越界的诊断位置不再让诊断消失

- 覆盖：`crates/tw-app/src/bridge.rs`、`crates/tw-app/src/diagnostics_panel.rs`、`crates/tw-text/src/coords.rs`、`crates/tw-app/src/workspace.rs`（诊断行的生成）
- 前置条件：打开一个已保存的 `.typ` 文档，实时预览开启；打开诊断面板（「视图 → 诊断」）。
- 步骤：
  1. 在正文中输入 `#foo`，等编译落地。
  2. 在该错误行之前粘贴 20 行文字，观察诊断面板与波浪线直到新一轮编译落地。
  3. 点击诊断面板里的任意一行。
- 预期：
  1. 编辑器出现波浪线；面板出现该条诊断，右侧显示「行 N」。
  2. 旧条目在刷新前不会消失，行号指向最近的有效位置；刷新后被新位置的条目替换。
  3. 光标总是落到某个位置（最近的有效位置），不存在点击后毫无反应。
- 自动化：`coords::tests::clamped_position_resolves_to_the_nearest_real_place`、`clamped_position_always_names_a_real_place`（属性测试）、`strict_position_is_the_clamped_one_that_leads_back`（属性测试）、`bridge::tests::clamped_lsp_range_pulls_a_stale_range_onto_the_text`、`workspace::tests::engine_rows_keep_diagnostics_without_a_usable_span`（把丢弃逻辑注入回去即红：行数 2 对 3）、`cross_file_rows_stay_as_file_pointers_when_the_file_is_unreadable`。

### CASE-03 无效跳转不改写光标历史

- 覆盖：`crates/tw-app/src/workspace/cursor_history.rs`
- 前置条件：打开一个含两个以上标题的文档（任意多级标题即可）。
- 步骤：
  1. 打开「大纲」，点击第二个标题。
  2. 按 Cmd+[（Windows / Linux 为 Ctrl+[）。
  3. 按 Cmd+]（Windows / Linux 为 Ctrl+]）。
- 预期：
  1. 光标落到该标题行。
  2. 光标回到跳转前的位置。
  3. 光标回到标题行。
- 自动化：`ui_render::panels::out_of_range_jump_leaves_the_cursor_history_untouched`（越界跳转后后退直接回到出发行、前进栈不被清空；旧代码上红：后退落回第 2 行而不是第 0 行）。越界跳转本身需要预览点击映射到已被删除的位置，手工不易稳定触发，以该自动化用例为准。

### CASE-04 损坏的设置文件只丢损坏的字段并留下备份

- 覆盖：`crates/tw-app/src/settings.rs`
- 前置条件：应用已退出。设置文件在数据目录下：macOS 为 `~/Library/Application Support/typst-writer/settings.json`，若启动时设置了 `TW_APP_DATA_DIR` 则在该目录。用文本编辑器可直接修改。
- 步骤：
  1. 正常启动一次，在「视图 → 外观」里选「深色」，退出；把 `settings.json` 里 `"zoom"` 的值改成字符串 `"1.5"`，其余不动。
  2. 启动应用。
  3. 切换一次「行号」后退出，用文本编辑器查看数据目录。
  4. 把 `settings.json` 的全部内容替换为 `{ not json`，启动应用。
  5. 退出应用，删除 `settings.json.bak`，再正常启动并退出一次。
- 预期：
  1. 文件里只有 `zoom` 一行被改动。
  2. 外观仍为深色，其余设置与退出前一致；缩放回到默认的 100%；同目录出现 `settings.json.bak`。
  3. `settings.json` 已被重写为合法 JSON，`zoom` 是数字 `1`；`settings.json.bak` 还在，内容是第 1 步改坏的那份。
  4. 应用以默认设置正常启动；`settings.json.bak` 的内容为 `{ not json`。
  5. 数据目录里不再有 `settings.json.bak`。
- 自动化：`settings::tests::a_damaged_field_falls_back_to_its_default_and_keeps_the_rest`、`unreadable_file_gives_defaults_and_is_kept_as_backup`、`unknown_fields_load_without_a_backup`、`every_field_of_the_file_reads_on_its_own`（把「静默吞掉损坏」注入回去即红）。

### CASE-05 关闭实时预览后外部修改仍被感知

- 覆盖：`crates/tw-app/src/workspace/external_change.rs`、`crates/tw-app/src/workspace.rs`（轮询的装配与编译落地时的即时比对）
- 前置条件：打开一个已保存的 `.typ` 文档，实时预览处于开启状态。
- 步骤：
  1. 在「视图」里关闭「实时预览」。
  2. 用别的编辑器修改这个文件并保存。
  3. 回到应用，不做任何输入，等 2 到 3 秒。
  4. 点击提示条上的「重新加载」。
  5. 重新打开「实时预览」，在编辑器里输入一个字符；随后再用别的编辑器改写文件并保存。
- 预期：
  1. 状态栏显示实时预览已关闭。
  2. 磁盘上的文件内容已变。
  3. 出现「文件已在磁盘上修改」提示，带「重新加载」按钮；预览画面没有变化（期间没有发生编译）。
  4. 编辑器显示磁盘上的新内容，提示消失。
  5. 提示在编译落地时立刻出现（不超过一次编译的延迟）。
- 自动化：`ui_render::files::external_change_is_noticed_without_any_compile`（去掉轮询后红：提示不出现；并断言编译版本号未变），以及既有的三项外部修改用例。

### CASE-06 多页文档连续输入时界面不卡、预览收敛到最新

- 覆盖：`crates/tw-typst-engine/src/actor.rs`、`crates/tw-app/src/workspace.rs`（位图转换移到后台）
- 前置条件：打开一个 10 页以上的文档，例如 `crates/tw-typst-engine/tests/testdata/nudt-paper/thesis.typ`（需要本机有 typst 包缓存才能完整编译），或任意自备的长文档。
- 步骤：
  1. 按住一个字符键连续输入 5 秒后松开，观察输入过程中的界面。
  2. 松开后等 1 秒，滚动预览到底部。
- 预期：
  1. 输入期间界面持续响应：光标闪烁、滚动与菜单不冻结。
  2. 预览显示的是最终内容对应的页面，没有停在更早的一轮输出上，也没有空白页。
- 自动化：`actor::tests::a_full_queue_drops_its_oldest_event_for_the_newest`、`actor::tests::publishing_without_a_consumer_is_harmless`。「位图转换在后台执行」无法在 headless 下断言：测试调度器把前台与后台任务放在同一线程上，线程归属不可观测；现有 headless UI 用例证明落地行为不变。

## 未覆盖 / 说明

- `crates/tw-app/src/export.rs`、`crates/tw-app/src/templates.rs`、`crates/tw-lsp/src/client.rs`、`crates/tw-markup/src/format.rs`、`crates/tw-markup/src/outline.rs`：只改注释与文档，没有行为变化。
- `crates/tw-app/src/providers.rs`、`crates/tw-text/src/stats.rs`、`crates/tw-typst-engine/src/config.rs`：只收紧测试断言，没有行为变化；每条收紧都做过故障注入确认会红。
- `crates/tw-text/src/lib.rs`、`crates/tw-typst-engine/src/lib.rs`：导出与装配改动，没有独立的用户可见行为，由上面的用例间接覆盖。
- 覆盖率门禁的调用方式修正（`scripts/coverage.sh`、`AGENTS.md`，issue #80）不在本清单的源码范围内：验证方式是 `make coverage` 的 TOTAL 行覆盖率回到 96.8%（修正前同一份代码报 85.4%）。
