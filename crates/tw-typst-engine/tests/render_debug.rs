//! Diagnostic: render the default demo document and dump the first page to
//! a PNG so rendering issues can be told apart from UI display issues.
//!
//! Not a regression test: it writes a file on every run, so it only runs on
//! request:
//!
//! ```sh
//! cargo test -p tw-typst-engine --test render_debug -- --ignored
//! ```
//!
//! `TW_RENDER_DUMP` names the output file (`/tmp/tw-page0.png` by default).

use std::time::Duration;

use tw_typst_engine::{Engine, EngineConfig};

#[test]
#[ignore = "diagnostic dump that writes a PNG; see the module docs"]
fn dump_first_page_png() {
    let out = std::env::var("TW_RENDER_DUMP").unwrap_or_else(|_| "/tmp/tw-page0.png".to_string());
    let doc = "= 你好，typst-writer\n\n这是一个 *Typst* 编辑器。\n\n数学符号测试：$alpha + beta = gamma$\n\n#set page(width: 10cm, height: auto)\n随便写点什么，右边会实时预览。";

    let engine = Engine::new(EngineConfig::default()).unwrap();
    engine.submit(doc.to_string());
    let output = engine.compile_blocking(Duration::from_secs(30)).unwrap();
    assert!(!output.pages.is_empty());

    let page = &output.pages[0];
    let mut pixmap = tiny_skia::Pixmap::new(page.width_px, page.height_px).unwrap();
    // The page is typst-render's pixmap data, already premultiplied RGBA8
    // in the layout `Pixmap` stores, so it is copied as it is.
    pixmap.data_mut().copy_from_slice(&page.rgba);
    pixmap.save_png(&out).unwrap();
}
