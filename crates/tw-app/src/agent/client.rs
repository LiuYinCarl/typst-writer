//! The agent client side: parse `typst-writer agent <命令> [参数]`, talk to
//! the running instance over the loopback endpoint, print the JSON reply.
//! `agent compile` is the one headless command -- it never needs the GUI
//! and is served by the engine directly.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{ArgDef, ArgKind, COMMANDS, HEADLESS_COMMANDS, MAX_LINE_BYTES, args_usage};

/// Exit codes: 0 = the command ran, 1 = error (also reflected in the JSON).
pub fn run_client(args: &[String]) -> i32 {
    // The CLI prints its replies by design; the workspace lint denies
    // printing in library code, not in this entry point.
    #[allow(clippy::print_stdout)]
    fn print_line(text: &str) {
        println!("{text}");
    }
    #[allow(clippy::print_stdout)]
    fn print_raw(text: &str) {
        print!("{text}");
    }

    match args.first().map(String::as_str) {
        None | Some("help") => {
            print_line(&help_text());
            0
        }
        Some("compile") => run_headless_compile(&args[1..]),
        Some(command) => {
            let raw = command == "text" && args[1..].iter().any(|flag| flag == "--raw");
            match prepare_args(command, &args[1..])
                .and_then(|prepared| run_remote(command, &prepared))
            {
                Ok(reply) => {
                    if raw {
                        // `agent text --raw` prints the buffer verbatim for
                        // piping; the JSON envelope stays available without
                        // the flag.
                        match reply["result"]["text"].as_str() {
                            Some(text) => print_raw(text),
                            None => print_line(&reply.to_string()),
                        }
                    } else {
                        print_line(&reply.to_string());
                    }
                    let ok = reply.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    if ok { 0 } else { 1 }
                }
                Err(message) => {
                    print_line(&error_json(&message));
                    1
                }
            }
        }
    }
}

fn help_text() -> String {
    let mut out = String::new();
    out.push_str("用法：typst-writer agent <命令> [参数]\n\n");
    out.push_str("参数化与读取命令（需应用在运行）：\n");
    for def in COMMANDS {
        let args = args_usage(def.args);
        out.push_str(&format!(
            "  {:<18} {:<44} {}\n",
            def.name, args, def.summary
        ));
    }
    out.push_str(
        "  <通用动作名>        菜单/快捷键里的任意动作按 kebab 名分发（如 toggle-bold）\n\n",
    );
    out.push_str("无头命令（不需要运行中的实例）：\n");
    for def in HEADLESS_COMMANDS {
        out.push_str(&format!(
            "  {:<18} {:<44} {}\n",
            def.name, def.usage, def.summary
        ));
    }
    out.push_str(
        "\n说明：\n\
         - 带值参数支持 `--flag value` 与 `--flag=value`；值以 `--` 开头时必须用后者。布尔 flag 不带值。\n\
         - 仅标注为 <非负整数> 的参数按数字解析，其余（含 --text 123、--hex 123456、--to 123）保持字符串；非法数字直接报错。\n\
         - set-text 的 --text 与 --file 二选一，至少给一个。\n\
         - text --raw 是 JSON 信封的例外：客户端原样打印缓冲文本便于管道。\n\
         - export-pdf / export-png 是异步命令：客户端等待并打印写盘完成后的真实成功/失败 JSON。\n\n",
    );
    out.push_str("完整参考：docs/agent-commands.md\n");
    out
}

/// Parse `--flag value`, `--flag=value` and boolean `--flag` tokens into the
/// args object the server expects. Unknown flags are an error; a value flag
/// followed by another `--…` token is a missing value, not a swallowed flag.
fn parse_args(command_args: &[ArgDef], raw: &[String]) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    let mut index = 0;
    while index < raw.len() {
        let token = &raw[index];
        let Some(body) = token.strip_prefix("--") else {
            return Err(format!(
                "无法识别的位置参数 `{token}`（本命令只接受 --flag）"
            ));
        };
        let (flag, inline_value) = match body.split_once('=') {
            Some((flag, value)) => (flag, Some(value)),
            None => (body, None),
        };
        if flag.is_empty() {
            return Err("无法识别的参数 `--`".to_owned());
        }
        let def = command_args
            .iter()
            .find(|def| def.name == flag)
            .ok_or_else(|| format!("命令不接受 `--{flag}`"))?;
        if !def.kind.takes_value() {
            if inline_value.is_some() {
                return Err(format!("--{flag} 是布尔开关，不接受值"));
            }
            out.insert(flag.to_owned(), Value::Bool(true));
            index += 1;
            continue;
        }
        let (value, consumed) = match inline_value {
            Some(value) => (value.to_owned(), 1),
            None => {
                let Some(value) = raw.get(index + 1) else {
                    return Err(format!("--{flag} 需要一个值（可写成 --{flag}=<值>）"));
                };
                if value.starts_with("--") {
                    return Err(format!(
                        "--{flag} 缺少值（下一个参数 `{value}` 看起来是另一个选项；值以 -- 开头时请写成 --{flag}=<值>）"
                    ));
                }
                (value.clone(), 2)
            }
        };
        let parsed = match def.kind {
            ArgKind::U64 => {
                let number = value
                    .parse::<u64>()
                    .map_err(|_| format!("--{flag} 需要非负整数，收到 `{value}`"))?;
                Value::from(number)
            }
            ArgKind::String | ArgKind::Path => Value::String(value),
            ArgKind::Bool => unreachable!("bool flags are handled above"),
        };
        out.insert(flag.to_owned(), parsed);
        index += consumed;
    }
    for def in command_args {
        if def.required && !out.contains_key(def.name) {
            return Err(format!("缺少 --{} 参数", def.name));
        }
    }
    Ok(Value::Object(out))
}

/// Client-side preprocessing of the raw flag list. `set-text --file` reads
/// the file here so large documents never traverse the command line.
fn prepare_args(command: &str, raw: &[String]) -> Result<Vec<String>, String> {
    if command != "set-text" {
        return Ok(raw.to_vec());
    }
    let file = raw
        .iter()
        .position(|flag| flag == "--file" || flag.starts_with("--file="));
    let Some(position) = file else {
        return Ok(raw.to_vec());
    };
    let (path, consumed) = match raw[position].strip_prefix("--file=") {
        Some(value) => (value.to_owned(), 1),
        None => (
            raw.get(position + 1).ok_or("--file 需要一个路径")?.clone(),
            2,
        ),
    };
    let rest = raw
        .iter()
        .enumerate()
        .filter(|(index, _)| *index < position || *index >= position + consumed)
        .map(|(_, value)| value.clone())
        .collect::<Vec<_>>();
    if rest
        .iter()
        .any(|flag| flag == "--text" || flag.starts_with("--text="))
    {
        return Err("--text 与 --file 二选一".to_owned());
    }
    let content =
        std::fs::read_to_string(&path).map_err(|error| format!("读取 {} 失败：{error}", path))?;
    let mut prepared = vec!["--text".to_owned(), content];
    prepared.extend(rest);
    Ok(prepared)
}

pub(super) fn run_remote(command: &str, raw: &[String]) -> Result<Value, String> {
    let args = match COMMANDS.iter().find(|def| def.name == command) {
        Some(def) => parse_args(def.args, raw)?,
        None if raw.is_empty() => json!({}),
        None => return Err(format!("`{command}` 不接受参数（它按通用动作分发）")),
    };
    if command == "set-text" && !args.get("text").is_some_and(Value::is_string) {
        return Err("set-text 需要 --text <内容> 或 --file <路径> 至少其一".to_owned());
    }

    let request = json!({ "token": "", "command": command, "args": args });
    let request_bytes = request.to_string().len();
    if request_bytes + 64 > MAX_LINE_BYTES {
        return Err(format!(
            "请求为 {} 字节，超过单行 {} 字节上限；请拆分内容后再发送（协议不支持更大的单条请求）",
            request_bytes, MAX_LINE_BYTES
        ));
    }

    let endpoint_path = super::endpoint_path().ok_or("无应用数据目录，实例端点不可用")?;
    let endpoint = std::fs::read_to_string(&endpoint_path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .ok_or_else(|| {
            format!(
                "实例未运行（端点文件缺失或损坏：{}）；先 `typst-writer` 启动应用",
                endpoint_path.display()
            )
        })?;
    let port = endpoint
        .get("port")
        .and_then(Value::as_u64)
        .ok_or("端点文件缺 port")? as u16;
    let token = endpoint
        .get("token")
        .and_then(Value::as_str)
        .ok_or("端点文件缺 token")?
        .to_owned();

    // A just-started instance may not have bound the port yet; retry for a
    // moment before concluding the instance is gone.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut stream = loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => break stream,
            Err(error) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(200));
                let _ = error;
            }
            Err(error) => {
                // Do not delete the endpoint file here: another instance may
                // have replaced it after we read it, and even a stale file is
                // the only clue the user has about which process to inspect.
                return Err(format!(
                    "连接 127.0.0.1:{port} 失败（实例未运行，或端点文件 {} 已过期）：{error}",
                    endpoint_path.display()
                ));
            }
        }
    };
    let request = json!({ "token": token, "command": command, "args": args });
    let line = request.to_string();
    if line.len() > MAX_LINE_BYTES {
        return Err(format!(
            "请求为 {} 字节，超过单行 {} 字节上限；请拆分内容后再发送（协议不支持更大的单条请求）",
            line.len(),
            MAX_LINE_BYTES
        ));
    }
    stream
        .set_read_timeout(Some(super::CLIENT_READ_TIMEOUT))
        .map_err(|error| format!("设置读超时失败：{error}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(|error| format!("设置写超时失败：{error}"))?;

    writeln!(stream, "{line}").map_err(|error| format!("发送失败：{error}"))?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|error| format!("读取回复失败：{error}"))?;
    serde_json::from_str(&line).map_err(|error| format!("回复不是合法 JSON：{error}"))
}

/// The headless compile: engine in, PDF or per-page PNG out, no GUI, no
/// running instance. Compilation diagnostics surface as the reply JSON.
/// The headless compile as the tests drive it, without a process.
#[doc(hidden)]
pub fn run_headless_compile_for_testing(args: &[String]) -> i32 {
    run_headless_compile(args)
}

fn run_headless_compile(args: &[String]) -> i32 {
    #[allow(clippy::print_stdout)]
    fn print_line(text: &str) {
        println!("{text}");
    }

    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut png_dir: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--out" => match args.get(index + 1) {
                Some(value) => {
                    out = Some(PathBuf::from(value));
                    index += 2;
                }
                None => {
                    print_line(&error_json("--out 需要一个路径"));
                    return 1;
                }
            },
            "--png-dir" => match args.get(index + 1) {
                Some(value) => {
                    png_dir = Some(PathBuf::from(value));
                    index += 2;
                }
                None => {
                    print_line(&error_json("--png-dir 需要一个目录"));
                    return 1;
                }
            },
            other if !other.starts_with("--") => {
                input = Some(PathBuf::from(other));
                index += 1;
            }
            other => {
                print_line(&error_json(&format!("未知参数 `{other}`")));
                return 1;
            }
        }
    }
    let Some(input) = input else {
        print_line(&error_json("compile 需要一个输入 .typ 文件"));
        return 1;
    };
    // The headless compiler is the Typst engine; a Markdown source has no
    // meaning here (the GUI renders Markdown directly instead).
    if crate::workspace::DocumentKind::of(Some(&input)) == crate::workspace::DocumentKind::Markdown
    {
        print_line(&error_json(&format!(
            "{} 是 Markdown 文档；agent compile 只编译 Typst 源",
            input.display()
        )));
        return 1;
    }
    if out.is_none() && png_dir.is_none() {
        print_line(&error_json(
            "compile 需要 --out <pdf> 或 --png-dir <目录> 至少其一",
        ));
        return 1;
    }
    let source = match std::fs::read_to_string(&input) {
        Ok(source) => source,
        Err(error) => {
            print_line(&error_json(&format!(
                "读取 {} 失败：{error}",
                input.display()
            )));
            return 1;
        }
    };

    // Resolve includes, imports, images and other relative resources against
    // the input file's directory, exactly like an interactive compile of the
    // same document. Without a root the engine reports every non-main file
    // request as missing even though the file is right next to the input.
    let absolute_input = std::path::absolute(&input).unwrap_or_else(|_| input.clone());
    let root_dir = absolute_input
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(std::path::Path::to_path_buf);
    let entry_path = absolute_input.file_name().map(std::path::PathBuf::from);
    let config = tw_typst_engine::EngineConfig {
        root_dir: root_dir.clone(),
        ..Default::default()
    };
    let engine = match tw_typst_engine::Engine::new(config) {
        Ok(engine) => engine,
        Err(error) => {
            print_line(&error_json(&format!("引擎初始化失败：{error}")));
            return 1;
        }
    };
    // Root and entry location travel with the source: the entry's own
    // directory is the project root, so relative include/import/image
    // requests resolve exactly as they do in the interactive workspace.
    let submit = engine.submit_with_options(
        source,
        tw_typst_engine::SubmitOptions {
            buffers: Vec::new(),
            root_dir,
            entry_path,
        },
    );
    if let Err(error) = submit {
        print_line(&error_json(&format!("提交编译失败：{error}")));
        return 1;
    }
    let output = match engine.compile_blocking(Duration::from_secs(600)) {
        Ok(output) => output,
        Err(error) => {
            print_line(&error_json(&format!("编译失败：{error}")));
            return 1;
        }
    };
    let errors: Vec<Value> = output
        .diagnostics
        .iter()
        .filter(|d| d.severity == tw_typst_engine::Severity::Error)
        .map(|d| {
            json!({
                "message": d.message,
                "file": d.file,
                "range": d.range.clone().map(|range| json!({ "start": range.start, "end": range.end })),
            })
        })
        .collect();
    if !errors.is_empty() {
        print_line(&json!({ "ok": false, "error": "编译错误", "diagnostics": errors }).to_string());
        return 1;
    }

    let mut written = serde_json::Map::new();
    if let Some(out) = out {
        match engine.export_pdf(Duration::from_secs(60)) {
            Ok(pdf) => match tw_text::atomic_write(&out, &pdf) {
                Ok(()) => {
                    written.insert("pdf".to_owned(), json!(out));
                }
                Err(error) => {
                    print_line(&error_json(&format!("写 PDF 失败：{error}")));
                    return 1;
                }
            },
            Err(error) => {
                print_line(&error_json(&format!("导出 PDF 失败：{error}")));
                return 1;
            }
        }
    }
    if let Some(dir) = png_dir {
        if let Err(error) = std::fs::create_dir_all(&dir) {
            print_line(&error_json(&format!("建目录失败：{error}")));
            return 1;
        }
        let document = input
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned());
        let document = document.as_deref().map(std::path::Path::new);
        let total = output.pages.len();
        for (index, page) in output.pages.iter().enumerate() {
            let name = crate::export::png_file_stem(document, index, total);
            let bytes = match crate::export::png_bytes(page) {
                Ok(bytes) => bytes,
                Err(error) => {
                    print_line(&error_json(&format!(
                        "第 {} 页编码失败：{error}",
                        index + 1
                    )));
                    return 1;
                }
            };
            let path = dir.join(name);
            if let Err(error) = tw_text::atomic_write(&path, &bytes) {
                print_line(&error_json(&format!("写 {} 失败：{error}", path.display())));
                return 1;
            }
        }
        written.insert("png_dir".to_owned(), json!(dir));
        written.insert("pages".to_owned(), json!(total));
    }
    print_line(&json!({ "ok": true, "result": Value::Object(written) }).to_string());
    0
}

fn error_json(message: &str) -> String {
    json!({ "ok": false, "error": message }).to_string()
}

/// Parse one command's raw arguments exactly as the client does, for the
/// parser tests behind the agent integration suite.
pub(super) fn parse_command_args_for_testing(
    command: &str,
    raw: &[String],
) -> Result<Value, String> {
    let def = COMMANDS
        .iter()
        .find(|def| def.name == command)
        .ok_or_else(|| format!("`{command}` 不在参数化命令表中"))?;
    parse_args(def.args, raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(command: &str, raw: &[&str]) -> Result<Value, String> {
        parse_command_args_for_testing(
            command,
            &raw.iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn numeric_looking_text_stays_a_string() {
        let args = parse("set-text", &["--text", "123"]).expect("parse");
        assert_eq!(args["text"], json!("123"));
        let args = parse("insert-text", &["--text", "123"]).expect("parse");
        assert_eq!(args["text"], json!("123"));
        let args = parse("text-color", &["--hex", "123456"]).expect("parse");
        assert_eq!(args["hex"], json!("123456"));
        let args = parse("rename", &["--from", "a.typ", "--to", "123"]).expect("parse");
        assert_eq!(args["to"], json!("123"));
        let args = parse("goto-line", &["--line", "12"]).expect("parse");
        assert_eq!(args["line"], json!(12));
    }

    #[test]
    fn numeric_arguments_reject_garbage_instead_of_defaulting() {
        let error = parse("goto-line", &["--line", "abc"]).expect_err("garbage rejects");
        assert!(error.contains("非负整数"), "{error}");
        let error = parse("goto-line", &["--line", "12.5"]).expect_err("fraction rejects");
        assert!(error.contains("非负整数"), "{error}");
        let error = parse("goto-line", &["--line", "-1"]).expect_err("negative rejects");
        assert!(error.contains("非负整数"), "{error}");
        let error = parse("symbol-search", &["--query", "x", "--limit", "many"])
            .expect_err("garbage limit rejects");
        assert!(error.contains("--limit"), "{error}");
    }

    #[test]
    fn flag_equals_value_is_supported_and_missing_values_are_refused() {
        let args = parse("goto-line", &["--line=7"]).expect("equals form");
        assert_eq!(args["line"], json!(7));
        let args = parse("text-color", &["--hex=ff5500"]).expect("equals form");
        assert_eq!(args["hex"], json!("ff5500"));

        let error = parse("set-text", &["--text", "--file", "x.typ"]).expect_err("missing value");
        assert!(error.contains("缺少值"), "{error}");
        let error = parse("goto-line", &["--line"]).expect_err("missing value");
        assert!(error.contains("需要一个值"), "{error}");
        let error = parse("delete", &["--path=x", "--recursive=true"]).expect_err("bool value");
        assert!(error.contains("不接受值"), "{error}");
    }

    #[test]
    fn set_text_file_accepts_the_equals_form_and_reads_the_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("body.txt");
        std::fs::write(&path, "123").expect("write");
        let raw = vec![format!("--file={}", path.display())];
        let prepared = prepare_args("set-text", &raw).expect("prepared");
        assert_eq!(prepared, vec!["--text".to_owned(), "123".to_owned()]);
        let error = prepare_args(
            "set-text",
            &[
                "--file".to_owned(),
                path.display().to_string(),
                "--text=hi".to_owned(),
            ],
        )
        .expect_err("text and file conflict");
        assert!(error.contains("二选一"), "{error}");
    }

    #[test]
    fn set_text_needs_text_or_file_before_any_transport() {
        let error = run_remote("set-text", &[]).expect_err("neither text nor file");
        assert!(error.contains("至少其一"), "{error}");
    }

    #[test]
    fn client_timeout_covers_the_server_reply_timeout() {
        assert!(super::super::CLIENT_READ_TIMEOUT >= super::super::SERVER_REPLY_TIMEOUT);
        assert!(
            super::super::SERVER_REPLY_TIMEOUT.as_secs() > super::super::MAX_COMMAND_TIMEOUT_SECS
        );
    }

    #[test]
    fn help_mentions_every_command_and_every_headless_command() {
        let help = help_text();
        for def in COMMANDS {
            assert!(help.contains(def.name), "help misses {}", def.name);
            assert!(
                help.contains(def.summary),
                "help misses summary for {}",
                def.name
            );
        }
        for def in HEADLESS_COMMANDS {
            assert!(help.contains(def.name), "help misses {}", def.name);
            assert!(
                help.contains(def.usage),
                "help misses usage for {}",
                def.name
            );
        }
        assert!(help.contains("--raw"));
        assert!(help.contains("set-text"));
    }
}
