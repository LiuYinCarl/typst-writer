# 测试评审：全量 review 修复批次二（#58 #64 #67 #76）

- 日期：2026-12-26
- 分支：main（三个分支依次 `--no-ff` 合入，最后一批代码为 52bb0d6）
- 结论：pass（无 open P0/P1；两条备忘不阻塞）

## 自动化覆盖审核

每条修复都先证明回归测试在旧代码上会红，再合入。红过的证据列在最右一栏。

| 行为 | 测试 | 红过的证据 |
|---|---|---|
| 语义 token 图例按名映射、不随服务端顺序漂移（#67） | `semantic_tokens::tests` 全套：`shuffled_server_legend_maps_by_name_and_modifier_position`（tokenTypes 与 tokenModifiers 双双打乱 + 注入未知类型）、`maps_known_server_names_to_theme_vocabulary`、`every_legend_entry_maps_as_documented`（暗色主题）、`styled_entries_resolve_under_the_light_theme_too`、`missing_or_empty_server_legend_returns_none`、`encode_relative_*` 五条 | 同义反复的对齐测试已删；新测试用刻意逆序的图例断言逐名解析——映射若按下标即红。装饰器/修饰符位序同理（`encode_relative_folds_mapped_modifier_bits_into_extra_entries` 用 strong=bit4、emph=bit1 的非默认位序） |
| 无服务端图例时不装语义高亮 provider（#67） | `providers::tests::install_providers_skips_semantic_tokens_without_server_legend`（真实 spawn `cat` 当客户端，断言 completion/hover/definition 在而 semantic_tokens_provider 不在） | 新增测试，绑定新行为 |
| LSP 启动不阻塞窗口构造（#58） | `ui_render::lsp::startup_does_not_block_and_becomes_ready` | 旧代码上红：启动在 `with_storage` 内同步 initialize，构造返回时已 ready，`assert!(!lsp_ready())` 失败（实测输出 `119 passed; 2 failed`） |
| 服务端退出后自动重连（#58） | `ui_render::lsp::server_exit_recovers_through_the_automatic_reconnect`（真实 tinymist，shutdown 握手触发退出，假时钟推进退避） | 旧代码上红（无重连，恢复断言超时）；注入「重连定时器永不触发」（守卫改 `if false`）同样红：`FAILED. 1 passed; 1 failed` |
| 重连退避 1s/2s/4s、用尽即停（#58） | `workspace::lsp::tests::reconnect_backoff_doubles_and_stops_at_the_budget` | 新增纯函数测试 |
| 插入图片同名不同内容先询问，取消/重命名/覆盖各有归属（#64） | `ui_render::files::image_insert_asks_before_overwriting_a_same_name_file`、`image_insert_conflict_can_rename_or_overwrite` | 旧代码上红（静默覆盖，无询问；实测 `3 failed`） |
| 内容相同或全新名字不打扰（#64） | `ui_render::files::image_insert_does_not_ask_for_an_identical_or_fresh_name` | 守护性测试（防过度询问） |
| 冲突三态判定与编号命名（#64） | `tw-markup` `asset_conflict_tells_the_three_situations_apart`、`renamed_copies_land_on_the_next_free_numbered_name`（含无扩展名） | 新增测试，绑定新策略 |
| 导出 PNG 同名先问，取消保留旧导出（#64） | `ui_render::files::png_export_asks_before_replacing_existing_files` | 旧代码上红（直接覆盖，无询问） |
| LSP 关停后的确定性断言（#76） | `tw-lsp` `shutdown_exit_sends_shutdown_then_exit_and_closes_the_send_half`、`shutdown_exit_stops_sending_while_the_server_stays_up` | 注入一：去掉 `close_send()`，两条全红；注入二：去掉 `writer = None`，第二条红（`a frame after shutdown must be refused`）；旧的 sleep(50ms) 后 `take_sent()` 为空是空断言（mock 在发送半边关闭后不记录字节），已替换 |

## 确定性

- 新增测试全部走真实对象：真实 tinymist 子进程、真实临时目录上的文件、真实 mock 脚本；没有 mock 被测行为。没有 tinymist 的机器（CI runner）上两条 LSP 启动测试按既有约定跳过（`tinymist_on_path()`）。
- 没有以 sleep 等待成功信号以外的用途：重连退避用假时钟 `advance_clock` 推进（与外部修改轮询测试同一做法）；`poll_until` 的真实轮询只用于等待外部线程（initialize、编译）落地。
- 两处已知时序边界：启动测试的「构造返回即未就绪」依赖 tinymist 冷启动超过断言间隔（本机实测成立）；`completions::tinymist_completions_arrive_when_typing_a_trigger` 在并行负载下出现过一次失败，隔离与连续三轮全量均绿，属既有偶发类，未改动其断言。

## 门禁证据

- `make gate`（fmt-check、clippy `-D warnings`、`cargo test --workspace`、coverage）在 main @ 52bb0d6 上：结果见 README 实测数字（本节与 README 同步更新）。
- 真实文档测试：本机有 typst 包缓存，`real_documents` 三项走完整断言路径。

## 无法自动化的部分

- 「initialize 不占 UI 线程」的线程归属：GPUI 测试调度器把前台与后台任务放在同一线程，线程归属不可观测；以「构造返回时未就绪 + 随后就绪」的行为序列代替，真机手感见手工用例 CASE-01。
- 重连预算用尽后的不可用文案：headless 下无法让真实 tinymist 连续四次启动失败（spawn 失败路径不做自动重试是设计决定），以退避表的纯函数测试 + 代码走读覆盖，真机步骤见 CASE-02 的备注。

## 手工验证清单

见 `docs/testing/cases/2026-12-26-review-fixes-2.md`（6 条用例，覆盖语言服务器可见性、自动重连、图片冲突三选、导出覆盖、语义高亮观感）。
