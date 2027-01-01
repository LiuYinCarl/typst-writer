//! The agent client side: parse `typst-writer agent <命令> [参数]`, talk to
//! the running instance over the loopback endpoint, print the JSON reply.
//! `agent compile` is the one headless command -- it never needs the GUI
//! and is served by the engine directly.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::COMMANDS;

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
        let args = def
            .args
            .iter()
            .map(|a| {
                if a.takes_value {
                    format!(
                        "--{} <值>{}",
                        a.name,
                        if a.required { "" } else { "（可选）" }
                    )
                } else {
                    format!("--{}", a.name)
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        out.push_str(&format!(
            "  {:<18} {:<44} {}\n",
            def.name,
            if args.is_empty() { "—" } else { &args },
            def.summary
        ));
    }
    out.push_str(
        "  <通用动作名>        菜单/快捷键里的任意动作按 kebab 名分发（如 toggle-bold）\n\n",
    );
    out.push_str("无头命令：\n  compile <输入.typ> [--out <out.pdf>] [--png-dir <目录>]  编译并导出，无需实例\n\n");
    out.push_str("完整参考：docs/agent-commands.md\n");
    out
}

/// Parse `--flag value` / `--flag` pairs into the args object the server
/// expects. Unknown flags are an error; known-but-valueless flags are
/// booleans.
fn parse_args(command_args: &[super::ArgDef], raw: &[String]) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    let mut index = 0;
    while index < raw.len() {
        let token = &raw[index];
        let Some(flag) = token.strip_prefix("--") else {
            return Err(format!(
                "无法识别的位置参数 `{token}`（本命令只接受 --flag）"
            ));
        };
        let def = command_args
            .iter()
            .find(|def| def.name == flag)
            .ok_or_else(|| format!("命令不接受 `--{flag}`"))?;
        if !def.takes_value {
            out.insert(flag.to_owned(), Value::Bool(true));
            index += 1;
            continue;
        }
        let value = raw
            .get(index + 1)
            .ok_or_else(|| format!("--{flag} 需要一个值"))?;
        // 能解析成小整数且不含换行按数字（--line/--limit/--timeout），
        // 否则一律按字符串（--text 等自由文本不受影响）。
        let numeric = value
            .parse::<u64>()
            .ok()
            .filter(|_| value.len() <= 10 && !value.contains('\n'));
        out.insert(
            flag.to_owned(),
            numeric
                .map(Value::from)
                .unwrap_or_else(|| Value::String(value.clone())),
        );
        index += 2;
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
    let file = raw.iter().position(|flag| flag == "--file");
    let Some(position) = file else {
        return Ok(raw.to_vec());
    };
    let path = raw.get(position + 1).ok_or("--file 需要一个路径")?.clone();
    let rest = raw
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != position && *index != position + 1)
        .map(|(_, value)| value.clone())
        .collect::<Vec<_>>();
    if rest.iter().any(|flag| flag == "--text") {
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
                let _ = std::fs::remove_file(&endpoint_path);
                return Err(format!(
                    "连接 127.0.0.1:{port} 失败（实例未运行？）：{error}"
                ));
            }
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(180)))
        .map_err(|error| format!("设置读超时失败：{error}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(|error| format!("设置写超时失败：{error}"))?;

    let request = json!({ "token": token, "command": command, "args": args });
    writeln!(stream, "{request}").map_err(|error| format!("发送失败：{error}"))?;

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

    let engine = match tw_typst_engine::Engine::new(tw_typst_engine::EngineConfig::default()) {
        Ok(engine) => engine,
        Err(error) => {
            print_line(&error_json(&format!("引擎初始化失败：{error}")));
            return 1;
        }
    };
    engine.submit(source);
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
