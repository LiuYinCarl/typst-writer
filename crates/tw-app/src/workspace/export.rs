//! Export commands: PDF bytes handed to a save prompt, PNG pages written
//! into a user-chosen directory, and the HTML export gate. Like the
//! preview, every export compiles the current entry first.

use super::*;
use crate::export;

impl WorkspaceView {
    pub fn handle_export_pdf(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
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
    pub fn handle_export_png(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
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
        let document = self.focus_doc().file_path.clone();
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
            // Encoding and disk writes stay off the UI thread; large
            // documents must not freeze the window.
            let total = output.pages.len();
            for (index, page) in output.pages.iter().enumerate() {
                let path = dir.join(export::png_file_stem(document.as_deref(), index, total));
                let bytes = export::png_bytes(page)?;
                std::fs::write(&path, bytes)
                    .map_err(|error| format!("{}：{error}", path.display()))?;
            }
            Ok::<usize, String>(total)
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

    /// Export the document as a standalone HTML file. HTML export is gated
    /// upstream (see `export::html_export_supported`), so this currently
    /// only reports the limitation; the real path lands with engine support.
    pub fn handle_export_html(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if !export::html_export_supported() {
            self.show_command_notice("HTML 导出暂未支持", NoticeKind::Error, cx);
        }
    }
}
