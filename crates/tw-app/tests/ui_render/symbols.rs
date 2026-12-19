//! Symbol drawer and symbol panel: overlay layout, click-through guard, insert marking, and the menu shortcut.

use std::time::Duration;

use gpui::{Modifiers, TestAppContext, point, px, size};

use super::*;

#[gpui::test]
fn symbol_drawer_overlays_editor_without_replacing_preview(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("symbols-drawer").is_none());
    let preview_before = vcx.debug_bounds("preview-pane").expect("preview pane");

    let symbols_toggle = vcx.debug_bounds("btn-symbols").expect("symbols toggle");
    vcx.simulate_click(symbols_toggle.center(), Modifiers::none());

    let tree = draw(vcx);
    let (_buttons, texts, _roles) = aria_facts(&tree);
    let joined = texts.join("\n");
    let tree_str = tree.to_string();
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane");
    let preview_after = vcx.debug_bounds("preview-pane").expect("preview pane");
    // The panel slides in; wait until it has settled before checking where
    // it ended up.
    let drawer = wait_until_stable(vcx, "symbols-drawer");

    assert!(
        tree_str.contains("TextInput"),
        "symbol drawer search field should be exposed: {tree_str}"
    );
    assert!(
        joined.contains("关闭符号面板"),
        "symbol drawer must expose a labeled close action: {joined}"
    );
    assert_eq!(
        preview_after, preview_before,
        "opening symbols must not replace or resize the preview pane"
    );
    assert!(
        drawer.origin.x >= editor.origin.x
            && drawer.origin.x + drawer.size.width <= editor.origin.x + editor.size.width,
        "symbol drawer must stay inside the editor pane: editor={editor:?}, drawer={drawer:?}"
    );
    assert!(
        drawer.origin.y >= editor.origin.y - px(0.5)
            && drawer.origin.y + drawer.size.height
                <= editor.origin.y + editor.size.height + px(0.5)
            && drawer.size.height > px(200.0),
        "symbol drawer must fill the editor pane: editor={editor:?}, drawer={drawer:?}"
    );
    assert!(
        drawer.size.width <= px(300.5),
        "symbol drawer should stay a compact side panel: {drawer:?}"
    );

    let close = vcx.debug_bounds("symbols-close").expect("close button");
    vcx.simulate_click(close.center(), Modifiers::none());
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("symbols-drawer").is_none(),
        "close action should dismiss the symbol drawer"
    );
    assert!(vcx.debug_bounds("preview-pane").is_some());
}

#[gpui::test]
fn symbol_drawer_does_not_click_through_and_keeps_latest_insert_mark(cx: &mut TestAppContext) {
    use tw_symbols::{SymbolCatalog, unicode_form};

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let long_document = (0..30)
        .map(|index| format!("line {index} with enough text to cover the pane width"))
        .collect::<Vec<_>>()
        .join("\n");
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(long_document, window, cx);
                editor.set_selections(vec![(0..0, false)], cx);
            });
        });
    });
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::ToggleSymbols);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let drawer = vcx.debug_bounds("symbols-drawer").expect("symbols drawer");
    let blank_header = point(drawer.origin.x + px(180.0), drawer.origin.y + px(15.0));
    vcx.simulate_click(blank_header, Modifiers::none());
    vcx.run_until_parked();
    let cursor = vcx.update(|_, cx| view.read(cx).editor_entity().read(cx).cursor());
    assert_eq!(cursor, 0, "symbol panel clicks must not move the editor");

    let catalog = SymbolCatalog::build();
    let first = &catalog.entries()[0];
    let symbol = unicode_form(first);
    let tile = vcx
        .debug_bounds("symbol-first-tile")
        .expect("first symbol tile");
    vcx.simulate_click(tile.center(), Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    let (text, cursor) = vcx.update(|_, cx| {
        view.read_with(cx, |view, cx| {
            (view.editor_text(cx), view.editor_entity().read(cx).cursor())
        })
    });
    assert!(text.starts_with(&symbol), "tile should insert {symbol}");
    assert_eq!(cursor, symbol.len());

    vcx.executor().advance_clock(Duration::from_millis(400));
    vcx.run_until_parked();
    let _ = draw(vcx);
    let tile = vcx
        .debug_bounds("symbol-first-tile")
        .expect("first symbol tile after redraw");
    vcx.simulate_click(tile.center(), Modifiers::none());
    vcx.run_until_parked();

    vcx.executor().advance_clock(Duration::from_millis(400));
    vcx.run_until_parked();
    let active = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.active_inserted_symbol(cx)));
    assert_eq!(
        active.as_deref(),
        Some(first.path.as_str()),
        "an older confirmation timer must not clear the newer insert mark"
    );
}

#[gpui::test]
fn symbol_panel_toggles_from_the_menu_shortcut(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("symbols-drawer").is_none());

    vcx.simulate_keystrokes(&toggle_shortcut('y'));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("symbols-drawer").is_some(),
        "{} should open the symbol panel",
        toggle_shortcut('y')
    );
}
