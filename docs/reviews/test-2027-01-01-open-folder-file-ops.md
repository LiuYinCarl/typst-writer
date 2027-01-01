# 测试评审：打开目录与目录树文件操作

- 日期：2027-01-01
- 分支：feat/open-folder-file-ops（7a66307 / a470117 / 5c26f72）
- 结论：pass

## 自动化覆盖

| 行为 | 测试 | 红过的证据 |
|---|---|---|
| 空态树提供「打开目录…」按钮，与命令同一条对话框路径 | `panels.rs::the_empty_tree_offers_a_button_to_open_a_folder` | 断言按钮存在、 chooser 参数只收目录、选中即根 |
| 打开目录显示隐藏的树、写设置；关闭目录清设置 | `panels.rs::opening_a_folder_shows_the_hidden_tree_and_remembers_the_folder` | 断言 `tree-panel` 出现、`settings.workspace_folder` 落盘与清空 |
| 启动恢复记住的目录；消失的目录被丢弃并回写 | `files.rs::startup_restores_the_remembered_folder_and_forgets_a_vanished_one` | 断言恢复后的根、 vanished 目录从 settings.json 消失 |
| 存储为在已打开目录打开并预填 `未命名.typ`，无扩展名补 `.typ`，保存后树立即重读 | `files.rs::save_as_starts_in_the_opened_folder_and_completes_the_name` | 用从未用过的 `simulate_new_path_selection` 接缝断言起始目录 |
| 存储为优先文档自己的目录，已有扩展名不动 | `files.rs::save_as_starts_in_the_documents_own_folder_and_keeps_a_typed_extension` | 断言 `notes.md` 原样落盘、无 `.typ` 追加 |
| 新建文件：默认名落盘 + 开标签 + 行内命名 + 回车改名 + 焦点回编辑器 | `tree_ops.rs::a_new_file_opens_and_takes_the_typed_name` | 断言磁盘、标签路径、树内容三处一致 |
| Escape 保留默认名；重名编号 `-2`；确认原名不动盘 | `tree_ops.rs::escape_keeps_the_default_name_and_a_taken_name_is_numbered` | |
| 空名 / 重名拒绝并显示原因，键入即撤销原因 | `tree_ops.rs::an_unusable_name_is_refused_with_a_reason` | 断言 `tree-naming-error` 边界出现 |
| 失焦确认可用名；不可用名保留原名并状态栏说明 | `tree_ops.rs::losing_focus_confirms_a_usable_name_and_keeps_the_entry_otherwise` | |
| 新建文件夹整名选中、改名生效 | `tree_ops.rs::a_new_folder_is_created_and_renamed_in_its_row` | |
| 右键菜单重命名 | `tree_ops.rs::the_row_menu_renames_the_entry` | 真实右键（`MouseButton::Right`）+ 键盘选菜单项 |
| 右键菜单删除：取消保留、确认进回收站 | `tree_ops.rs::the_row_menu_deletes_after_confirmation` | 删除函数可替换（`set_trash_for_testing`），测试不写真废纸篓 |
| 删除关干净的标签；脏文件直接拒绝 | `tree_ops.rs::deleting_open_files_closes_clean_tabs_and_refuses_dirty_ones` | 断言文档数变化与状态栏拒绝文案 |
| 改名跟随打开的标签与最近列表 | `tree_ops.rs::renaming_an_open_file_moves_its_tab_and_recent_entry` | |
| tw-text 路径工具（扩展名补全 / 非法名 / 重名编号 / 前缀替换） | `tw-text/src/paths.rs` 14 项单元测试 | |
| agent：pin-tree-root → status.tree_root → new-file/new-folder/rename/delete（含 --recursive 守卫、脏文件拒绝、四类拒绝原因） | `agent.rs::agent_file_ops_manage_the_tree` | 修复 set-text 不标脏前红：脏文件删除未被拒 |
| agent set-text 按 digest 落定脏标记（既有缺陷修复） | 同上（末段） | 修复前删除成功（`ok:true`），修复后拒绝并列原因 |
| 图标打包门禁覆盖新图标 | `every_icon_the_component_library_requests_is_bundled` | |

## 时序发现（评审中被自动化抓住的问题）

1. **输入框自身 Enter 事件晚于文本注入**：名字框的 `PressEnter` 在按键文本（测试与 macOS 路径都会补发）之后到达，先删掉选中的主名再确认，文件被改名成 `.typ`。改为树面板在捕获阶段接 Enter / Escape（`prevent_default` + `stop_propagation`），与跳转到行对话框同一安排。
2. **输入框自身 Blur 事件不可靠**：输入基座每帧重注册焦点监听，帧末焦点事件派发时监听仍处 pending，事件不被投递（库自己的测试也直接调 `on_blur` 绕开）。改为树面板每次重绘检测「框曾持焦、现已失焦」，`focused_seen` 旗标挡掉首帧误判。

## 门禁

`make gate` 在 5c26f72：fmt / clippy / test / coverage 全绿，行覆盖 96.78%（阈值 85）。flaky 备注：提交 1 的第一轮 gate 中 `completions::tinymist_completions_arrive_when_typing_a_trigger` 失败一次（#87 已立案的已知抖动，负载下真实 tinymist 回环超时），复跑即绿，非本次改动引入。

## 手工验证清单

见 `docs/testing/cases/2027-01-01-open-folder-file-ops.md`（`testcase-doc.py check` 通过）：CASE-07 第 10 步（文件管理器显示）、Linux 文件夹显示（CASE-08）、回收站真实落盘与「放回原处」为实机目检项；其余行为均有自动化断言。
