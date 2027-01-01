//! Workspace shell: document rendering, pane zoom, the main editor/preview divider, menu and shortcut dispatch, and command error notices.

use std::time::Duration;

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};
use tw_app::workspace::WorkspaceView;

use super::*;

#[gpui::test]
fn workspace_renders_editor_with_demo_document(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    let tree = draw(vcx);
    let (buttons, texts, _roles) = aria_facts(&tree);
    let joined = texts.join("\n");

    // The editor exposes its buffer line by line.
    assert!(
        joined.contains("你好，typst-writer"),
        "editor lines should be exposed: {joined}"
    );
    assert!(
        joined.contains("#set page"),
        "editor lines should include the demo source"
    );
    // The toolbar exposes its four actions as buttons, plus the footer zoom
    // steppers and the panel close buttons.
    assert!(
        buttons >= 4,
        "expected at least 4 buttons (toolbar), got {buttons}"
    );
    // A multiline text input role for the editor itself.
    assert!(
        tree.to_string().contains("MultilineTextInput"),
        "editor should expose a multiline input role"
    );
}

#[gpui::test]
fn pane_zoom_controls_adjust_editor_and_preview_independently(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let page_before = wait_for_bounds(vcx, "page-0");
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.zoom_levels())),
        (1.0, 1.0)
    );

    let editor_in = vcx
        .debug_bounds("editor-zoom-in")
        .expect("editor zoom-in control");
    let preview_out = vcx
        .debug_bounds("preview-zoom-out")
        .expect("preview zoom-out control");
    vcx.simulate_click(editor_in.center(), Modifiers::none());
    vcx.simulate_click(preview_out.center(), Modifiers::none());
    let _ = draw(vcx);

    let (editor_zoom, preview_zoom) =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.zoom_levels()));
    assert!(
        (editor_zoom - 1.1).abs() < 0.001,
        "editor zoom={editor_zoom}"
    );
    assert!(
        (preview_zoom - 0.9).abs() < 0.001,
        "preview zoom={preview_zoom}"
    );
    let tree = draw(vcx);
    let (_, texts, _) = aria_facts(&tree);
    let labels = texts.join("\n");
    assert!(
        labels.contains("输入区缩放 110%"),
        "editor zoom label missing: {labels}"
    );
    assert!(
        labels.contains("渲染区缩放 90%"),
        "preview zoom label missing: {labels}"
    );
    let page_after = vcx.debug_bounds("page-0").expect("first rendered page");
    assert!(
        page_after.size.width < page_before.size.width,
        "preview zoom-out must shrink rendered output: before={page_before:?}, after={page_after:?}"
    );
}

#[gpui::test]
fn zoom_settings_are_debounced_and_persisted(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::register_editor_languages(cx);
        cx.bind_keys(tw_app::key_bindings());
        cx.set_reduce_motion(true);
    });
    let (view, vcx) = cx.add_window_view(|window, cx| {
        WorkspaceView::with_storage(window, cx, None, Some(settings_path.clone()), None)
    });
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::ZoomIn);
    vcx.dispatch_action(tw_app::ZoomIn);
    vcx.run_until_parked();
    assert!(
        !settings_path.exists(),
        "continuous zoom gestures must not write settings synchronously"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.zoom_levels()))
            .0,
        1.2
    );

    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    let saved = tw_app::settings::load(&settings_path);
    assert_eq!(saved.editor_zoom, 1.2);
    assert_eq!(saved.zoom, 1.0);
}

#[gpui::test]
fn preview_pane_exposes_toolbar_actions(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    let tree = draw(vcx);
    let (buttons, _texts, roles) = aria_facts(&tree);
    assert!(buttons >= 4, "toolbar buttons missing: {buttons}");
    assert!(
        roles.contains_key("Window"),
        "window root should be exposed, roles: {roles:?}"
    );
}

#[gpui::test]
fn main_split_divider_resizes_editor_and_preview(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    let editor_before = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    let preview_before = vcx
        .debug_bounds("preview-pane")
        .expect("preview pane bounds");
    let divider = editor_before.origin.x + editor_before.size.width - px(1.0);
    let y = editor_before.origin.y + editor_before.size.height / 2.0;

    vcx.simulate_mouse_down(point(divider, y), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(
        point(divider + px(20.0), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.simulate_mouse_move(
        point(divider + px(100.0), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.simulate_mouse_up(
        point(divider + px(100.0), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    let _ = draw(vcx);

    let editor_after = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    let preview_after = vcx
        .debug_bounds("preview-pane")
        .expect("preview pane bounds");
    assert!(
        editor_after.size.width > editor_before.size.width + px(50.0),
        "editor did not grow: before={editor_before:?}, after={editor_after:?}"
    );
    assert!(
        preview_after.size.width + px(50.0) < preview_before.size.width,
        "preview did not shrink: before={preview_before:?}, after={preview_after:?}"
    );
}

#[gpui::test]
fn window_shortcuts_open_and_export_without_panicking(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // These commands open native dialogs or spawn background work; the
    // assertion is that the bindings resolve and the app stays alive.
    for keys in [
        toggle_shortcut('r'), // toggle preview side
        toggle_shortcut('y'), // symbol panel
        toggle_shortcut('m'), // diagnostics
    ] {
        vcx.simulate_keystrokes(&keys);
        let _ = draw(vcx);
    }
    assert!(vcx.debug_bounds("preview-pane").is_some());
    assert!(vcx.debug_bounds("editor-pane").is_some());
}

#[gpui::test]
fn menu_actions_dispatch_without_panicking(cx: &mut TestAppContext) {
    use tw_app::{
        AlignCenter, ClearRecentFiles, CodeBlock, ExportPng, Find, GotoLine, Heading1,
        HeadingDemote, HeadingPromote, InlineMath, InsertLink, NewFromTemplate, Replace,
        RevealInFinder, SetThemeDark, SetThemeLight, SetThemeSystem, TextColor, ToggleAutoSave,
        ToggleBold, ToggleLineNumbers, ToggleLivePreview, ToggleSoftWrap,
    };
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // Formatting actions (ToggleBold, Heading1, HeadingPromote/Demote,
    // CodeBlock) edit the document; dispatching the menu commands must
    // neither panic nor disturb the layout. The reveal and clear-recent
    // commands are no-ops with no document and an empty list, and belong to
    // the same contract.
    vcx.dispatch_action(NewFromTemplate);
    vcx.dispatch_action(ExportPng);
    vcx.dispatch_action(Find);
    vcx.dispatch_action(Replace);
    vcx.dispatch_action(ToggleBold);
    vcx.dispatch_action(Heading1);
    vcx.dispatch_action(HeadingPromote);
    vcx.dispatch_action(HeadingDemote);
    vcx.dispatch_action(CodeBlock);
    vcx.dispatch_action(AlignCenter);
    vcx.dispatch_action(TextColor);
    vcx.dispatch_action(InlineMath);
    vcx.dispatch_action(InsertLink);
    vcx.dispatch_action(GotoLine);
    vcx.dispatch_action(RevealInFinder);
    vcx.dispatch_action(ClearRecentFiles);
    vcx.run_until_parked();
    let _ = draw(vcx);
    // The modal guard intentionally leaves the template picker open while
    // background commands are dispatched. Close it before testing view
    // switches, which are also blocked while a modal is active.
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let _ = draw(vcx);

    // Appearance commands are real: the preference flips and persists in
    // the workspace settings (tests run without touching real storage),
    // and every switch repaints the global theme in the bundled warm pair
    // -- the amber-charcoal in dark, the cream paper in light.
    let background = |vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| gpui_component::theme::Theme::global(cx).colors.background)
    };
    vcx.dispatch_action(SetThemeDark);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.theme_mode())),
        tw_app::settings::ThemeModeSetting::Dark
    );
    assert_eq!(
        background(vcx),
        gpui::rgb(0x262220).into(),
        "dark must paint the warm charcoal"
    );
    vcx.dispatch_action(SetThemeLight);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.theme_mode())),
        tw_app::settings::ThemeModeSetting::Light
    );
    assert_eq!(
        background(vcx),
        gpui::rgb(0xfaf6ea).into(),
        "light must paint the cream paper"
    );
    vcx.dispatch_action(SetThemeSystem);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.theme_mode())),
        tw_app::settings::ThemeModeSetting::System
    );

    // The view / file switches are real too: each command flips the
    // active tab's (or the workspace's) switch, and a second dispatch
    // restores it.
    let switch_of = |view: &gpui::Entity<WorkspaceView>,
                     vcx: &mut gpui::VisualTestContext,
                     read: fn(&WorkspaceView) -> bool| {
        vcx.update(|_, cx| view.read_with(cx, |view, _| read(view)))
    };

    vcx.dispatch_action(ToggleLivePreview);
    vcx.run_until_parked();
    assert!(
        !switch_of(&view, vcx, WorkspaceView::live_preview_enabled),
        "实时预览 should flip off"
    );
    vcx.dispatch_action(ToggleLivePreview);
    vcx.run_until_parked();
    assert!(switch_of(&view, vcx, WorkspaceView::live_preview_enabled));

    vcx.dispatch_action(ToggleLineNumbers);
    vcx.run_until_parked();
    assert!(!switch_of(&view, vcx, WorkspaceView::line_numbers_enabled));
    vcx.dispatch_action(ToggleLineNumbers);
    vcx.run_until_parked();
    assert!(switch_of(&view, vcx, WorkspaceView::line_numbers_enabled));

    vcx.dispatch_action(ToggleSoftWrap);
    vcx.run_until_parked();
    assert!(!switch_of(&view, vcx, WorkspaceView::soft_wrap_enabled));
    vcx.dispatch_action(ToggleSoftWrap);
    vcx.run_until_parked();
    assert!(switch_of(&view, vcx, WorkspaceView::soft_wrap_enabled));

    vcx.dispatch_action(ToggleAutoSave);
    vcx.run_until_parked();
    assert!(!switch_of(&view, vcx, WorkspaceView::auto_save_enabled));
    vcx.dispatch_action(ToggleAutoSave);
    vcx.run_until_parked();
    assert!(switch_of(&view, vcx, WorkspaceView::auto_save_enabled));

    // The edit menu dispatches the editor's own action types; the editor
    // has focus, so they are handled by the editor itself.
    vcx.dispatch_action(gpui_base::input::Undo);
    vcx.dispatch_action(gpui_base::input::SelectAll);
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("preview-pane").is_some());
    assert!(vcx.debug_bounds("editor-pane").is_some());
}

#[gpui::test]
fn command_errors_use_a_notice_without_changing_compile_status(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    wait_for_bounds(vcx, "page-0");
    wait_for_version(&view, vcx, 1);
    let compile_before =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.compile_status_for_testing()));
    assert!(matches!(
        compile_before,
        tw_app::workspace::CompileStatus::Ok(_)
    ));

    // Hiding the last visible pane is rejected; the command error surfaces
    // as a notice and must not disturb the compile status.
    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.compile_status_for_testing())),
        compile_before,
        "a command error must not overwrite compile status"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx))),
        Some((true, "至少保留一个面板".to_string()))
    );
    assert!(vcx.debug_bounds("command-notice").is_some());

    vcx.executor().advance_clock(Duration::from_secs(5));
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx)))
            .is_none()
    );
    assert!(vcx.debug_bounds("command-notice").is_none());
}

/// The editor fills the pane down to the footer, and the footer sits at the
/// pane's bottom edge. Guards the group-container sizing: a wrapper without
/// an explicit height once collapsed the editor to its content height and
/// left the rest of the pane painted empty.
#[gpui::test]
fn editor_fills_the_pane_down_to_the_footer(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    let pane = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    let footer = vcx.debug_bounds("editor-footer").expect("footer bounds");
    assert!(
        (footer.bottom() - pane.bottom()).abs() < px(4.0),
        "the footer must reach the pane's bottom edge: pane {pane:?}, footer {footer:?}"
    );
    assert!(
        footer.top() > pane.top() + px(200.0),
        "the editor keeps the space above the footer: pane {pane:?}, footer {footer:?}"
    );
}
