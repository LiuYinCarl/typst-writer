//! Font picker overlay: the ribbon's「字体」button opens the engine's font
//! families, typing filters the list, and choosing applies the family to the
//! selection or as the document font rule.

use gpui::{Modifiers, TestAppContext, px, size};
use tw_app::workspace::WorkspaceView;

use super::*;

fn editor_text(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> String {
    vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)))
}

fn open_picker(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) {
    let button = vcx
        .debug_bounds("ribbon-font")
        .expect("font ribbon button is on screen");
    vcx.simulate_click(button.center(), Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.font_picker_open_for_testing())),
        "the ribbon button mounts the font picker"
    );
    assert!(
        vcx.debug_bounds("font-picker-overlay").is_some(),
        "the ribbon button mounts the font picker"
    );
}

fn filter_and_pick_first(vcx: &mut gpui::VisualTestContext, query: &str) {
    vcx.simulate_input(query);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("font-picker-empty").is_none(),
        "the filter `{query}` matches fonts"
    );
    let option = vcx
        .debug_bounds("font-option-0")
        .unwrap_or_else(|| panic!("the filter `{query}` shows a first option"));
    vcx.simulate_click(option.center(), Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
}

#[gpui::test]
fn ribbon_font_button_opens_picker_filters_and_sets_document_font(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("font-picker-overlay").is_none());

    open_picker(&view, vcx);
    filter_and_pick_first(vcx, "Libertinus");
    assert!(
        vcx.debug_bounds("font-picker-overlay").is_none(),
        "choosing a family closes the picker"
    );
    let text = editor_text(&view, vcx);
    assert!(
        text.starts_with("#set text(font: \"Libertinus"),
        "with no selection the document font rule is inserted: {text}"
    );
    let after_first = text.clone();

    // Escape closes without touching the document.
    open_picker(&view, vcx);
    vcx.simulate_input("Libertinus");
    vcx.run_until_parked();
    let _ = draw(vcx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("font-picker-overlay").is_none(),
        "escape closes the picker"
    );
    assert_eq!(editor_text(&view, vcx), after_first);

    // Enter applies the highlighted entry from the focused search field.
    open_picker(&view, vcx);
    // Query the full family name: a shorter "DejaVu" query can match
    // "DejaVu Sans" first on a machine that has both installed.
    vcx.simulate_input("DejaVu Sans Mono");
    vcx.run_until_parked();
    let _ = draw(vcx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("font-picker-overlay").is_none());
    let text = editor_text(&view, vcx);
    assert!(
        text.starts_with("#set text(font: \"DejaVu Sans Mono\")\n"),
        "the document rule is updated in place: {text}"
    );
    assert!(
        !text.starts_with("#set text(font: \"Libertinus"),
        "the old rule is replaced rather than duplicated: {text}"
    );
}

#[gpui::test]
fn font_picker_wraps_the_selection_and_replaces_an_existing_wrap(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("hello world".to_string(), window, cx);
                editor.set_selections(vec![(0..5, false)], cx);
            });
        });
    });
    vcx.run_until_parked();
    let _ = draw(vcx);

    open_picker(&view, vcx);
    filter_and_pick_first(vcx, "Libertinus");
    let text = editor_text(&view, vcx);
    assert!(
        text.starts_with("#text(font: \"Libertinus") && text.ends_with(")[hello] world"),
        "a non-empty selection is wrapped: {text}"
    );
    let selection = vcx.update(|_, cx| {
        view.read_with(cx, |view, cx| {
            view.editor_entity()
                .read(cx)
                .selections()
                .first()
                .map(|(range, _)| range.clone())
        })
    });
    assert_eq!(
        selection.map(|range| text[range].to_string()),
        Some("hello".to_string()),
        "the wrapped text stays selected"
    );

    open_picker(&view, vcx);
    filter_and_pick_first(vcx, "DejaVu Sans Mono");
    let text = editor_text(&view, vcx);
    assert_eq!(text, "#text(font: \"DejaVu Sans Mono\")[hello] world");
    assert_eq!(
        text.matches("#text(font:").count(),
        1,
        "the existing wrap is updated instead of nested: {text}"
    );
}
