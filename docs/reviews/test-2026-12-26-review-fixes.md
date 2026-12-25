# 测试评审：全量 review 修复批次（#57 #59 #61 #62 #63 #65 #66 #74 #80）

- 日期：2026-12-26
- 分支：main（9 个分支依次 `--no-ff` 合入，最后一批代码为 b82e526）
- 结论：pass（无 open P0/P1；两条备忘不阻塞）

## 自动化覆盖审核

每条修复都先证明回归测试在旧代码上会红，再合入。红过的证据列在最右一栏。

| 行为 | 测试 | 红过的证据 |
|---|---|---|
| 越界跳转不改写光标历史（#61） | `ui_render::panels::out_of_range_jump_leaves_the_cursor_history_untouched` | 临时还原 `cursor_history.rs`：后退落到第 2 行（期望 0），`left: 2 right: 0` |
| 暖色主题接入启动、`TW_THEME` 与菜单切换（#57） | `theme::tests::startup_applies_the_launch_appearance_in_the_pair`、`warm_pair_projects_warm_backgrounds_for_both_modes`、`apply_repaints_the_current_mode_in_the_pair`；`ui_render::workspace` 的背景断言 | 换回原顺序（先 `change` 再换入暖色对）：两个主题单测红，断言到的背景是纯黑 `l: 0.039` / 纯白 `l: 1.0`；去掉 `apply` 调用：启动单测红 |
| 非 macOS 的 `font_dirs` 断言（#59） | `engine_tests::public_types_are_nameable`、`config::tests::font_dirs_cover_macos_windows_and_linux_locations` | 故障注入：macOS 首目录改成相对路径红；去掉 `/usr/local/share/fonts` 红 |
| 弱断言收紧（#76） | `stats::tests::of_str_counts_bytes_chars_words_lines`、`providers::tests::path_to_uri_encodes`、`packages::package_from_cache_compiles` 与 `second_cache_root_is_searched`、`engine_tests::hello_world_compiles_to_one_page` | 7 次故障注入全部转红：词数 +1、URI 不做百分号编码、包文档渲染成空白页、`compile_ms` 按纳秒记 |
| 越界诊断位置钳到文本（#62） | `coords::tests` 4 项（含 2 项属性测试）、`bridge::tests::clamped_lsp_range_pulls_a_stale_range_onto_the_text`、`workspace::tests` 2 项 | 注入回丢弃逻辑：`engine_rows_keep_diagnostics_without_a_usable_span` 红，行数 `left: 2 right: 3`。严格版改写与旧实现做过差分属性测试（临时，未入库），逐输入等价 |
| 设置逐字段容错并留备份（#63） | `settings::tests` 4 项新增 + 既有 roundtrip（夹具改为每个字段都偏离默认值） | 注入「静默吞掉损坏」：2 项红 |
| 外部修改轮询（#65） | `ui_render::files::external_change_is_noticed_without_any_compile` | 去掉轮询装配：提示不出现 |
| 引擎队列满时淘汰最旧事件（#66） | `actor::tests::a_full_queue_drops_its_oldest_event_for_the_newest`、`publishing_without_a_consumer_is_harmless` | 容量 2 的队列连发 5 个事件，消费端依次拿到 3、4 |
| 位图转换移出 UI 线程（#66） | 无 | 见下方「无法自动化的部分」 |
| 覆盖率门禁的排除方式（#80） | `make coverage` 实测 | 对照：同一提交 85.40% -> 96.84% |

## 确定性

- 新增测试全部走真实对象：真实 `WorkspaceView`、真实临时目录上的文件、真实引擎线程；没有 mock 被测行为。
- 没有以 sleep 等待成功信号以外的用途。外部修改轮询的测试用 `advance_clock` 推进假时钟一个轮询周期，不依赖真实时间。
- `real_documents` 在没有 typst 包缓存的机器上只断言降级契约并打印说明，不再把空跑计成通过。

## 门禁证据

- `make gate`（fmt-check、clippy `-D warnings`、`cargo test --workspace`、coverage）在 main @ 0085981 上：`GATE_EXIT=0`，578 项通过、2 项忽略（`render_debug` 的 PNG 转储、需要 PATH 上有 tinymist 的 `real_server`），library crate 行覆盖率 96.84%（阈值 85）。
- 本机有 typst 包缓存，`real_documents` 三项在本次运行里走的是完整断言路径（含 PDF 导出）。

## 无法自动化的部分

- 「位图转换在后台执行」：GPUI 的测试调度器把前台与后台任务放在同一线程上，线程归属不可观测；以 119 项 headless UI 用例证明落地行为不变，手工用例见 `docs/testing/cases/2026-12-26-review-fixes.md` CASE-06。
- 暖色主题的真机目检：复核时屏幕处于锁定状态，`screencapture` 只得到全黑画面；以全局主题背景色的断言代替，真机步骤见 CASE-01。

## 手工验证清单

见 `docs/testing/cases/2026-12-26-review-fixes.md`（6 条用例，覆盖外观、诊断、光标历史、设置、外部修改感知、编译落地）。
