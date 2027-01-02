//! Built-in document templates: a small catalog of ready-to-edit Typst
//! sources embedded into the binary.
//!
//! The catalog is consumed by [`crate::template_dialog::TemplatePicker`];
//! picking an entry yields the full source via [`content`], which the caller
//! loads into the editor.
//!
//! Wired into the app through the "File > New from Template" menu entry
//! (Shift+Cmd+N): picking an entry hands the source to
//! `workspace.load_document`.

use std::sync::Arc;
use std::time::Duration;

use gpui::RenderImage;
use tw_typst_engine::{Engine, EngineConfig};

/// One entry of the template catalog, as shown in the picker dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateMeta {
    /// Stable identifier, also the file stem of the embedded `.typ` asset.
    pub id: &'static str,
    /// Display name (Chinese).
    pub name: &'static str,
    /// One-line description of what the template is for (Chinese).
    pub description: &'static str,
}

/// The catalog, in the order the dialog lists it.
const TEMPLATES: &[TemplateMeta] = &[
    TemplateMeta {
        id: "blank",
        name: "空白文档",
        description: "A4 页面与标题占位，从零开始写任何内容",
    },
    TemplateMeta {
        id: "report",
        name: "中文报告",
        description: "封面、摘要与多级标题骨架，适合课程报告与技术文档",
    },
    TemplateMeta {
        id: "paper",
        name: "学术论文",
        description: "双栏排版、摘要关键词与章节骨架，适合投稿草稿",
    },
    TemplateMeta {
        id: "resume",
        name: "个人简历",
        description: "单页紧凑排版，教育、经历与技能分节",
    },
    TemplateMeta {
        id: "letter",
        name: "信件",
        description: "抬头、称呼、正文与落款，日期自动取当天",
    },
    TemplateMeta {
        id: "meeting-notes",
        name: "会议笔记",
        description: "主题、出席、议题与决议列表，适合周会记录",
    },
    TemplateMeta {
        id: "slides",
        name: "幻灯片",
        description: "横向页面，标题页与内容页约定，快速分享",
    },
];

/// Every built-in template, in dialog order.
pub fn all() -> &'static [TemplateMeta] {
    TEMPLATES
}

/// The embedded source of a template. Unknown ids yield an empty string;
/// callers normally pass ids taken from [`all`] (or the picker dialog), where
/// every id is guaranteed to resolve.
pub fn content(id: &str) -> &'static str {
    match id {
        "blank" => include_str!("../assets/templates/blank.typ"),
        "report" => include_str!("../assets/templates/report.typ"),
        "paper" => include_str!("../assets/templates/paper.typ"),
        "resume" => include_str!("../assets/templates/resume.typ"),
        "letter" => include_str!("../assets/templates/letter.typ"),
        "meeting-notes" => include_str!("../assets/templates/meeting-notes.typ"),
        "slides" => include_str!("../assets/templates/slides.typ"),
        _ => "",
    }
}

/// Target width of a rendered thumbnail, in bitmap pixels. The page keeps its
/// aspect ratio, so a portrait A4 page comes out about 220x311 px.
const THUMBNAIL_WIDTH_PX: f64 = 220.0;
/// Width of an A4 page in typographic points, the reference for picking the
/// render resolution. Landscape or non-A4 pages scale proportionally.
const A4_WIDTH_PT: f64 = 595.28;
/// Upper bound for the blocking compile behind a thumbnail.
const THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(60);

/// Render the first page of a template as a small preview image.
///
/// Compiles the template on a fresh engine. The engine owns a dedicated
/// compile thread (typst's comemo memoization is thread-local), so this is
/// safe to call from any thread; it blocks the caller until the page is ready.
/// All failures (engine creation, compile timeout, empty output) collapse to
/// `None`; the picker simply shows no thumbnail then.
///
/// The function blocks its caller until the page is ready. The picker's
/// opener (`WorkspaceView::open_template_picker`) runs every template through
/// this function in one background batch and writes the full thumbnail map
/// back when the batch completes, so thumbnails become visible together
/// rather than one at a time.
pub fn render_thumbnail(id: &str) -> Option<Arc<RenderImage>> {
    let source = content(id);
    if source.is_empty() {
        return None;
    }
    // Simplest scaling path: render the page directly at a low resolution
    // chosen so a typical A4-width page lands near the target width. The
    // engine scales natively, so no bitmap resampling happens here.
    let config = EngineConfig {
        pixel_per_pt: (THUMBNAIL_WIDTH_PX / A4_WIDTH_PT) as f32,
        ..EngineConfig::default()
    };
    let engine = Engine::new(config).ok()?;
    engine.submit(source.to_owned());
    let output = engine.compile_blocking(THUMBNAIL_TIMEOUT).ok()?;
    let page = output.pages.first()?;
    crate::bridge::page_to_render_image(page).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_seven_unique_ids_with_metadata() {
        assert_eq!(all().len(), 7, "the picker shows exactly the built-ins");
        let mut ids: Vec<_> = all().iter().map(|meta| meta.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all().len(), "ids must be unique");
        for meta in all() {
            assert!(!meta.name.is_empty(), "{}: name", meta.id);
            assert!(!meta.description.is_empty(), "{}: description", meta.id);
        }
    }

    #[test]
    fn every_template_is_embedded_nonempty_and_chinese() {
        for meta in all() {
            let source = content(meta.id);
            assert!(!source.is_empty(), "{}: embedded source", meta.id);
            let has_cjk = source
                .chars()
                .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
            assert!(has_cjk, "{}: should carry Chinese content", meta.id);
            // The first line is the one-line template description comment.
            let first = source.lines().next().unwrap_or("");
            assert!(
                first.trim_start().starts_with("//"),
                "{}: missing leading description comment",
                meta.id
            );
        }
    }

    #[test]
    fn no_template_imports_preview_packages() {
        for meta in all() {
            let source = content(meta.id);
            assert!(
                !source.contains("import \"@preview"),
                "{}: must not depend on preview packages (CI has no package cache)",
                meta.id
            );
            assert!(
                !source.contains("import"),
                "{}: templates use plain built-in markup only",
                meta.id
            );
        }
    }

    #[test]
    fn content_of_unknown_ids_is_empty() {
        assert_eq!(content("no-such-template"), "");
        assert_eq!(content(""), "");
    }

    /// Compile every template like the app will, asserting error-free output.
    /// Also locks in basic page geometry so a broken template cannot slip in.
    #[test]
    fn every_template_compiles_without_errors() {
        for meta in all() {
            let engine = Engine::new(EngineConfig::default()).expect("engine creation");
            engine.submit(content(meta.id).to_owned());
            let output = engine
                .compile_blocking(Duration::from_secs(60))
                .expect("compile succeeds");
            let errors: Vec<_> = output
                .diagnostics
                .iter()
                .filter(|diag| diag.severity == tw_typst_engine::Severity::Error)
                .collect();
            assert!(errors.is_empty(), "{}: {:?}", meta.id, errors);
            assert!(
                !output.pages.is_empty(),
                "{}: expected at least one page",
                meta.id
            );
            if meta.id == "slides" {
                let page = &output.pages[0];
                assert!(
                    page.width_pt > page.height_pt,
                    "slides must be landscape (flipped page)"
                );
            }
        }
    }

    #[test]
    fn thumbnail_of_blank_renders_a_small_image() {
        let image = render_thumbnail("blank").expect("blank thumbnail");
        let size = image.size(0);
        let (w, h) = (i64::from(size.width.0), i64::from(size.height.0));
        assert!(w > 0 && h > 0, "thumbnail must be non-empty");
        // Rendered at A4_WIDTH scaled to ~220 px wide; keep the assertion
        // tolerant of the engine's rounding.
        assert!(
            (200..=240).contains(&w),
            "thumbnail width {} should be near 220 px",
            w
        );
        assert!(h > w, "portrait A4 thumbnail should be taller than wide");
    }

    #[test]
    fn thumbnail_of_unknown_id_is_none() {
        assert!(render_thumbnail("no-such-template").is_none());
    }
}
