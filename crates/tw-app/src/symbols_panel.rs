//! Symbol panel: a search field, a row of category filters and a grid of
//! symbol tiles, sliding over the editor pane without touching the preview.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, hsla, prelude::FluentBuilder as _, px,
};
use gpui_base::motion::{Presence, Transition};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Sizable, h_flex, v_flex};
use tw_symbols::{Category, SymbolCatalog, SymbolEntry, UsageStore};

use crate::ToggleSymbols;
use crate::assets::Lucide;
use crate::controls::{FOOTER_HEIGHT, PANEL_HEADER_HEIGHT, SMALL_TEXT, section_header};
use crate::workspace::WorkspaceView;

/// Width of the panel.
const PANEL_WIDTH: f32 = 300.0;
/// Edge-to-edge size of one symbol tile; five fit in a row with room to
/// spare, so rounding never pushes the fifth tile onto the next row.
const TILE: f32 = 50.0;
/// Space between tiles.
const TILE_GAP: f32 = 4.0;
/// How many recently used symbols get their own section.
const RECENT_LIMIT: usize = 10;
/// Upper bound on search results.
const SEARCH_LIMIT: usize = 200;
/// Upper bound on tiles rendered for one browse section. The full catalog
/// holds more than eight hundred entries; rendering them all every frame made
/// the panel's paint pass scale with the data set. Browsing shows the first
/// [`BROWSE_LIMIT`] entries and says so; searching still searches the whole
/// catalog with its own [`SEARCH_LIMIT`] result bound.
const BROWSE_LIMIT: usize = 200;
/// Duration of the slide in and out.
const MOTION: Duration = Duration::from_millis(220);

/// The tile rows the panel shows, split into sections.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SymbolSections<'a> {
    /// Favorited symbols, in the order they were starred.
    pub favorites: Vec<&'a SymbolEntry>,
    /// Recently used symbols, most recent first.
    pub recent: Vec<&'a SymbolEntry>,
    /// Heading of the main grid: the category, "全部", or "搜索结果".
    pub main_title: String,
    /// Tiles the main grid actually renders.
    pub main: Vec<&'a SymbolEntry>,
    /// Entries the main grid matched before the browse cap. Equal to
    /// `main.len()` for search, whose result already carries its own limit.
    pub main_total: usize,
}

/// Work out what the panel lists. Favorites and recents only show while
/// browsing; a search replaces them with its results. Path lookups reuse the
/// catalog's own index (`SymbolCatalog::get`) instead of rebuilding a
/// path-to-index map on every frame.
pub fn symbol_sections<'a>(
    catalog: &'a SymbolCatalog,
    usage: &UsageStore,
    category: Option<Category>,
    query: &str,
) -> SymbolSections<'a> {
    if query.trim().is_empty() {
        let matching: Vec<&SymbolEntry> = catalog
            .entries()
            .iter()
            .filter(|entry| category.is_none() || Some(entry.category) == category)
            .collect();
        let main_total = matching.len();
        return SymbolSections {
            favorites: usage
                .favorites()
                .iter()
                .filter_map(|path| catalog.get(path))
                .collect(),
            recent: usage
                .recent(RECENT_LIMIT)
                .iter()
                .filter_map(|path| catalog.get(path))
                .collect(),
            main_title: category.map(Category::label).unwrap_or("全部").to_string(),
            main: matching.into_iter().take(BROWSE_LIMIT).collect(),
            main_total,
        };
    }

    let main = catalog.search(query, SEARCH_LIMIT);
    let main_total = main.len();
    SymbolSections {
        favorites: Vec::new(),
        recent: Vec::new(),
        main_title: "搜索结果".to_string(),
        main,
        main_total,
    }
}

impl WorkspaceView {
    /// The symbol panel as a layer over the editor pane, or `None` while it
    /// is fully hidden.
    pub(crate) fn render_symbols_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let presence = Presence::new("symbols-panel", self.settings.symbols_visible)
            .transition(Transition::new(MOTION))
            .sample(window, cx);
        if !presence.should_render() {
            return None;
        }
        let progress = presence.progress;
        let theme = cx.theme().clone();
        let query = self.symbol_query.read(cx).value().trim().to_string();
        let sections = symbol_sections(&self.catalog, &self.usage, self.selected_category, &query);
        let now = cx.background_executor().now();

        let mut list: Vec<AnyElement> = Vec::new();
        if !sections.favorites.is_empty() {
            list.extend(self.symbol_section("收藏", None, &sections.favorites, "fav", now, cx));
        }
        if !sections.recent.is_empty() {
            list.extend(self.symbol_section("最近使用", None, &sections.recent, "recent", now, cx));
        }
        let count = sections.main_total;
        list.extend(self.symbol_section(
            &sections.main_title,
            Some(count),
            &sections.main,
            "all",
            now,
            cx,
        ));
        if sections.main_total > sections.main.len() {
            list.push(truncation_note(
                sections.main_total,
                sections.main.len(),
                cx,
            ));
        }
        if query.is_empty() && count == 0 {
            list.push(empty_state("这个分类下没有符号", cx));
        } else if !query.is_empty() && count == 0 {
            list.push(empty_state(&format!("没有匹配“{query}”的符号"), cx));
        }

        let panel = v_flex()
            .id("symbols-drawer")
            .debug_selector(|| "symbols-drawer".into())
            .role(Role::Complementary)
            .aria_label("符号面板")
            // Clicks inside the drawer belong to the drawer; without this
            // they also reach the editor underneath and move its caret.
            .occlude()
            .relative()
            .h_full()
            .flex_none()
            .w(px(PANEL_WIDTH))
            .bg(theme.sidebar)
            .border_l_1()
            .border_color(theme.sidebar_border)
            // A soft drop so the panel reads as floating over the editor.
            .shadow(vec![gpui_component::box_shadow(
                px(-12.0),
                px(0.0),
                px(28.0),
                px(0.0),
                hsla(0.0, 0.0, 0.0, 0.12),
            )])
            .opacity(progress)
            // Slide in from the right edge of the pane.
            .left(px(PANEL_WIDTH * (1.0 - progress)))
            .child(self.render_symbols_header(cx))
            .child(self.render_symbols_search(cx))
            .children(self.render_category_filters(cx))
            .child(
                div()
                    .id("sym-list")
                    .debug_selector(|| "sym-list".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(12.0))
                    .pb(px(12.0))
                    .children(list),
            );

        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom(px(FOOTER_HEIGHT))
                .overflow_hidden()
                .child(h_flex().size_full().justify_end().child(panel))
                .into_any_element(),
        )
    }

    fn render_symbols_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        h_flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(PANEL_HEADER_HEIGHT))
            .px(px(12.0))
            .child(
                Lucide::Sigma
                    .svg()
                    .flex_none()
                    .size(px(14.0))
                    .text_color(theme.muted_foreground),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child("符号"),
            )
            .child(div().flex_1())
            .child(
                Button::new("symbols-close")
                    .ghost()
                    .xsmall()
                    .debug_selector(|| "symbols-close".to_string())
                    .icon(Lucide::X)
                    .tooltip_with_action("关闭符号面板", &ToggleSymbols, None)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_symbols_visible(false, window, cx)
                    })),
            )
    }

    fn render_symbols_search(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div().flex_none().px(px(12.0)).pb(px(10.0)).child(
            Input::new(&self.symbol_query)
                .cleanable(true)
                .aria_label("搜索符号")
                .h(px(28.0))
                .text_size(px(12.0))
                .prefix(
                    Lucide::Search
                        .svg()
                        .flex_none()
                        .size(px(13.0))
                        .text_color(theme.muted_foreground),
                )
                .appearance(true)
                .bordered(false),
        )
    }

    fn render_category_filters(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut chips = vec![self.category_chip(None, cx)];
        chips.extend(
            self.catalog
                .groups()
                .into_iter()
                .map(|(category, _)| self.category_chip(Some(category), cx)),
        );
        vec![
            h_flex()
                .flex_none()
                .flex_wrap()
                .gap(px(4.0))
                .px(px(12.0))
                .pb(px(8.0))
                .children(chips)
                .into_any_element(),
        ]
    }

    fn category_chip(&self, category: Option<Category>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let active = self.selected_category == category;
        let label = category.map(Category::label).unwrap_or("全部");
        div()
            .id(ElementId::Name(
                format!("cat-{}", category.map(Category::label).unwrap_or("all")).into(),
            ))
            .debug_selector(move || {
                format!("cat-{}", category.map(Category::label).unwrap_or("all"))
            })
            .role(Role::RadioButton)
            .aria_selected(active)
            .flex_none()
            .h(px(22.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .rounded_full()
            .text_size(px(SMALL_TEXT))
            .cursor_pointer()
            // The selected filter is a solid pill in the text color, the way
            // the system's segmented controls mark their selection.
            .when(active, |chip| {
                chip.bg(theme.foreground)
                    .text_color(theme.background)
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(!active, |chip| {
                chip.text_color(theme.muted_foreground)
                    .hover(|style| style.bg(theme.secondary).text_color(theme.foreground))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.selected_category != category {
                    this.selected_category = category;
                    cx.notify();
                }
            }))
            .child(label)
            .into_any_element()
    }

    /// A heading followed by the grid of its tiles.
    fn symbol_section(
        &self,
        title: &str,
        count: Option<usize>,
        entries: &[&SymbolEntry],
        key: &'static str,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let heading = h_flex()
            .items_center()
            .gap_1p5()
            .pt(px(8.0))
            .pb(px(4.0))
            .child(section_header(title.to_string(), cx))
            .when_some(count.filter(|count| *count > 0), |this, count| {
                this.child(
                    div()
                        .text_size(px(SMALL_TEXT))
                        .text_color(theme.muted_foreground)
                        .child(format!("· {count}")),
                )
            })
            .into_any_element();
        let tiles: Vec<AnyElement> = entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| self.symbol_tile(entry, ix, key, now, cx))
            .collect();
        vec![
            heading,
            h_flex()
                .flex_wrap()
                .gap(px(TILE_GAP))
                .children(tiles)
                .into_any_element(),
        ]
    }

    fn symbol_tile(
        &self,
        entry: &SymbolEntry,
        ix: usize,
        key: &'static str,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let name = entry.path.clone();
        let favorite = self.usage.is_favorite(&name);
        let inserted = self
            .inserted_symbol
            .as_ref()
            .is_some_and(|mark| mark.path == name && mark.until > now);
        let group: SharedString = format!("sym-tile-{key}-{name}").into();
        let tile_id = ElementId::Name(format!("sym-{key}-{name}").into());
        let debug_name = if key == "all" && ix == 0 {
            "symbol-first-tile".to_string()
        } else {
            format!("symbol-tile-{key}-{ix}")
        };

        div()
            .id(tile_id)
            .debug_selector(move || debug_name.clone())
            .group(group.clone())
            .flex_none()
            .w(px(TILE))
            .h(px(TILE + 14.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(2.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme.secondary))
            .active(|style| style.bg(theme.secondary_active))
            .tooltip({
                let name = name.clone();
                move |window, cx| {
                    Tooltip::new(format!("{name}\n点击插入到光标处")).build(window, cx)
                }
            })
            .on_click({
                let name = name.clone();
                cx.listener(move |this, _, window, cx| {
                    if window.default_prevented() {
                        return;
                    }
                    if let Some(entry) = this.catalog.get(&name).cloned() {
                        this.insert_symbol(&entry, window, cx);
                    }
                })
            })
            // The star toggles a favorite; it is always visible on a starred
            // tile and appears on hover otherwise.
            .child(
                div()
                    .id(ElementId::Name(format!("sym-star-{key}-{name}").into()))
                    .absolute()
                    .top(px(3.0))
                    .right(px(3.0))
                    .size(px(14.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .opacity(if favorite { 1.0 } else { 0.0 })
                    .group_hover(group, |style| style.opacity(1.0))
                    .cursor_pointer()
                    .on_click({
                        let name = name.clone();
                        cx.listener(move |this, _, window, cx| {
                            // The star is a control of its own: favoriting must
                            // not also insert the symbol.
                            window.prevent_default();
                            cx.stop_propagation();
                            this.toggle_favorite(&name, cx);
                        })
                    })
                    .child(if favorite {
                        Lucide::StarFill
                            .svg()
                            .size(px(9.0))
                            .text_color(theme.warning)
                    } else {
                        Lucide::Star
                            .svg()
                            .size(px(9.0))
                            .text_color(theme.muted_foreground)
                    }),
            )
            .child(
                div()
                    .text_size(px(22.0))
                    .text_color(theme.foreground)
                    .child(entry.char.to_string()),
            )
            .child(
                div()
                    .max_w(px(TILE - 6.0))
                    .text_size(px(10.0))
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(name.clone()),
            )
            // Confirmation that the symbol went in.
            .when(inserted, |tile| {
                tile.child(
                    div()
                        .absolute()
                        .bottom(px(16.0))
                        .right(px(2.0))
                        .size(px(13.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(theme.success)
                        .child(
                            Lucide::Check
                                .svg()
                                .size(px(8.0))
                                .text_color(theme.success_foreground),
                        ),
                )
            })
            .into_any_element()
    }
}

fn empty_state(text: &str, cx: &gpui::App) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .py(px(24.0))
        .text_size(px(SMALL_TEXT))
        .text_color(cx.theme().muted_foreground)
        .child(text.to_string())
        .into_any_element()
}

/// The note under a browse section that was capped: tells the user how many
/// tiles are shown, how many matched, and how to reach the rest.
fn truncation_note(total: usize, rendered: usize, cx: &gpui::App) -> AnyElement {
    div()
        .debug_selector(|| "symbols-truncated".into())
        .w_full()
        .pt(px(4.0))
        .text_size(px(SMALL_TEXT))
        .text_color(cx.theme().muted_foreground)
        .child(format!(
            "仅显示前 {rendered} 个（共 {total} 个），输入名称搜索可找到其余符号"
        ))
        .into_any_element()
}

/// Width of the symbol panel.
pub fn panel_width() -> Pixels {
    px(PANEL_WIDTH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tw_symbols::unicode_form;

    #[test]
    fn browsing_lists_favorites_recents_and_the_category() {
        let catalog = SymbolCatalog::build();
        let mut usage = UsageStore::default();
        let first = &catalog.entries()[0].path;
        let second = &catalog.entries()[1].path;
        usage.toggle_favorite(first);
        usage.record_use(second);

        let all = symbol_sections(&catalog, &usage, None, "");
        assert_eq!(
            all.favorites
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            vec![first.as_str()]
        );
        assert_eq!(
            all.recent
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            vec![second.as_str()]
        );
        assert_eq!(all.main_title, "全部");
        // Browsing is capped for paint cost, while the total still reports
        // what the section matched.
        assert_eq!(all.main.len(), BROWSE_LIMIT.min(catalog.len()));
        assert_eq!(all.main_total, catalog.len());
        assert!(
            catalog.len() > BROWSE_LIMIT,
            "the built-in catalog must be large enough to exercise the cap"
        );
        assert!(
            all.main
                .iter()
                .zip(catalog.entries().iter())
                .all(|(shown, original)| shown.path == original.path),
            "browsing shows a prefix of the catalog"
        );

        let greek = symbol_sections(&catalog, &usage, Some(Category::Greek), "  ");
        assert_eq!(greek.main_title, Category::Greek.label());
        assert!(
            greek
                .main
                .iter()
                .all(|entry| entry.category == Category::Greek)
        );
        assert_eq!(
            greek.main_total,
            catalog
                .entries()
                .iter()
                .filter(|entry| entry.category == Category::Greek)
                .count()
        );
    }

    #[test]
    fn searching_replaces_everything_with_results() {
        let catalog = SymbolCatalog::build();
        let mut usage = UsageStore::default();
        usage.toggle_favorite(&catalog.entries()[3].path);

        let sections = symbol_sections(&catalog, &usage, Some(Category::Arrow), "alpha");
        assert!(sections.favorites.is_empty());
        assert!(sections.recent.is_empty());
        assert_eq!(sections.main_title, "搜索结果");
        assert!(!sections.main.is_empty());
        assert!(sections.main.len() <= SEARCH_LIMIT);
        assert_eq!(
            sections.main_total,
            sections.main.len(),
            "search already bounds its result; the browse cap does not apply"
        );
        // Search is case-insensitive, so `Alpha` matches `alpha` too.
        assert!(
            sections
                .main
                .iter()
                .all(|entry| entry.path.to_lowercase().contains("alpha"))
        );
    }

    #[test]
    fn usage_paths_that_left_the_catalog_are_skipped() {
        let catalog = SymbolCatalog::build();
        let mut usage = UsageStore::default();
        usage.toggle_favorite("no.such.symbol");
        assert!(
            symbol_sections(&catalog, &usage, None, "")
                .favorites
                .is_empty()
        );
        assert!(!unicode_form(&catalog.entries()[0]).is_empty());
    }
}
