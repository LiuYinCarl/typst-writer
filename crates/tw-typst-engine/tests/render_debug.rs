//! Diagnostic: render the default demo document and dump the first page to
//! a PNG so rendering issues can be told apart from UI display issues.

use std::time::Duration;

use tw_typst_engine::{Engine, EngineConfig};

#[test]
#[allow(clippy::print_stdout)]
fn dump_first_page_png() {
    let out = std::env::var("TW_RENDER_DUMP").unwrap_or_else(|_| "/tmp/tw-page0.png".to_string());
    let doc = "= 你好，typst-writer\n\n这是一个 *Typst* 编辑器。\n\n数学符号测试：$alpha + beta = gamma$\n\n#set page(width: 10cm, height: auto)\n随便写点什么，右边会实时预览。";

    let engine = Engine::new(EngineConfig::default()).unwrap();
    engine.submit(doc.to_string());
    let output = engine.compile_blocking(Duration::from_secs(30)).unwrap();
    assert!(!output.pages.is_empty());

    let page = &output.pages[0];
    let mut pixmap = tiny_skia::Pixmap::new(page.width_px, page.height_px).unwrap();
    let (src_pixels, _) = page.rgba.as_chunks::<4>();
    for (dst, src) in pixmap.pixels_mut().iter_mut().zip(src_pixels) {
        // Engine emits premultiplied RGBA8; Pixmap wants premultiplied RGBA.
        let c = tiny_skia::ColorU8::from_rgba(src[0], src[1], src[2], src[3]);
        *dst = c.premultiply();
    }
    pixmap.save_png(&out).unwrap();
    let _ = (page.width_px, page.height_px);
}
