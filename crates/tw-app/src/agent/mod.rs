//! The agent command line: every interface a human can operate, an AI can
//! drive from the shell.
//!
//! Three layers share one dispatch path with the GUI:
//!
//! 1. Generic actions: any unit action of the workspace (menu, toolbar,
//!    shortcut) is dispatched by name through gpui's action registry --
//!    exactly the path a keystroke or menu click takes.
//! 2. Parameterized commands: the dialogs' command-line form. They call the
//!    same downstream methods the dialog confirm buttons call, with the
//!    arguments a human would have typed into the dialog.
//! 3. Read commands: state queries (status, diagnostics, outline, ...)
//!    so an agent can see what the human sees.
//!
//! Consistency contract (enforced by `parity_violations`, which the test
//! suite keeps empty): every action reachable from the menus or the keymap
//! must be covered by one of the layers or sit in the replacement table of
//! [`COMMANDS`], and the generated `docs/agent-commands.md` must match
//! [`render_docs`] byte for byte. A new human-facing action without an
//! agent command fails the gate.

pub(crate) mod client;
pub(crate) mod server;

pub use client::{run_client, run_headless_compile_for_testing};
#[doc(hidden)]
pub use server::{
    remove_endpoint_if_owned_for_testing, start_transport_for_testing,
    start_transport_with_reply_timeout_for_testing,
};

use std::path::PathBuf;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Window};
use serde_json::{Value, json};

use crate::workspace::{CompileStatus, DocumentKind, WorkspaceView, image_assets, tab_label};

/// One CLI request as it travels from the socket to the UI thread.
#[derive(serde::Deserialize)]
pub struct AgentRequest {
    pub token: String,
    pub command: String,
    #[serde(default)]
    pub args: Value,
}

/// Namespace of every workspace-declared action.
pub(crate) const NAMESPACE: &str = "typst_writer";

/// The most an `export-pdf --timeout` may ask for, and the anchor the
/// client/server reply timeouts derive from. The client waits at least as
/// long as the server does, so a slow (but allowed) export is never reported
/// as a dead instance while the UI is still working on it.
pub(crate) const MAX_COMMAND_TIMEOUT_SECS: u64 = 600;

/// Server-side cap on waiting for the UI thread to finish one command. The
/// client waits longer than this, so the server's timeout reply (not a
/// dropped connection) is what a caller sees.
pub(crate) const SERVER_REPLY_TIMEOUT: Duration =
    Duration::from_secs(MAX_COMMAND_TIMEOUT_SECS + 30);

/// Client-side reply timeout. Must stay >= [`SERVER_REPLY_TIMEOUT`].
pub(crate) const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(MAX_COMMAND_TIMEOUT_SECS + 60);

/// One JSON request/reply line (bytes, excluding the newline) may not exceed
/// this many bytes. Both sides enforce it: the client refuses early with a
/// clear error, the server replies with a JSON error instead of truncating.
pub(crate) const MAX_LINE_BYTES: usize = 1024 * 1024;

/// One entry of the explicit command table: the parameterized and read
/// layers. The generic action layer is derived from gpui's action registry
/// instead of being listed here, so it can never drift from the declared
/// actions.
pub(crate) struct CommandDef {
    /// CLI name (kebab-case).
    pub name: &'static str,
    /// One-line description for `agent help` and the generated doc.
    pub summary: &'static str,
    /// Argument spec for docs and client parsing.
    pub args: &'static [ArgDef],
    /// The dialog-opening action this command replaces, if any. Dispatching
    /// that action from the agent is refused in favor of this command: an
    /// OS dialog has nobody to type into it.
    pub replaces: Option<&'static str>,
}

pub(crate) struct ArgDef {
    pub name: &'static str,
    pub required: bool,
    pub kind: ArgKind,
}

/// How the client parses an argument and how help/docs render it. Only
/// `U64` values become JSON numbers; everything else stays a string, so
/// free text (`--text 123`), paths (`--to 123`) and color hex (`--hex
/// 123456`) never get "looks numeric" coerced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArgKind {
    String,
    Path,
    U64,
    Bool,
}

impl ArgKind {
    pub(crate) const fn takes_value(self) -> bool {
        !matches!(self, Self::Bool)
    }

    pub(crate) const fn placeholder(self) -> &'static str {
        match self {
            Self::String => "<值>",
            Self::Path => "<路径>",
            Self::U64 => "<非负整数>",
            Self::Bool => "",
        }
    }
}

const fn def(
    name: &'static str,
    summary: &'static str,
    args: &'static [ArgDef],
    replaces: Option<&'static str>,
) -> CommandDef {
    CommandDef {
        name,
        summary,
        args,
        replaces,
    }
}

const fn arg(name: &'static str, required: bool, kind: ArgKind) -> ArgDef {
    ArgDef {
        name,
        required,
        kind,
    }
}

const fn text_arg(name: &'static str, required: bool) -> ArgDef {
    arg(name, required, ArgKind::String)
}

const fn path_arg(name: &'static str, required: bool) -> ArgDef {
    arg(name, required, ArgKind::Path)
}

const fn u64_arg(name: &'static str, required: bool) -> ArgDef {
    arg(name, required, ArgKind::U64)
}

const fn flag_arg(name: &'static str) -> ArgDef {
    arg(name, false, ArgKind::Bool)
}

/// One headless command (no running instance). Single source for `agent
/// help` and the generated reference, so the two cannot drift.
pub(crate) struct HeadlessDef {
    pub name: &'static str,
    pub usage: &'static str,
    pub summary: &'static str,
}

pub(crate) const HEADLESS_COMMANDS: &[HeadlessDef] = &[HeadlessDef {
    name: "compile",
    usage: "<输入.typ> [--out <out.pdf>] [--png-dir <目录>]",
    summary: "无头编译 Typst 源（不需要运行中的实例）；相对 include/import/图片按输入文件所在目录解析；PDF 写 --out，每页 PNG 写 --png-dir；编译错误以 JSON 列出",
}];

/// `--arg <value>` / `--flag` rendering shared by help and docs.
pub(crate) fn args_usage(args: &[ArgDef]) -> String {
    if args.is_empty() {
        return "—".to_owned();
    }
    args.iter()
        .map(|a| {
            if a.kind.takes_value() {
                format!(
                    "--{} {}{}",
                    a.name,
                    a.kind.placeholder(),
                    if a.required { "" } else { "（可选）" }
                )
            } else {
                format!("--{}", a.name)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The parameterized and read commands. Order = documentation order.
pub(crate) const COMMANDS: &[CommandDef] = &[
    // ---- parameterized layer: the dialogs' command-line form ----
    def(
        "open",
        "以新标签页打开文档（替代「打开…」对话框）",
        &[path_arg("path", true)],
        Some("typst_writer::Open"),
    ),
    def(
        "open-recent",
        "以新标签页打开最近列表中的文档（OpenRecent 是参数化动作，无法按名构造）",
        &[path_arg("path", true)],
        Some("typst_writer::OpenRecent"),
    ),
    def(
        "save-as",
        "把焦点文档写到指定路径（替代「存储为…」对话框）",
        &[path_arg("path", true)],
        Some("typst_writer::SaveAs"),
    ),
    def(
        "set-text",
        "把焦点文档的缓冲整体替换为新文本（--text 与 --file 二选一，至少给一个；不经磁盘；digest 与已存内容一致时不标脏；触发 LSP 同步与一次编译）",
        &[text_arg("text", false), path_arg("file", false)],
        None,
    ),
    def(
        "insert-text",
        "在焦点文档光标处插入文本（与链接插入同一条 apply_format 通路）",
        &[text_arg("text", true)],
        None,
    ),
    def(
        "goto-line",
        "把光标跳到指定行（1 起，替代「跳转到行…」输入框）",
        &[u64_arg("line", true)],
        Some("typst_writer::GotoLine"),
    ),
    def(
        "insert-table",
        "在焦点文档选区插入表格骨架（替代表格对话框）",
        &[u64_arg("rows", true), u64_arg("cols", true)],
        Some("typst_writer::InsertTable"),
    ),
    def(
        "insert-link",
        "在焦点文档选区插入链接（替代链接对话框；空文字时显示地址）",
        &[text_arg("url", true), text_arg("text", false)],
        Some("typst_writer::InsertLink"),
    ),
    def(
        "insert-image",
        "把图片复制到文档旁 assets/ 并插入引用；文档须已保存；同名不同内容时需 --strategy（overwrite 覆盖，rename 编号改名）",
        &[path_arg("file", true), text_arg("strategy", false)],
        Some("typst_writer::InsertImage"),
    ),
    def(
        "text-color",
        "包裹/清除文字颜色（替代颜色调色板）：--named red / --hex ff5500 / --clear 三选一",
        &[
            text_arg("named", false),
            text_arg("hex", false),
            flag_arg("clear"),
        ],
        Some("typst_writer::TextColor"),
    ),
    def(
        "font-family",
        "设置字体（替代字体选择对话框）：有选区时用 #text(font: ...) 包裹选区，无选区时写入/更新文档的 #set text(font: ...)；--name 取自 `fonts` 命令",
        &[text_arg("name", true)],
        Some("typst_writer::FontFamily"),
    ),
    def(
        "export-pdf",
        "重新编译预览入口并把 PDF 写到指定路径（替代「导出 PDF…」对话框；异步，成功或失败的回复在写盘完成后送达；--timeout 秒数默认 60，上限 600）",
        &[path_arg("out", true), u64_arg("timeout", false)],
        Some("typst_writer::ExportPdf"),
    ),
    def(
        "export-png",
        "重新编译预览入口并把每页 PNG 写到目录（异步，成功或失败的回复在写盘完成后送达）；目标目录已有同名文件时需 --overwrite",
        &[path_arg("dir", true), flag_arg("overwrite")],
        Some("typst_writer::ExportPng"),
    ),
    def(
        "pin-tree-root",
        "打开指定目录：目录树以它为根并记住它，下次启动恢复（替代「打开目录…」的目录选择对话框）",
        &[path_arg("dir", true)],
        Some("typst_writer::PinTreeRoot"),
    ),
    def(
        "new-file",
        "在 --path（完整路径，父目录须已存在）新建空文件并刷新目录树；名字不合法或已存在则拒绝",
        &[path_arg("path", true)],
        None,
    ),
    def(
        "new-folder",
        "在 --path（完整路径，父目录须已存在）新建文件夹并刷新目录树；名字不合法或已存在则拒绝",
        &[path_arg("path", true)],
        None,
    ),
    def(
        "rename",
        "把 --from 指向的文件/文件夹改名为 --to（新名字，不是路径）；已打开的标签页与最近列表跟随",
        &[path_arg("from", true), text_arg("to", true)],
        None,
    ),
    def(
        "delete",
        "把 --path 移到系统回收站；有未保存修改的文件拒绝；删文件夹须加 --recursive",
        &[path_arg("path", true), flag_arg("recursive")],
        None,
    ),
    def(
        "new-from-template",
        "按模板新建文档（先 `agent templates` 查 id）",
        &[text_arg("id", true)],
        Some("typst_writer::NewFromTemplate"),
    ),
    def(
        "quit",
        "退出应用；有未保存文档时默认拒绝并列出它们，--force 才真正退出",
        &[flag_arg("force")],
        Some("typst_writer::Quit"),
    ),
    // ---- read layer: what the human sees, as JSON ----
    def(
        "text",
        "焦点文档的当前缓冲文本（--raw 由客户端原样输出纯文本而非 JSON，便于管道；JSON 信封在去掉 --raw 时返回）",
        &[flag_arg("raw")],
        None,
    ),
    def(
        "status",
        "文档列表（标签/脏/路径/统计）、活动与副组指针、视图开关、分屏、编译与 LSP 状态、预览入口固定",
        &[],
        None,
    ),
    def(
        "diagnostics",
        "当前文档生效的诊断（LSP 优先，引擎兜底）",
        &[],
        None,
    ),
    def(
        "outline",
        "当前文档的大纲条目（层级/标题/字节偏移）",
        &[],
        None,
    ),
    def("recent-files", "「打开最近」列表", &[], None),
    def("templates", "内置模板的 id 与名称", &[], None),
    def(
        "fonts",
        "当前可用的字体家族（嵌入字体 + 本机系统与用户字体）",
        &[],
        None,
    ),
    def(
        "symbol-search",
        "符号目录模糊搜索（与符号面板同一打分）",
        &[text_arg("query", true), u64_arg("limit", false)],
        None,
    ),
];

/// The endpoint file inside [`crate::bridge::app_data_dir`]: the running
/// instance publishes `{port, token, pid}` there; the client reads it to
/// connect. The directory is owned by the current user, so the token is
/// defense-in-depth rather than the primary boundary.
///
/// Tests redirect the directory through [`set_endpoint_dir_for_testing`]
/// instead of racing a process-global env var.
static ENDPOINT_DIR_OVERRIDE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

pub(crate) fn endpoint_path() -> Option<PathBuf> {
    if let Some(dir) = &*ENDPOINT_DIR_OVERRIDE
        .lock()
        .expect("endpoint override lock")
    {
        return Some(dir.join("agent-endpoint.json"));
    }
    crate::bridge::app_data_dir().map(|dir| dir.join("agent-endpoint.json"))
}

/// Kebab-case of one action type name: `ToggleBold` -> `toggle-bold`,
/// `Heading1` -> `heading-1`, `ShowCompletions` -> `show-completions`.
pub(crate) fn kebab(type_name: &str) -> String {
    let mut out = String::with_capacity(type_name.len() + 4);
    let chars: Vec<char> = type_name.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        let boundary_before = i > 0
            && (ch.is_ascii_uppercase() && !chars[i - 1].is_ascii_uppercase()
                || ch.is_ascii_uppercase()
                    && chars
                        .get(i + 1)
                        .is_some_and(|next| next.is_ascii_lowercase())
                || ch.is_ascii_digit() && !chars[i - 1].is_ascii_digit());
        if boundary_before {
            out.push('-');
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

/// The dialog-opening action a CLI name replaces, if any.
fn replacement_for(full_name: &str) -> Option<&'static str> {
    COMMANDS
        .iter()
        .find(|def| def.replaces == Some(full_name))
        .map(|def| def.name)
}

/// Resolve a CLI command name: an explicit table entry first, then the
/// whole gpui action registry by the kebab-case of each action's last
/// segment. More than one registry match is an ambiguity the caller must
/// report instead of guessing.
fn resolve(command: &str, cx: &App) -> Resolution {
    if let Some(def) = COMMANDS.iter().find(|def| def.name == command) {
        return Resolution::Parameterized(def);
    }
    if command.contains("::") {
        // Escape hatch: a fully qualified registry name dispatches as-is.
        return if cx.all_action_names().contains(&command) {
            Resolution::Generic(command.to_owned())
        } else {
            Resolution::Unknown
        };
    }
    let candidates: Vec<&'static str> = cx
        .all_action_names()
        .iter()
        .filter(|full| kebab(full.rsplit("::").next().unwrap_or(full)) == command)
        .copied()
        .collect();
    // The workspace's own actions shadow same-named library actions (the
    // unscoped global bindings do too): `replace` resolves to
    // `typst_writer::Replace`, not the editor's internal one.
    let candidates = match candidates.len() {
        0 | 1 => candidates,
        _ => {
            let own: Vec<&'static str> = candidates
                .iter()
                .copied()
                .filter(|full| full.starts_with(&format!("{NAMESPACE}::")))
                .collect();
            if own.len() == 1 { own } else { candidates }
        }
    };
    match candidates.len() {
        1 => Resolution::Generic(candidates[0].to_owned()),
        0 => Resolution::Unknown,
        _ => Resolution::Ambiguous(candidates),
    }
}

enum Resolution {
    Parameterized(&'static CommandDef),
    Generic(String),
    Ambiguous(Vec<&'static str>),
    Unknown,
}

fn ok(result: Value) -> Value {
    json!({ "ok": true, "result": result })
}

fn err(message: String) -> Value {
    json!({ "ok": false, "error": message })
}

fn args_path(args: &Value, key: &str) -> Result<PathBuf, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| format!("缺少 --{key} <路径> 参数"))
}

fn args_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("缺少 --{key} <值> 参数"))
}

fn args_usize(args: &Value, key: &str) -> Result<usize, String> {
    let Some(value) = args.get(key) else {
        return Err(format!("缺少 --{key} <非负整数> 参数"));
    };
    let Some(number) = value.as_u64() else {
        return Err(format!("--{key} 需要一个非负整数，收到 {value}"));
    };
    usize::try_from(number).map_err(|_| format!("--{key} 数值过大"))
}

fn args_flag(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn collect_menu_action_ids(items: &[gpui::MenuItem], ids: &mut Vec<std::any::TypeId>) {
    for item in items {
        match item {
            gpui::MenuItem::Action { action, .. } => ids.push(action.as_any().type_id()),
            gpui::MenuItem::Submenu(menu) => collect_menu_action_ids(&menu.items, ids),
            _ => {}
        }
    }
}

/// Action type ids referenced by the actual menu tree and keymap. This is
/// the source of truth for the third-party half of the reachable surface:
/// adding a library action to a menu or shortcut automatically pulls it into
/// the parity gate instead of relying on a hand-maintained list.
fn referenced_action_ids() -> Vec<std::any::TypeId> {
    let menus = crate::app_menus(
        &crate::settings::Settings::default(),
        crate::ViewSwitches::default(),
        false,
        false,
    );
    let mut ids = Vec::new();
    for menu in &menus {
        collect_menu_action_ids(&menu.items, &mut ids);
    }
    for binding in crate::key_bindings() {
        ids.push(binding.action().as_any().type_id());
    }
    ids.sort();
    ids.dedup();
    ids
}

/// Non-`typst_writer` actions the menus/keymap actually reference, resolved
/// back to their registered full names by type id.
fn referenced_cross_namespace_actions(cx: &App) -> Vec<&'static str> {
    let referenced = referenced_action_ids();
    let prefix = format!("{NAMESPACE}::");
    let mut names: Vec<&'static str> = cx
        .all_action_names()
        .iter()
        .copied()
        .filter(|name| !name.starts_with(&prefix))
        .filter(|name| {
            cx.build_action(name, Some(json!({})))
                .is_ok_and(|action| referenced.contains(&action.as_any().type_id()))
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The human-reachable action surface: every workspace-declared action plus
/// the third-party actions the menus and keymap actually reference.
fn reachable_actions(cx: &App) -> Vec<&'static str> {
    let prefix = format!("{NAMESPACE}::");
    let mut names: Vec<&'static str> = cx
        .all_action_names()
        .iter()
        .filter(|name| name.starts_with(&prefix))
        .copied()
        .chain(referenced_cross_namespace_actions(cx))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// One violation of the parity contract: a human-reachable action with no
/// agent coverage, a broken replacement, or a CLI name collision. An empty
/// report is the gate holding.
pub(crate) fn parity_violations(cx: &App) -> Vec<String> {
    let mut violations = Vec::new();
    let reachable = reachable_actions(cx);

    for name in &reachable {
        if let Some(command) = replacement_for(name) {
            if !COMMANDS.iter().any(|def| def.name == command) {
                violations.push(format!("{name}: 替代命令 `{command}` 不在命令表中"));
            }
            continue;
        }
        let type_name = name.rsplit("::").next().unwrap_or(name);
        match resolve(&kebab(type_name), cx) {
            Resolution::Generic(full) => {
                if cx.build_action(&full, Some(json!({}))).is_err() {
                    violations.push(format!(
                        "{full}: 注册表无法从 JSON 构造该动作，需要加入替代命令"
                    ));
                }
            }
            Resolution::Ambiguous(candidates) => violations.push(format!(
                "{name}: CLI 名 `{}` 在注册表中不唯一（{candidates:?}），需要显式替代命令",
                kebab(type_name)
            )),
            Resolution::Unknown => {
                violations.push(format!("{name}: 无法解析为 CLI 命令（注册表缺失？）"))
            }
            Resolution::Parameterized(_) => unreachable!("resolve only sees non-table names"),
        }
    }

    // The other direction: a replacement pointing at an action that no
    // longer exists must not linger.
    for def in COMMANDS {
        if let Some(action) = def.replaces
            && !reachable.contains(&action)
        {
            violations.push(format!(
                "命令 `{}` 替代的动作 `{action}` 已不再是人类可达动作",
                def.name
            ));
        }
    }
    violations
}

/// The generated reference for `docs/agent-commands.md`. Regenerate with
/// `make agent-docs`; a stale checked-in copy fails the snapshot test.
pub(crate) fn render_docs(reachable: &[&'static str]) -> String {
    let mut out = String::new();
    out.push_str(
        "<!-- 由 make agent-docs 从命令注册表生成；勿手改（快照测试逐字节比对）。 -->\n\n",
    );
    out.push_str("# Agent 命令参考\n\n");
    out.push_str("`typst-writer agent <命令> [参数]` —— 人能通过菜单 / 快捷键 / 对话框做的每一件事，AI 都能用命令行做。\
        命令与 GUI 走同一条分发路径：通用动作经 gpui 动作注册表分发（与按键、菜单点击相同），\
        参数化命令调用对话框确认后走的同一批下游方法。\n\n");
    out.push_str(
        "需要应用正在运行（先 `typst-writer [文档]` 启动）；每条命令回复一行 JSON `{\"ok\":…}`。\
        无头命令 `agent compile` 不需要实例。\n\n",
    );

    out.push_str("## 参数化与读取命令\n\n");
    out.push_str("| 命令 | 参数 | 说明 | 替代的对话框动作 |\n|---|---|---|---|\n");
    for def in COMMANDS {
        let args = args_usage(def.args);
        let replaces = def
            .replaces
            .map(|r| format!("`{r}`"))
            .unwrap_or_else(|| "—".to_string());
        out.push_str(&format!(
            "| `{}` | {} | {} | {} |\n",
            def.name, args, def.summary, replaces
        ));
    }

    out.push_str("\n## 通用动作命令\n\n");
    out.push_str(
        "下列动作可直接 `agent <kebab 名>` 分发（与菜单 / 快捷键同路径），参数一律无。\
        完整注册表名（如 `typst_writer::ToggleBold`）也可直接作为命令名：\n\n",
    );
    out.push_str("| 命令 | 动作 |\n|---|---|\n");
    let mut rows: Vec<(String, &str)> = reachable
        .iter()
        .filter(|name| replacement_for(name).is_none())
        .map(|name| {
            let last = name.rsplit("::").next().unwrap_or(name);
            (kebab(last), *name)
        })
        .collect();
    rows.sort();
    for (cli, full) in rows {
        out.push_str(&format!("| `{cli}` | `{full}` |\n"));
    }

    out.push_str("\n## 无头命令（不需要运行中的实例）\n\n");
    out.push_str("| 命令 | 参数 | 说明 |\n|---|---|---|\n");
    for def in HEADLESS_COMMANDS {
        out.push_str(&format!(
            "| `{}` | `{}` | {} |\n",
            def.name, def.usage, def.summary
        ));
    }
    out.push_str("\n## 说明\n\n");
    out.push_str(
        "- 带值参数支持 `--flag value` 与 `--flag=value` 两种写法；值以 `--` 开头时用后者（或改用 JSON 请求）。布尔 flag 不带值。\n\
         - 参数值默认按字符串传递；只有标注为 `<非负整数>` 的参数会解析为数字，非法数字直接报错，不会静默回退。\n\
         - `set-text` 的 `--text` 与 `--file` 二选一，至少给一个（`--file` 由客户端读取后作为文本发送）。\n\
         - `text --raw` 是 JSON 信封的例外：客户端原样打印缓冲文本，便于管道；不带 `--raw` 时返回普通 JSON 回复。\n\
         - `export-pdf` / `export-png` 是异步命令：回复在写盘完成（成功或失败）后送达，客户端会等待；`--timeout` 只影响 PDF 编译等待，默认 60 秒，上限 600 秒。\n\
         - 客户端与服务端对单行请求都有 1 MiB 上限；超限返回明确错误，不截断、不静默断开。\n",
    );
    out.push_str("\n`agent help` 由同一份命令注册表生成，内容与本表同步。\n");
    out
}

/// The result of one request on the UI thread: either the sync reply, or
/// a receiver an async command (export-pdf) fulfills later. The pump owns
/// the client-facing channel in both cases.
pub enum Outcome {
    /// The reply is ready now.
    Done(Value),
    /// The command finishes on its own schedule and fulfills the receiver.
    Async(futures::channel::oneshot::Receiver<Value>),
}

/// Execute one request on the UI thread with the workspace entity.
pub(crate) fn execute(
    this: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    command: &str,
    args: &Value,
) -> Outcome {
    match resolve(command, cx) {
        Resolution::Ambiguous(candidates) => Outcome::Done(err(format!(
            "命令 `{command}` 在动作注册表中不唯一：{candidates:?}；请用完整注册表名"
        ))),
        Resolution::Unknown => Outcome::Done(err(format!(
            "未知命令 `{command}`；`agent help` 查看全部命令"
        ))),
        Resolution::Generic(full) => Outcome::Done(dispatch_generic(window, cx, &full)),
        Resolution::Parameterized(def) => {
            if let Some(message) = modal_guard(this, def.name) {
                return Outcome::Done(err(message));
            }
            match def.name {
                "export-pdf" => export_pdf(this, cx, args),
                "export-png" => export_png(this, cx, args),
                _ => Outcome::Done(run_parameterized(this, window, cx, def.name, args)),
            }
        }
    }
}

/// Read-only commands only observe and may run while a dialog is open. Every
/// other parameterized command shares the GUI's modal guard, including the
/// async exports (which used to bypass it).
fn is_read_only(name: &str) -> bool {
    matches!(
        name,
        "status"
            | "diagnostics"
            | "outline"
            | "recent-files"
            | "templates"
            | "fonts"
            | "symbol-search"
            | "text"
    )
}

fn modal_guard(this: &WorkspaceView, name: &str) -> Option<String> {
    if is_read_only(name) || !this.modal_open() {
        return None;
    }
    Some("对话框打开中；请先由人关闭对话框（或重启实例）再执行修改类命令".to_owned())
}

/// Dispatch one unit action exactly as a keystroke or menu click would.
fn dispatch_generic(window: &mut Window, cx: &mut Context<WorkspaceView>, full: &str) -> Value {
    if let Some(replacement) = replacement_for(full) {
        return err(format!(
            "`{full}` 会打开无人应答的对话框；请改用 `agent {replacement}`"
        ));
    }
    match cx.build_action(full, Some(json!({}))) {
        Ok(action) => {
            // Dispatch through this window's focus chain -- the same path
            // a keystroke or a menu item landing here would take.
            window.dispatch_action(action, cx);
            ok(json!({ "dispatched": full }))
        }
        Err(error) => err(format!("无法构造动作 `{full}`：{error}")),
    }
}

/// Read commands run with a dialog open too (they only observe); mutating
/// commands are refused the same way the human path ignores keystrokes
/// while a modal is up.
fn run_parameterized(
    this: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    name: &str,
    args: &Value,
) -> Value {
    match name {
        "open" => match args_path(args, "path") {
            Ok(path) => {
                this.open_path(path.clone(), window, cx);
                ok(json!({ "opened": path }))
            }
            Err(error) => err(error),
        },
        "open-recent" => match args_path(args, "path") {
            Ok(path) => {
                this.open_recent(path.clone(), window, cx);
                ok(json!({ "opened": path }))
            }
            Err(error) => err(error),
        },
        "save-as" => match args_path(args, "path") {
            Ok(path) => {
                let saved = this.write_active_document_to(path.clone(), cx);
                cx.notify();
                if saved {
                    ok(json!({ "saved": true, "path": path }))
                } else {
                    err(format!(
                        "保存失败：无法写入 {}（路径不可写或父目录不存在）",
                        path.display()
                    ))
                }
            }
            Err(error) => err(error),
        },
        "set-text" => {
            let result = (|| {
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or("set-text 需要 --text <内容>（或客户端 --file <路径>）")?;
                Ok(text)
            })();
            match result {
                Ok(text) => {
                    let ix = this.focus_doc_index();
                    this.set_document_text(ix, text, window, cx);
                    let stats = &this.focus_doc().stats;
                    ok(json!({
                        "replaced": ix,
                        "bytes": stats.bytes,
                        "words": stats.words,
                        "lines": stats.lines,
                    }))
                }
                Err(error) => err(error),
            }
        }
        "insert-text" => match args_str(args, "text") {
            Ok(text) => {
                this.apply_format(
                    |t, r| tw_markup::insert::insert_literal(t, r, &text),
                    window,
                    cx,
                );
                ok(json!({ "inserted": "text" }))
            }
            Err(error) => err(error),
        },
        "goto-line" => match args_usize(args, "line") {
            Ok(line) if line >= 1 => {
                this.goto_line(line - 1, window, cx);
                ok(json!({ "line": line }))
            }
            Ok(_) => err("--line 从 1 开始".to_owned()),
            Err(error) => err(error),
        },
        "insert-table" => {
            let result = (|| {
                let rows = args_usize(args, "rows")?;
                let cols = args_usize(args, "cols")?;
                let max = crate::table_dialog::TABLE_DIMENSION_MAX;
                if !(1..=max).contains(&rows) || !(1..=max).contains(&cols) {
                    return Err(format!(
                        "--rows 与 --cols 必须在 1..={max} 之间（收到 rows={rows}, cols={cols}）；更大的表格请分块插入"
                    ));
                }
                Ok::<_, String>(tw_markup::insert::table_skeleton(rows, cols))
            })();
            match result {
                Ok(snippet) => {
                    this.apply_format(
                        |t, r| tw_markup::insert::insert_literal(t, r, &snippet),
                        window,
                        cx,
                    );
                    ok(json!({ "inserted": "table" }))
                }
                Err(error) => err(error),
            }
        }
        "insert-link" => {
            let result = (|| {
                let url = args_str(args, "url")?;
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or(&url)
                    .to_owned();
                Ok((url, text))
            })();
            match result {
                Ok((url, text)) => {
                    this.insert_link(url, text, window, cx);
                    ok(json!({ "inserted": "link" }))
                }
                Err(error) => err(error),
            }
        }
        "insert-image" => insert_image(this, window, cx, args),
        "text-color" => text_color(this, window, cx, args),
        "font-family" => font_family(this, window, cx, args),
        "pin-tree-root" => match args_path(args, "dir") {
            Ok(dir) => {
                this.pin_tree_root_to(dir.clone(), cx);
                ok(json!({ "pinned_tree_root": dir }))
            }
            Err(error) => err(error),
        },
        "new-file" => match args_path(args, "path") {
            Ok(path) => match this.agent_new_file(path.clone(), cx) {
                Ok(()) => ok(json!({ "created": path })),
                Err(error) => err(error),
            },
            Err(error) => err(error),
        },
        "new-folder" => match args_path(args, "path") {
            Ok(path) => match this.agent_new_folder(path.clone(), cx) {
                Ok(()) => ok(json!({ "created": path })),
                Err(error) => err(error),
            },
            Err(error) => err(error),
        },
        "rename" => {
            let parsed = (|| {
                let from = args_path(args, "from")?;
                let to = args_str(args, "to")?;
                Ok((from, to))
            })();
            match parsed {
                Ok((from, to)) => match this.agent_rename(from.clone(), &to, cx) {
                    Ok(renamed) => ok(json!({ "renamed_from": from, "renamed_to": renamed })),
                    Err(error) => err(error),
                },
                Err(error) => err(error),
            }
        }
        "delete" => match args_path(args, "path") {
            Ok(path) => {
                if path.is_dir() && !args_flag(args, "recursive") {
                    err(format!(
                        "{} 是文件夹；确认递归删除请加 --recursive",
                        path.display()
                    ))
                } else {
                    match this.trash_tree_path(path.clone(), window, cx) {
                        Ok(()) => ok(json!({ "deleted": path, "destination": "trash" })),
                        Err(error) => err(error),
                    }
                }
            }
            Err(error) => err(error),
        },
        "new-from-template" => match args_str(args, "id") {
            Ok(id) => match crate::templates::all().iter().find(|meta| meta.id == id) {
                Some(meta) => {
                    let content = crate::templates::content(meta.id).to_owned();
                    this.open_document_tab(content, None, window, cx);
                    ok(json!({ "template": meta.id, "name": meta.name }))
                }
                None => err(format!("未知模板 `{id}`；`agent templates` 查看全部")),
            },
            Err(error) => err(error),
        },
        "quit" => {
            let dirty: Vec<String> = this
                .documents
                .iter()
                .filter(|doc| doc.dirty)
                .map(tab_label)
                .collect();
            if args_flag(args, "force") || dirty.is_empty() {
                cx.quit();
                ok(json!({ "quitting": true }))
            } else {
                ok(json!({ "quitting": false, "dirty_documents": dirty }))
            }
        }
        "text" => ok(json!({ "text": this.focused_text(cx) })),
        "status" => ok(status(this)),
        "diagnostics" => ok(diagnostics(this, cx)),
        "outline" => ok(outline(this)),
        "recent-files" => ok(json!({
            "recent_files": this.settings.recent_files,
        })),
        "templates" => ok(json!({
            "templates": crate::templates::all()
                .iter()
                .map(|meta| json!({ "id": meta.id, "name": meta.name, "description": meta.description }))
                .collect::<Vec<_>>(),
        })),
        "fonts" => ok(json!({
            "fonts": this.engine.font_families(),
        })),
        "symbol-search" => {
            let result = (|| {
                let query = args_str(args, "query")?;
                let limit = match args.get("limit") {
                    None => 20,
                    Some(value) => {
                        let number = value
                            .as_u64()
                            .ok_or_else(|| format!("--limit 需要一个非负整数，收到 {value}"))?;
                        usize::try_from(number).map_err(|_| "--limit 数值过大".to_owned())?
                    }
                };
                Ok((query, limit))
            })();
            match result {
                Ok((query, limit)) => {
                    let hits = this.catalog.search(&query, limit);
                    ok(json!({
                        "matches": hits
                            .iter()
                            .map(|entry| json!({
                                "path": entry.path,
                                "char": entry.char,
                                "category": format!("{:?}", entry.category),
                                "doc": entry.doc,
                            }))
                            .collect::<Vec<_>>(),
                    }))
                }
                Err(error) => err(error),
            }
        }
        _ => err(format!("命令 `{name}` 在表中但无处理器（内部错误）")),
    }
}

fn insert_image(
    this: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    args: &Value,
) -> Value {
    let result = (|| {
        let image = args_path(args, "file")?;
        let strategy = args.get("strategy").and_then(Value::as_str);
        let Some(document) = this.focus_doc().file_path.clone() else {
            return Err("文档未保存：请先 `agent save-as --path …` 再插入图片".to_owned());
        };
        let conflict =
            image_assets::asset_conflict(&document, &image).map_err(|error| error.to_string())?;
        let destination = match conflict {
            image_assets::AssetConflict::Missing => {
                image_assets::copy_image_to_assets(&document, &image)
                    .map_err(|error| format!("复制图片失败：{error}"))?
            }
            image_assets::AssetConflict::SameContent => {
                image_assets::asset_destination(&document, &image)
            }
            image_assets::AssetConflict::DifferentContent => match strategy {
                Some("overwrite") => image_assets::copy_image_to_assets(&document, &image)
                    .map_err(|error| format!("覆盖复制失败：{error}"))?,
                Some("rename") => image_assets::copy_image_as_renamed(&document, &image)
                    .map_err(|error| format!("改名复制失败：{error}"))?,
                other => {
                    return Err(format!(
                        "assets 目录已有同名但内容不同的文件；用 --strategy overwrite（覆盖）或 --strategy rename（编号改名）。当前值：{other:?}"
                    ));
                }
            },
        };
        Ok(destination)
    })();
    match result {
        Ok(destination) => {
            this.finish_image_insert(destination, window, cx);
            ok(json!({ "inserted": "image" }))
        }
        Err(error) => err(error),
    }
}

fn text_color(
    this: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    args: &Value,
) -> Value {
    let named = args.get("named").and_then(Value::as_str);
    let hex = args.get("hex").and_then(Value::as_str);
    let clear = args_flag(args, "clear");
    let chosen = [named.is_some(), hex.is_some(), clear]
        .into_iter()
        .filter(|chosen| *chosen)
        .count();
    if chosen != 1 {
        return err("text-color 需要 --named / --hex / --clear 三选一".to_owned());
    }
    if clear {
        this.apply_format(tw_markup::format::unwrap_color_plan, window, cx);
    } else {
        let color = if let Some(named) = named {
            match crate::color_palette::NAMED_COLORS
                .iter()
                .find(|(id, _)| *id == named)
            {
                Some((id, _)) => tw_markup::format::ColorValue::Named(id),
                None => {
                    let known: Vec<&str> = crate::color_palette::NAMED_COLORS
                        .iter()
                        .map(|(id, _)| *id)
                        .collect();
                    return err(format!(
                        "未知命名色 `{named}`；可用：{known:?}（任意色用 --hex）"
                    ));
                }
            }
        } else {
            tw_markup::format::ColorValue::Hex(hex.unwrap())
        };
        this.apply_format(
            |t, r| tw_markup::format::wrap_color_plan(t, r, color),
            window,
            cx,
        );
    }
    ok(json!({ "applied": "text-color" }))
}

fn font_family(
    this: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    args: &Value,
) -> Value {
    let name = match args_str(args, "name") {
        Ok(name) => name,
        Err(error) => return err(error),
    };
    let families = this.engine.font_families();
    let Some(family) = families
        .iter()
        .find(|family| family.eq_ignore_ascii_case(name.trim()))
        .cloned()
    else {
        return err(format!(
            "没有名为 `{name}` 的字体；用 `fonts` 查看当前可用字体"
        ));
    };
    this.apply_font_family(&family, window, cx);
    ok(json!({ "font": family }))
}

/// export-pdf is async: the compile lands on the engine thread and the
/// reply reaches the client when the file is written.
fn export_pdf(this: &mut WorkspaceView, cx: &mut Context<WorkspaceView>, args: &Value) -> Outcome {
    let out = match args_path(args, "out") {
        Ok(path) => path,
        Err(error) => return Outcome::Done(err(error)),
    };
    // Export must reflect the current preview entry even when live preview
    // is paused -- the same contract the dialog path follows. Markdown
    // never reaches the engine, so the request is refused like the dialog
    // path refuses it.
    if this.entry_kind() == DocumentKind::Markdown {
        return Outcome::Done(err("Markdown 文档暂不支持导出 PDF".to_owned()));
    }
    this.submit_entry(cx);
    let timeout = match args.get("timeout") {
        None => 60,
        Some(value) => match value.as_u64() {
            Some(0) | None => {
                return Outcome::Done(err(format!(
                    "--timeout 需要 1..={MAX_COMMAND_TIMEOUT_SECS} 秒的正整数，收到 {value}"
                )));
            }
            Some(seconds) => seconds.min(MAX_COMMAND_TIMEOUT_SECS),
        },
    };
    let engine = std::sync::Arc::clone(&this.engine);
    let task = cx.background_spawn(async move {
        let pdf = engine
            .export_pdf(Duration::from_secs(timeout))
            .map_err(|error| error.to_string())?;
        let bytes = pdf.len();
        tw_text::atomic_write(&out, &pdf)
            .map(|_| json!({ "written": out, "bytes": bytes }))
            .map_err(|error| format!("写入失败：{error}"))
    });
    let (sender, receiver) = futures::channel::oneshot::channel();
    cx.spawn(async move |_, _| {
        let value = task.await;
        let _ = sender.send(match value {
            Ok(value) => ok(value),
            Err(error) => err(error),
        });
    })
    .detach();
    Outcome::Async(receiver)
}

fn export_png(this: &mut WorkspaceView, cx: &mut Context<WorkspaceView>, args: &Value) -> Outcome {
    let result = (|| {
        let dir = args_path(args, "dir")?;
        let overwrite = args_flag(args, "overwrite");
        Ok((dir, overwrite))
    })();
    match result {
        Ok((dir, overwrite)) => {
            // The GUI picks an existing folder; the CLI may name a fresh
            // one. Create it here so the background write only deals with
            // the actual export result.
            if let Err(error) = std::fs::create_dir_all(&dir) {
                return Outcome::Done(err(format!("创建导出目录 {} 失败：{error}", dir.display())));
            }
            // The workspace hands back the receiver its background task
            // fulfills with the real success/error reply, exactly like the
            // PDF path: the pump forwards it when the write lands.
            Outcome::Async(this.export_png_to_directory_for_agent(dir, overwrite, cx))
        }
        Err(error) => Outcome::Done(err(error)),
    }
}

fn status(this: &WorkspaceView) -> Value {
    let documents = this
        .documents
        .iter()
        .map(|doc| {
            json!({
                "id": doc.id,
                "label": tab_label(doc),
                "kind": match doc.kind {
                    DocumentKind::Typst => "typst",
                    DocumentKind::Markdown => "markdown",
                },
                "dirty": doc.dirty,
                "path": doc.file_path,
                "stats": {
                    "bytes": doc.stats.bytes,
                    "chars": doc.stats.chars,
                    "words": doc.stats.words,
                    "lines": doc.stats.lines,
                },
            })
        })
        .collect::<Vec<_>>();
    let focus = this.focus_doc();
    let compile = if this.entry_kind() == DocumentKind::Markdown {
        json!({ "state": "n/a", "format": "markdown" })
    } else {
        match &focus.compile_status {
            CompileStatus::Compiling => json!({ "state": "compiling" }),
            CompileStatus::Ok(version) => json!({
                "state": "ok",
                "version": version,
                "pages": focus.pages.len(),
                "compile_ms": focus.last_output.as_ref().map(|output| output.compile_ms),
            }),
            CompileStatus::Failed(error) => json!({ "state": "failed", "error": error }),
        }
    };
    json!({
        "documents": documents,
        "active": this.active,
        "secondary_active": this.secondary_active,
        "focused_pane": format!("{:?}", this.focused_pane),
        "split_open": this.split_open,
        "split_vertical": this.settings.split_vertical,
        "pinned_preview_entry": this.pinned_entry,
        "tree_root": this.tree_root_dir(),
        "lsp_status": format!("{:?}", this.lsp_link.status()),
        "compile": compile,
        "settings": {
            "live_preview": this.settings.live_preview,
            "auto_save": this.settings.auto_save,
            "editor_visible": this.settings.editor_visible,
            "preview_visible": this.settings.preview_visible,
            "symbols_visible": this.settings.symbols_visible,
            "tree_visible": this.settings.tree_visible,
            "diagnostics_visible": this.settings.diagnostics_visible,
            "scroll_sync": this.settings.scroll_sync,
            "preview_side": format!("{:?}", this.settings.preview_side),
            "theme_mode": format!("{:?}", this.settings.theme_mode),
        },
    })
}

fn diagnostics(this: &WorkspaceView, cx: &App) -> Value {
    let entries = this
        .effective_diagnostics(cx)
        .into_iter()
        .map(|entry| {
            json!({
                "severity": format!("{:?}", entry.severity),
                "message": entry.message,
                "line": entry.range.start.line,
                "character": entry.range.start.character,
                "line_label": entry.line_label,
                "file": entry.file,
            })
        })
        .collect::<Vec<_>>();
    json!({ "diagnostics": entries })
}

fn outline(this: &WorkspaceView) -> Value {
    let entries = this
        .focus_doc()
        .outline_entries
        .iter()
        .map(|entry| json!({ "level": entry.level, "title": entry.title, "byte": entry.byte }))
        .collect::<Vec<_>>();
    json!({ "outline": entries })
}

// ---------------------------------------------------------------------------
// Integration-test surface. The agent layer's parity contract, generated
// doc and command semantics are all gated from tests/ui_render/agent.rs;
// these hooks are the only public entries.
// ---------------------------------------------------------------------------

/// Point the endpoint file (client and server) at `dir`; `None` restores
/// the real app data dir. Called by the test harness before any transport
/// use, never concurrently with it.
#[doc(hidden)]
pub fn set_endpoint_dir_for_testing(dir: Option<PathBuf>) {
    *ENDPOINT_DIR_OVERRIDE
        .lock()
        .expect("endpoint override lock") = dir;
}

/// The parity report; empty means every human-reachable action is covered
/// by an agent command or an explicit replacement.
#[doc(hidden)]
pub fn parity_violations_for_testing(cx: &App) -> Vec<String> {
    parity_violations(cx)
}

/// The action surface the parity check accounts for (workspace namespace
/// plus the cross-namespace actions the menus/keymap actually reference).
#[doc(hidden)]
pub fn reachable_actions_for_testing(cx: &App) -> Vec<&'static str> {
    reachable_actions(cx)
}

/// The derived third-party action set, for the test that pins it against the
/// expected cross-namespace whitelist.
#[doc(hidden)]
pub fn cross_namespace_actions_for_testing(cx: &App) -> Vec<&'static str> {
    referenced_cross_namespace_actions(cx)
}

/// The generated `docs/agent-commands.md` content for the snapshot test.
#[doc(hidden)]
pub fn render_docs_for_testing(reachable: &[&'static str]) -> String {
    render_docs(reachable)
}

/// Run one command against the workspace exactly as the server would.
#[doc(hidden)]
pub fn execute_for_testing(
    this: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    command: &str,
    args: &Value,
) -> Outcome {
    execute(this, window, cx, command, args)
}

/// The client's remote round trip, for the loopback e2e test.
#[doc(hidden)]
pub fn run_remote_for_testing(command: &str, raw: &[String]) -> Result<Value, String> {
    client::run_remote(command, raw)
}

/// Parse one command's raw CLI arguments exactly as the client would, for
/// the parser tests (numeric-looking free text must stay a string).
#[doc(hidden)]
pub fn parse_args_for_testing(command: &str, raw: &[String]) -> Result<Value, String> {
    client::parse_command_args_for_testing(command, raw)
}
