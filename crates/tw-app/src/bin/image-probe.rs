//! Image probe: display the same engine-rendered page three ways to
//! isolate preview display issues.
//!
//! Run: cargo run -p tw-app --bin image-probe

use gpui::{
    App, AppContext, Bounds, Context, ImageSource, ObjectFit, Window, WindowBounds, WindowOptions,
    div, img, prelude::*, px, size,
};
use gpui_platform::application;
use std::sync::Arc;
use std::time::Duration;

struct Probe {
    render_img: Option<Arc<gpui::RenderImage>>,
}

impl Render for Probe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .size_full()
            .bg(gpui::rgb(0xffffff))
            .flex()
            .flex_col()
            .gap_2()
            .p_2();

        if let Some(image) = self.render_img.clone() {
            // 1. w_full, like the preview pane.
            root = root.child(
                div()
                    .w_full()
                    .border_1()
                    .border_color(gpui::rgb(0xff0000))
                    .child(
                        div().w_full().bg(gpui::rgb(0xdddddd)).child(
                            img(ImageSource::Render(Arc::clone(&image)))
                                .w_full()
                                .object_fit(ObjectFit::ScaleDown),
                        ),
                    ),
            );
            // 2. explicit height + contain.
            root = root.child(
                div()
                    .w_full()
                    .h(px(300.))
                    .border_1()
                    .border_color(gpui::rgb(0x00aa00))
                    .child(
                        img(ImageSource::Render(Arc::clone(&image)))
                            .h_full()
                            .object_fit(ObjectFit::ScaleDown),
                    ),
            );
            // 3. natural size, no constraints.
            root = root.child(
                div()
                    .w_full()
                    .border_1()
                    .border_color(gpui::rgb(0x0000ff))
                    .child(img(ImageSource::Render(Arc::clone(&image)))),
            );
        } else {
            root = root.child(div().child("渲染中…"));
        }
        let _ = cx;
        root
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let engine = tw_typst_engine::Engine::new(Default::default()).unwrap();
        engine
            .submit("= 你好，typst-writer\n\n这是一个 *Typst* 编辑器。\n\n数学公式：$integral_0^oo e^(-x^2) dif x = sqrt(pi)/2 $\n\n- 列表项一\n- 列表项二\n".to_string());
        let output = engine
            .compile_blocking(Duration::from_secs(30))
            .expect("compile");
        // Same conversion as tw-app's bridge: RGBA -> BGRA -> Frame.
        let images: Vec<Arc<gpui::RenderImage>> = output
            .pages
            .iter()
            .map(|page| {
                let mut bgra = page.rgba.clone();
                let (pixels, _tail) = bgra.as_chunks_mut::<4>();
                for px_ in pixels {
                    px_.swap(0, 2);
                }
                let buffer =
                    image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::from_raw(
                        page.width_px,
                        page.height_px,
                        bgra,
                    )
                    .expect("page buffer size mismatch");
                Arc::new(gpui::RenderImage::new(vec![image::Frame::new(buffer)]))
            })
            .collect();

        let bounds = Bounds::centered(None, size(px(800.), px(1100.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Probe {
                    render_img: images.into_iter().next(),
                })
            },
        )
        .detach_and_log_err(cx);
    });
}
