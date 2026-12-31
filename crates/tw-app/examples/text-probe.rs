//! Minimal probe: is gpui text rendering broken on this machine, or is it
//! a theme/font-family interaction in the main app?
//!
//! Built only on request (not part of `cargo build` or release artifacts).
//!
//! Run: cargo run -p tw-app --example text-probe

use gpui::{
    App, Bounds, Context, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;

struct Probe;

impl Render for Probe {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x202020))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(
                div()
                    .text_color(rgb(0xffffff))
                    .child("默认字体：Hello, 世界! 0123"),
            )
            .child(
                div()
                    .text_color(rgb(0xffffff))
                    .font_family("Helvetica Neue")
                    .child("Helvetica Neue: Hello, 世界! 0123"),
            )
            .child(
                div()
                    .text_color(rgb(0xffffff))
                    .font_family("PingFang SC")
                    .child("PingFang SC: 你好世界 0123"),
            )
            .child(
                div()
                    .text_color(rgb(0xffffff))
                    .font_family("Menlo")
                    .child("Menlo: mono 0123 abc"),
            )
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(500.), px(300.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(|_| Probe),
        )
        .detach_and_log_err(cx);
    });
}
