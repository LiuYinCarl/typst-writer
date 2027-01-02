//! Export commands: PDF bytes handed to a save prompt, PNG pages written
//! into a user-chosen directory, and the HTML export gate. Like the
//! preview, every export compiles the current entry first.

use super::*;
use crate::export;

/// The file name exported PNG pages take: the pinned entry when one is set,
/// the focused document otherwise.
fn png_naming_path(pinned: Option<&Path>, focused: Option<&Path>) -> Option<PathBuf> {
    pinned.or(focused).map(Path::to_path_buf)
}

impl WorkspaceView {
    pub fn handle_export_pdf(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        // The export pipeline is the Typst compiler; a Markdown entry has
        // no pages to render and never reaches the engine.
        if self.entry_kind() == DocumentKind::Markdown {
            self.show_command_notice("Markdown 文档暂不支持导出 PDF", NoticeKind::Info, cx);
            return;
        }
        // Export must reflect the current preview entry even when automatic
        // preview compilation is paused, so the exported document is the one
        // the user has been looking at.
        self.submit_entry(cx);
        let engine = Arc::clone(&self.engine);
        let task = cx.background_spawn(async move { engine.export_pdf(Duration::from_secs(10)) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(bytes) => {
                    this.pending_pdf = Some(bytes);
                    cx.notify();
                }
                Err(EngineError::Timeout) => {
                    this.show_command_notice("导出超时", NoticeKind::Error, cx);
                }
                Err(e) => {
                    this.show_command_notice(format!("导出失败：{e}"), NoticeKind::Error, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Export every compiled page as a PNG file into a user-chosen folder.
    /// Compiles the editor snapshot first, so exports always reflect the
    /// current source even when live preview is paused.
    /// The agent CLI's PNG export: no dialog, no prompt. Refuses (as the
    /// JSON reply) when a target name exists and `overwrite` is false;
    /// writes directly otherwise. The reply is sent when the background
    /// write finishes.
    pub(crate) fn export_png_to_directory_for_agent(
        &mut self,
        dir: PathBuf,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) -> futures::channel::oneshot::Receiver<serde_json::Value> {
        let (sender, receiver) = futures::channel::oneshot::channel();
        if self.entry_kind() == DocumentKind::Markdown {
            let _ = sender.send(serde_json::json!({
                "ok": false,
                "error": "Markdown 文档暂不支持导出 PNG",
            }));
            return receiver;
        }
        let document = self.export_naming_path();
        let engine = Arc::clone(&self.engine);
        // Like the PDF path, PNG export follows the preview entry so the
        // exported pages match what the preview shows.
        self.submit_entry(cx);
        let task = cx.background_spawn(async move {
            let output = engine
                .compile_blocking(Duration::from_secs(30))
                .map_err(|error| format!("编译失败：{error}"))?;
            if output
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error)
            {
                return Err("存在编译错误，无法导出 PNG".to_owned());
            }
            let total = output.pages.len();
            let mut pages = Vec::with_capacity(total);
            for (index, page) in output.pages.iter().enumerate() {
                let path = dir.join(export::png_file_stem(document.as_deref(), index, total));
                let bytes = export::png_bytes(page)?;
                pages.push((path, bytes));
            }
            let taken: Vec<String> = pages
                .iter()
                .filter(|(path, _)| path.exists())
                .map(|(path, _)| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.to_string_lossy().into_owned())
                })
                .collect();
            if !overwrite && !taken.is_empty() {
                return Err(format!(
                    "目标目录已有同名 PNG（{}）；加 --overwrite 覆盖",
                    taken.join("、")
                ));
            }
            let mut written = 0usize;
            for (path, bytes) in &pages {
                std::fs::write(path, bytes)
                    .map_err(|error| format!("{}：{error}", path.display()))?;
                written += 1;
            }
            Ok(serde_json::json!({ "written": written, "dir": dir }))
        });
        cx.spawn(async move |_, _| {
            let value = match task.await {
                Ok(value) => serde_json::json!({ "ok": true, "result": value }),
                Err(error) => serde_json::json!({ "ok": false, "error": error }),
            };
            let _ = sender.send(value);
        })
        .detach();
        receiver
    }

    pub fn handle_export_png(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if self.entry_kind() == DocumentKind::Markdown {
            self.show_command_notice("Markdown 文档暂不支持导出 PNG", NoticeKind::Info, cx);
            return;
        }
        let task = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(dirs))) = task.await else {
                return;
            };
            let Some(dir) = dirs.into_iter().next() else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.export_png_to_directory(dir, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn export_png_to_directory(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let document = self.export_naming_path();
        let engine = Arc::clone(&self.engine);
        // Like the PDF path, PNG export follows the preview entry so the
        // exported pages match what the preview shows.
        self.submit_entry(cx);
        let task = cx.background_spawn(async move {
            let output = engine
                .compile_blocking(Duration::from_secs(30))
                .map_err(|error| format!("编译失败：{error}"))?;
            if output
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error)
            {
                return Err("存在编译错误，无法导出 PNG".to_string());
            }
            // Encoding stays off the UI thread; large documents must not
            // freeze the window. The writes wait for the overwrite check
            // (`write_png_pages`), which needs the target names.
            let total = output.pages.len();
            let mut pages = Vec::with_capacity(total);
            for (index, page) in output.pages.iter().enumerate() {
                let path = dir.join(export::png_file_stem(document.as_deref(), index, total));
                let bytes = export::png_bytes(page)?;
                pages.push((path, bytes));
            }
            Ok::<Vec<(PathBuf, Vec<u8>)>, String>(pages)
        });
        cx.spawn_in(window, async move |this, cx| {
            let pages = task.await;
            this.update_in(cx, |this, window, cx| match pages {
                Ok(pages) => this.write_png_pages(pages, window, cx),
                Err(e) => {
                    this.show_command_notice(format!("PNG 导出失败：{e}"), NoticeKind::Error, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Write the encoded pages, asking first when a target name already
    /// holds a file: replacing an earlier export is a loss the user has to
    /// accept. An empty directory writes without a question.
    fn write_png_pages(
        &mut self,
        pages: Vec<(PathBuf, Vec<u8>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let taken: Vec<String> = pages
            .iter()
            .filter(|(path, _)| path.exists())
            .map(|(path, _)| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string_lossy().into_owned())
            })
            .collect();
        if taken.is_empty() {
            self.spawn_png_write(pages, window, cx);
            return;
        }
        let prompt = window.prompt(
            PromptLevel::Warning,
            "目标目录已有同名 PNG",
            Some(&format!("「{}」将被覆盖。", taken.join("、"))),
            &[PromptButton::ok("覆盖"), PromptButton::cancel("取消")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = prompt.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match choice {
                0 => this.spawn_png_write(pages, window, cx),
                _ => {
                    this.show_command_notice("已取消 PNG 导出", NoticeKind::Info, cx);
                    this.focus_editor(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Write the encoded pages on a background thread and report the count.
    fn spawn_png_write(
        &mut self,
        pages: Vec<(PathBuf, Vec<u8>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = cx.background_spawn(async move {
            for (path, bytes) in &pages {
                std::fs::write(path, bytes)
                    .map_err(|error| format!("{}：{error}", path.display()))?;
            }
            Ok::<usize, String>(pages.len())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, _window, cx| match result {
                Ok(count) => {
                    this.show_command_notice(
                        format!("已导出 {count} 页 PNG"),
                        NoticeKind::Info,
                        cx,
                    );
                }
                Err(e) => {
                    this.show_command_notice(format!("PNG 导出失败：{e}"), NoticeKind::Error, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    #[doc(hidden)]
    pub fn export_png_to_directory_for_testing(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.export_png_to_directory(dir, window, cx);
    }

    /// The file name exported PNG pages are derived from: the pinned preview
    /// entry when one is set (its tab's path or the detached pin's), the
    /// focused document otherwise. Both export entry points use this one
    /// source so the dialog and agent paths name their files identically.
    fn export_naming_path(&self) -> Option<PathBuf> {
        png_naming_path(
            self.pinned_entry.as_deref(),
            self.focus_doc().file_path.as_deref(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_names_come_from_the_pinned_entry_then_the_focused_document() {
        let pinned = Path::new("/docs/chapter.typ");
        let focused = Path::new("/docs/main.typ");
        assert_eq!(
            png_naming_path(Some(pinned), Some(focused)),
            Some(PathBuf::from("/docs/chapter.typ")),
            "a pin outranks the focused tab for both export entry points"
        );
        assert_eq!(
            png_naming_path(None, Some(focused)),
            Some(PathBuf::from("/docs/main.typ"))
        );
        assert_eq!(png_naming_path(None, None), None);
    }
}
