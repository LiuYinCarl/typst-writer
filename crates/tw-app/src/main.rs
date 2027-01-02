//! typst-writer application entry point.
//!
//! On Windows the release binary is a console-subsystem program so the agent
//! CLI behaves like every other command-line tool in an interactive cmd or
//! PowerShell window: output is visible, the shell waits for the process and
//! its exit code is propagated. A GUI launch is handed off to a detached
//! copy of the same binary (marked with `TW_GUI_CHILD`) and the launcher exits
//! immediately, so starting the app never parks a shell or leaves a console
//! window attached to the windowed process.

/// Re-launch this binary without a console for a GUI session. Returns true
/// when the detached child was spawned; false lets the caller fall back to
/// running the GUI in this process.
#[cfg(all(windows, not(debug_assertions)))]
fn relaunch_gui_detached(args: &[String]) -> bool {
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut command = Command::new(exe);
    command
        .args(args)
        .env("TW_GUI_CHILD", "1")
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.spawn().is_ok()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `typst-writer agent <命令>` drives the running instance (or runs the
    // one headless command) and never opens a window.
    if args.first().map(String::as_str) == Some("agent") {
        tw_app::logger::init_logging();
        std::process::exit(tw_app::agent::run_client(&args[1..]));
    }
    #[cfg(all(windows, not(debug_assertions)))]
    if std::env::var_os("TW_GUI_CHILD").is_none() && relaunch_gui_detached(&args) {
        return;
    }
    tw_app::logger::init_logging();
    tw_app::run(|_cx| {});
}
