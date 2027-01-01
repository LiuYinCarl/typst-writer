# 测试用例：打开目录与目录树文件操作

- 对比范围：`bc50ed9..HEAD`
- 生成时间：2027-01-01
- 关联 issue / PR：无

## 改动清单

| 文件 | 变更 | 覆盖分组 | 说明 |
|---|---|---|---|
| `crates/tw-app/assets/icons/file-plus.svg` | 新增 | CASE-04 | 新建文件按钮的图标；打包门禁在 CASE-04，观感随 CASE-07 目检 |
| `crates/tw-app/assets/icons/folder-plus.svg` | 新增 | CASE-04 | 新建文件夹按钮的图标；同上 |
| `crates/tw-app/src/agent/mod.rs` | 修改 | CASE-03 | agent 命令层 |
| `crates/tw-app/src/assets.rs` | 修改 | CASE-04 | 图标表注册 + 打包门禁 |
| `crates/tw-app/src/lib.rs` | 修改 | CASE-05 | 菜单与快捷键 |
| `crates/tw-app/src/settings.rs` | 修改 | CASE-06 | workspace_folder 持久化 |
| `crates/tw-app/src/tree_panel.rs` | 修改 | CASE-07 | 目录树 UI（空态按钮、表头按钮、右键菜单、行内命名框） |
| `crates/tw-app/src/workspace.rs` | 修改 | CASE-08 | 启动恢复、reveal_path 下沉 |
| `crates/tw-app/src/workspace/actions_assembly.rs` | 修改 | CASE-09 | 动作接线（随 CASE-05 验证） |
| `crates/tw-app/src/workspace/documents.rs` | 修改 | CASE-10 | set-text 标脏修复 |
| `crates/tw-app/src/workspace/file_ops.rs` | 新增 | CASE-11 | 文件操作核心 |
| `crates/tw-app/src/workspace/save.rs` | 修改 | CASE-12 | 存储为预填与保存后刷新树 |
| `crates/tw-text/src/lib.rs` | 修改 | CASE-14 | 导出 paths 模块 |
| `crates/tw-text/src/paths.rs` | 新增 | CASE-14 | 纯路径工具 |

## 用例

### CASE-03 agent 命令管理目录树

- 覆盖：`crates/tw-app/src/agent/mod.rs`
- 前置条件：应用运行中，`typst-writer agent` 可连上端点；准备一个空目录 `~/tmp/paper`
- 步骤：
  1. `typst-writer agent pin-tree-root --dir ~/tmp/paper`
  2. `typst-writer agent status | jq .result.tree_root`
  3. `typst-writer agent new-file --path ~/tmp/paper/notes.typ`
  4. 重复步骤 3
  5. `typst-writer agent new-folder --path ~/tmp/paper/chapters`
  6. `typst-writer agent rename --from ~/tmp/paper/notes.typ --to journal.typ`
  7. `typst-writer agent delete --path ~/tmp/paper/chapters`
  8. `typst-writer agent delete --path ~/tmp/paper/chapters --recursive`
- 预期：
  1. `{"ok":true,…}`
  2. 输出为该目录的绝对路径
  3. `ok:true`，磁盘出现空文件 `notes.typ`，目录树立即列出它
  4. `ok:false`，错误含「已存在」
  5. `ok:true`，目录树出现 `chapters`
  6. `ok:true`，`notes.typ` 消失、`journal.typ` 出现
  7. `ok:false`，错误含 `--recursive`
  8. `ok:true`，`chapters` 进系统回收站
- 自动化：`tests/ui_render/agent.rs::agent_file_ops_manage_the_tree` 全覆盖

### CASE-04 图标资源打包门禁

- 覆盖：`crates/tw-app/src/assets.rs`、`crates/tw-app/assets/icons/file-plus.svg`、`crates/tw-app/assets/icons/folder-plus.svg`
- 前置条件：无
- 步骤：
  1. `cargo test -p tw-app --lib every_icon`
- 预期：
  1. `every_icon_the_component_library_requests_is_bundled` 通过（新增 file-plus / folder-plus 已入表）
- 自动化：同上；无用户可见手工项（图标观感并入 CASE-07）

### CASE-05 「打开目录…」菜单入口与快捷键

- 覆盖：`crates/tw-app/src/lib.rs`、`crates/tw-app/src/workspace/actions_assembly.rs`
- 前置条件：应用运行中
- 步骤：
  1. 打开「文件」菜单，检查「打开…」下方两项
  2. 按 `Cmd+Shift+O`（Windows `Ctrl+Shift+O`），选一个目录
  3. 打开「视图」菜单
- 预期：
  1. 有「打开目录…」「关闭目录」，视图菜单不再有「固定目录树根…」
  2. 目录树以所选目录为根并显示
  3. 无原「固定/解除固定目录树根」项
- 自动化：`menus_cover_the_top_level_skeleton`（菜单结构）、`panels.rs::pin_tree_root_command_roots_the_tree_at_the_chosen_folder`（对话框行为）；快捷键绑定在 `shift-o => PinTreeRoot`，由 `every_action_has_a_menu_entry_and_a_shortcut` 断言

### CASE-06 打开的目录被记住、消失的目录被遗忘

- 覆盖：`crates/tw-app/src/settings.rs`、`crates/tw-app/src/workspace.rs`
- 前置条件：应用运行中
- 步骤：
  1. 「打开目录…」选目录 A；退出应用再启动
  2. 把目录 A 从磁盘移走；再启动应用
  3. 「关闭目录」后退出再启动
- 预期：
  1. 启动即以 A 为目录树根（无需打开任何文档）
  2. 目录树为空态（按钮形态），设置文件里不再有 A
  3. 下次启动不再恢复 A
- 自动化：`files.rs::startup_restores_the_remembered_folder_and_forgets_a_vanished_one`、`panels.rs::opening_a_folder_shows_the_hidden_tree_and_remembers_the_folder`、`settings.rs::workspace_folder_reads_from_absent_null_and_path`

### CASE-07 目录树文件操作（新建 / 行内命名 / 重命名 / 删除）

- 覆盖：`crates/tw-app/src/tree_panel.rs`、`crates/tw-app/src/workspace/file_ops.rs`
- 前置条件：应用运行中，已打开一个目录
- 步骤：
  1. 表头点「新建文件」：观察新行与输入框、选中的文字
  2. 直接输入 `chapter` 后按回车
  3. 再点「新建文件」，按 `Esc`
  4. 再点「新建文件」，什么都不输按回车；然后输入已存在的 `chapter.typ` 按回车；再改成 `main-2` 按回车
  5. 表头点「新建文件夹」，输入 `chapters` 回车
  6. 右键一个文件行，选「重命名」，改名后回车
  7. 右键一个文件行，选「删除」，先取消再确认
  8. 右键一个文件夹行，检查菜单
  9. 打开一个文件、做一处修改不保存，右键删除它
  10. 右键任一行选「在文件管理器中显示」
- 预期：
  1. 行内出现输入框，默认名「未命名.typ」且「未命名」被选中；表头两个新按钮图标正常显示
  2. 文件落盘为 `chapter.typ`，标签页打开且路径跟随，焦点回编辑器，树立即显示
  3. 保留默认名；第二个新文件为 `未命名-2.typ`（重名编号）
  4. 空名与重名都留在编辑态并在列表下方显示原因；合法名通过
  5. 文件夹整名被选中，改名生效
  6. 打开中的文件改名后标签页与最近列表跟随
  7. 取消不动；确认后移入系统回收站（macOS 废纸篓），树立即去掉该行
  8. 文件夹行多出「新建文件 / 新建文件夹」两项
  9. 直接拒绝（状态栏提示先保存或关闭），不弹确认框
  10. 文件管理器打开并选中该条目
- 自动化：`tree_ops.rs` 九个用例覆盖 1–9（含右键菜单布线、回收站确认框、脏文件拒绝）；第 10 步为 OS 行为，macOS 实机目检

### CASE-08 在文件管理器中显示（Linux 文件夹）

- 覆盖：`crates/tw-app/src/workspace.rs`
- 前置条件：Linux 实机
- 步骤：
  1. 右键一个文件夹行，选「在文件管理器中显示」
- 预期：
  1. 文件管理器打开该文件夹本身（此前只支持文件，会落到其父目录）
- 自动化：无（依赖 xdg-open 真机行为；代码路径为纯分支选择，随 CASE-07 在 macOS 走通）

### CASE-10 agent set-text 的脏标记修复

- 覆盖：`crates/tw-app/src/workspace/documents.rs`
- 前置条件：应用运行中，已打开一个已保存文档
- 步骤：
  1. `typst-writer agent set-text --text "= 新内容"`
  2. 关闭该标签页
- 预期：
  1. `ok:true`，且标签出现未保存圆点（旧代码不标脏）
  2. 弹出未保存更改确认框（而不是静默丢弃）
- 自动化：`agent.rs::agent_file_ops_manage_the_tree` 末段（set-text 后 delete 被脏守卫拒绝，修复前红：删除会成功）

### CASE-12 存储为预填

- 覆盖：`crates/tw-app/src/workspace/save.rs`
- 前置条件：应用运行中，已打开一个目录（或有一个已保存文档）
- 步骤：
  1. 未命名文档上「存储为…」：看对话框起始目录与文件名
  2. 只输入 `报告` 回车
  3. 已保存文档（在目录 A）上「存储为…」：看起始目录
  4. 输入 `notes.md` 回车
  5. 保存后看目录树
- 预期：
  1. 起始目录为已打开目录（其次为文档所在目录），预填 `未命名.typ`
  2. 落盘为 `报告.typ`（补扩展名）
  3. 起始目录为该文档自己的目录（优先于已打开目录）
  4. 落盘为 `notes.md`（已有扩展名不追加）
  5. 新文件立即出现在树中
- 自动化：`files.rs::save_as_starts_in_the_opened_folder_and_completes_the_name`、`files.rs::save_as_starts_in_the_documents_own_folder_and_keeps_a_typed_extension`（含保存后树刷新断言）

### CASE-14 tw-text 路径工具

- 覆盖：`crates/tw-text/src/paths.rs`、`crates/tw-text/src/lib.rs`
- 前置条件：无
- 步骤：
  1. `cargo test -p tw-text paths`
- 预期：
  1. 14 项全过：扩展名补全、非法名（分隔符 / Windows 保留设备名 / 结尾点空格）、重名编号（`-2` 起跳过间隙）、按组件的前缀替换
- 自动化：同上；无用户可见手工项

## 未覆盖 / 说明

- `CASE-01`（file-plus.svg）/ `CASE-02`（folder-plus.svg）并入 CASE-07：图标是否正确渲染只能目检，自动化由 `every_icon_the_component_library_requests_is_bundled`（CASE-04）保证「一定有字节」。
- `CASE-09`（actions_assembly.rs）只是把 `handle_pin_tree_root` 的接线传入 window（`spawn_in`），无独立可见行为，验证并入 CASE-05。
- 回收站真实落盘（Finder/回收站里出现条目、可「放回原处」）依赖 OS，UI 测试用可替换删除函数验证应用侧行为；确认框文案与去向说明在 CASE-07 第 7 步实机目检。
