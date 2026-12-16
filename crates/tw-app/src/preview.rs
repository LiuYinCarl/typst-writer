//! Preview pane, symbol drawer, and click-to-source jump.

use std::sync::{Arc, Mutex};

use gpui::{
    Bounds, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Role,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, canvas, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{ActiveTheme, input::Input};
use tw_symbols::Category;

use crate::workspace::{PANE_HEADER_HEIGHT, WorkspaceView, ZoomTarget, zoom_control};

impl WorkspaceView {
    pub(crate) fn render_preview_pane(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let page_count = self.pages.len();
        let status = match &self.compile_status {
            crate::workspace::CompileStatus::Compiling => "编译中…".to_string(),
            crate::workspace::CompileStatus::Ok(ms) => format!("{} 页 · {}ms", page_count, ms),
            crate::workspace::CompileStatus::Failed(e) => format!("编译错误：{e}"),
        };
        let theme = cx.theme().clone();

        let pages = self.pages.clone();
        let bounds_store = Arc::clone(&self.page_bounds);

        div()
            .size_full()
            .debug_selector(|| "preview-pane".into())
            .flex()
            .flex_col()
            .bg(theme.muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(PANE_HEADER_HEIGHT))
                    .bg(theme.background)
                    .border_b_1()
                    .border_color(theme.border)
                    .text_size(rems(0.75))
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(gpui::SharedString::from(status)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child("缩放")
                            .child(zoom_control(
                                "preview-zoom-out",
                                "-",
                                "缩小渲染区",
                                self.settings.zoom > crate::settings::MIN_ZOOM,
                                ZoomTarget::Preview,
                                -crate::settings::ZOOM_STEP,
                                cx,
                            ))
                            .child(
                                div()
                                    .id("preview-zoom-label")
                                    .role(Role::Label)
                                    .aria_label(gpui::SharedString::from(format!(
                                        "渲染区缩放 {:.0}%",
                                        self.settings.zoom * 100.0
                                    )))
                                    .child(gpui::SharedString::from(format!(
                                        "{:.0}%",
                                        self.settings.zoom * 100.0
                                    ))),
                            )
                            .child(zoom_control(
                                "preview-zoom-in",
                                "+",
                                "放大渲染区",
                                self.settings.zoom < crate::settings::MAX_ZOOM,
                                ZoomTarget::Preview,
                                crate::settings::ZOOM_STEP,
                                cx,
                            )),
                    ),
            )
            .child(
                // Plain scrollable list. Page display sizes are computed
                // explicitly from the measured pane width; do not rely on
                // the img element's auto-height behaviour.
                div()
                    .id("preview-scroll")
                    .relative()
                    .flex_1()
                    // Zoomed pages can exceed the pane width; both axes must
                    // remain reachable instead of clipping the right side.
                    .overflow_scroll()
                    .child(
                        canvas(
                            {
                                let width_store = Arc::clone(&self.preview_width);
                                move |bounds, _, _| {
                                    let mut slot = width_store.lock().unwrap();
                                    let changed =
                                        slot.filter(|w| *w == bounds.size.width).is_none();
                                    *slot = Some(bounds.size.width);
                                    changed
                                }
                            },
                            {
                                let view = cx.entity().downgrade();
                                move |_, changed, _, cx| {
                                    if changed {
                                        view.update(cx, |_, cx| cx.notify()).ok();
                                    }
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .p_4()
                    .gap_4()
                    .flex()
                    .flex_col()
                    .children(self.render_pages(&pages, &bounds_store, cx)),
            )
    }

    fn render_pages(
        &self,
        pages: &[Arc<gpui::RenderImage>],
        bounds_store: &Arc<Mutex<Vec<Option<gpui::Bounds<Pixels>>>>>,
        cx: &mut gpui::Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let theme = cx.theme().clone();
        let view = cx.entity().downgrade();
        // Display width: measured pane width minus padding, clamped; a
        // sensible default applies before the first measurement lands.
        let pane_w = self
            .preview_width
            .lock()
            .unwrap()
            .map(|w| w - px(32.))
            .filter(|w| w.to_f64() > 0.0)
            .unwrap_or(px(560.));
        let zoom = f64::from(self.settings.zoom);

        let mut items = Vec::new();
        for (i, image) in pages.iter().enumerate() {
            let (w_pt, h_pt) = self.page_sizes.get(i).copied().unwrap_or((595.0, 842.0));
            let (display_w, display_h) =
                crate::bridge::display_page_size(pane_w, zoom as f32, w_pt, h_pt);
            let page_bounds = Arc::clone(bounds_store);
            let view = view.clone();
            items.push(
                div()
                    .id(gpui::ElementId::Name(format!("page-{i}").into()))
                    .debug_selector(move || format!("page-{i}"))
                    .w(display_w)
                    .h(display_h)
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                if let Some(slot) = page_bounds.lock().unwrap().get_mut(i) {
                                    *slot = Some(bounds);
                                }
                                bounds
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        gpui::img(gpui::ImageSource::Render(Arc::clone(image)))
                            .w(display_w)
                            .h(display_h)
                            .object_fit(gpui::ObjectFit::Fill)
                            .rounded_xs()
                            .shadow_md(),
                    )
                    .on_mouse_down(MouseButton::Left, {
                        let index = i;
                        let page_bounds = Arc::clone(bounds_store);
                        let view = view.clone();
                        move |event: &gpui::MouseDownEvent, window, cx| {
                            let bounds = page_bounds.lock().unwrap().get(index).copied().flatten();
                            let position = event.position;
                            view.update(cx, |this, cx| {
                                handle_page_click(this, index, bounds, position, window, cx);
                            })
                            .ok();
                        }
                    })
                    .into_any_element(),
            );
        }
        if items.is_empty() {
            items.push(
                div()
                    .w_full()
                    .py_8()
                    .text_center()
                    .text_color(theme.muted_foreground)
                    .child("暂无预览内容")
                    .into_any_element(),
            );
        }
        items
    }

    pub(crate) fn render_symbols_drawer(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let query = self.symbol_query.read(cx).value().trim().to_string();
        let favorites: Vec<usize> = self
            .usage
            .favorites()
            .iter()
            .filter_map(|p| self.index_of(p))
            .collect();
        let recent: Vec<usize> = self
            .usage
            .recent(12)
            .iter()
            .filter_map(|p| self.index_of(p))
            .collect();

        div()
            .id("symbols-drawer")
            .debug_selector(|| "symbols-drawer".into())
            .role(Role::Complementary)
            .aria_label("符号面板")
            .occlude()
            .absolute()
            .top(px(PANE_HEADER_HEIGHT))
            .right_0()
            .bottom_0()
            .w_full()
            .max_w(px(360.))
            .flex()
            .flex_col()
            .bg(theme.background)
            .border_l_1()
            .border_color(theme.border)
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(34.))
                    .border_b_1()
                    .border_color(theme.border)
                    .text_size(rems(0.8))
                    .text_color(theme.foreground)
                    .child(div().flex_1().child("符号面板"))
                    .child(
                        div()
                            .id("symbols-close")
                            .debug_selector(|| "symbols-close".into())
                            .role(Role::Button)
                            .aria_label("关闭符号面板")
                            .cursor_pointer()
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .text_color(theme.muted_foreground)
                            .hover(|style| style.bg(theme.secondary_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.set_symbols_visible(false, cx);
                                }),
                            )
                            .child("关闭"),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(Input::new(&self.symbol_query).bordered(false)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .px_3()
                    .pb_2()
                    .children(self.category_chips(cx)),
            )
            .child(
                div()
                    .id("sym-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_3()
                    .children(self.symbol_grid(&query, &favorites, &recent, cx)),
            )
    }

    fn category_chips(&self, cx: &mut gpui::Context<Self>) -> Vec<gpui::AnyElement> {
        let mut chips = Vec::new();
        chips.push(self.category_chip_el(None, cx));
        for cat in tw_symbols::SymbolCatalog::categories() {
            chips.push(self.category_chip_el(Some(*cat), cx));
        }
        chips
    }

    fn category_chip_el(
        &self,
        cat: Option<Category>,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let label = cat
            .map(|c| c.label().to_string())
            .unwrap_or_else(|| "全部".to_string());
        let active = self.selected_category == cat;
        let count = match cat {
            None => self.catalog.len(),
            Some(c) => self
                .catalog
                .groups()
                .into_iter()
                .find(|(g, _)| *g == c)
                .map(|(_, n)| n)
                .unwrap_or(0),
        };
        div()
            .id(gpui::ElementId::Name(format!("cat-{:?}", cat).into()))
            .px_2()
            .py_1()
            .rounded_sm()
            .text_size(rems(0.75))
            .cursor_pointer()
            .when(active, |el| {
                el.bg(theme.accent).text_color(theme.accent_foreground)
            })
            .when(!active, |el| {
                el.bg(theme.secondary)
                    .text_color(theme.secondary_foreground)
                    .hover(|el| el.bg(theme.secondary_hover))
            })
            .on_mouse_down(MouseButton::Left, {
                cx.listener(move |this, _, _, cx| {
                    this.selected_category = cat;
                    cx.notify();
                })
            })
            .child(gpui::SharedString::from(format!("{label} {count}")))
            .into_any_element()
    }

    fn index_of(&self, path: &str) -> Option<usize> {
        self.catalog.entries().iter().position(|e| e.path == path)
    }

    fn symbol_grid(
        &self,
        query: &str,
        favorites: &[usize],
        recent: &[usize],
        cx: &mut gpui::Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let theme = cx.theme().clone();
        let entries: Vec<usize> = if query.is_empty() {
            let selected = self.selected_category;
            self.catalog
                .entries()
                .iter()
                .enumerate()
                .filter(|(_, e)| selected.is_none() || Some(e.category) == selected)
                .map(|(i, _)| i)
                .collect()
        } else {
            self.catalog
                .search(query, 200)
                .iter()
                .filter_map(|entry| self.index_of(entry.path.as_str()))
                .collect()
        };

        let mut elements = Vec::new();
        if !favorites.is_empty() {
            elements.push(section_label("收藏", &theme));
            elements.push(grid_of(self, favorites, "favorites", cx));
        }
        if !recent.is_empty() {
            elements.push(section_label("最近使用", &theme));
            elements.push(grid_of(self, recent, "recent", cx));
        }
        if !query.is_empty() {
            elements.push(section_label(&format!("搜索：{query}"), &theme));
        }
        elements.push(grid_of(self, &entries, "entries", cx));
        return elements;

        fn grid_of(
            this: &WorkspaceView,
            indices: &[usize],
            section: &str,
            cx: &mut gpui::Context<WorkspaceView>,
        ) -> gpui::AnyElement {
            let theme = cx.theme().clone();
            let mut cells = Vec::new();
            for &i in indices {
                let Some(entry) = this.catalog.entries().get(i) else {
                    continue;
                };
                let name = entry.path.clone();
                cells.push(
                    div()
                        .id(gpui::ElementId::Name(
                            format!("sym-{section}-{name}").into(),
                        ))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_0p5()
                        .p_1()
                        .rounded_sm()
                        .bg(theme.secondary)
                        .hover(|el| el.bg(theme.secondary_hover))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, {
                            let name = name.clone();
                            cx.listener(move |this, _, window, cx| {
                                if let Some(entry) = this.catalog.get(&name).cloned() {
                                    this.insert_symbol(&entry, window, cx);
                                }
                            })
                        })
                        .child(
                            div()
                                .text_size(rems(1.25))
                                .text_color(theme.foreground)
                                .child(gpui::SharedString::from(entry.char.to_string())),
                        )
                        .child(
                            div()
                                .text_size(rems(0.6))
                                .text_color(theme.muted_foreground)
                                .child(gpui::SharedString::from(entry.path.clone())),
                        ),
                );
            }
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .pb_3()
                .children(cells)
                .into_any_element()
        }

        fn section_label(text: &str, theme: &gpui_component::Theme) -> gpui::AnyElement {
            div()
                .w_full()
                .pt_2()
                .pb_1()
                .text_size(rems(0.7))
                .text_color(theme.foreground)
                .child(gpui::SharedString::from(text.to_string()))
                .into_any_element()
        }
    }
}

/// Map a click on a page image back to a source range and move the cursor.
fn handle_page_click(
    this: &mut WorkspaceView,
    page: usize,
    bounds: Option<Bounds<Pixels>>,
    click: gpui::Point<Pixels>,
    window: &mut Window,
    cx: &mut gpui::Context<WorkspaceView>,
) {
    let Some(bounds) = bounds else { return };
    let Some(output) = this.last_output.clone() else {
        return;
    };
    let Some(page_image) = output.pages.get(page) else {
        return;
    };
    let local_x = (click.x - bounds.origin.x).to_f64().max(0.0);
    let local_y = (click.y - bounds.origin.y).to_f64().max(0.0);
    let Some((x, y)) = crate::bridge::display_point_to_page_pixel(
        local_x,
        local_y,
        bounds.size.width.to_f64(),
        bounds.size.height.to_f64(),
        page_image.width_px,
        page_image.height_px,
    ) else {
        return;
    };
    if let Some(range) = output.jump_from_click(page, x, y) {
        let start = range.start;
        this.jump_to_byte(start, window, cx);
    }
}
