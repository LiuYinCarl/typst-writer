//! Completion pipeline: typing past a trigger character opens the menu,
//! Enter accepts the highlighted item through the same funnel a real LSP
//! response takes, Escape dismisses, and Tab confirms while the menu is
//! open without stealing Tab's other behavior when it is not.

use std::rc::Rc;

use gpui::{Task, TestAppContext, px, size};
use gpui_component::input::CompletionProvider;
use lsp_types::{CompletionContext, CompletionItem, CompletionResponse};

use super::*;

/// A deterministic provider: answers every request with a fixed item list,
/// and triggers on the same characters the LspBridge triggers on.
struct MockCompletions {
    items: Vec<CompletionItem>,
}

impl CompletionProvider for MockCompletions {
    fn completions(
        &self,
        _text: &gpui_component::Rope,
        _offset: usize,
        _trigger: CompletionContext,
        _window: &mut gpui::Window,
        _cx: &mut gpui::App,
    ) -> Task<gpui::Result<CompletionResponse>> {
        Task::ready(Ok(CompletionResponse::Array(self.items.clone())))
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut gpui::App) -> bool {
        match new_text.chars().next_back() {
            Some(c) => c.is_alphanumeric() || c == '#',
            None => false,
        }
    }
}

fn attach_completions(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    items: Vec<CompletionItem>,
) {
    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |ed, _| {
                let lsp = ed.lsp_mut();
                lsp.completion_provider = Some(Rc::new(MockCompletions { items }));
            });
        });
    });
}

fn menu_state(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
) -> (bool, usize) {
    vcx.update(|_, cx| {
        view.read_with(cx, |view, _| {
            let menu = view.editor_entity().read(cx).completion_menu_state();
            (menu.open, menu.items.len())
        })
    })
}

fn editor_text(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> String {
    vcx.update(|_, cx| {
        view.read_with(cx, |view, _| {
            view.editor_entity().read(cx).text().to_string()
        })
    })
}

fn labeled(label: &str) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        ..CompletionItem::default()
    }
}

/// The full happy path: typing a trigger character pops the menu with the
/// provider's items, Enter accepts the highlighted one, and the inserted
/// text replaces the typed query. The provider is attached exactly the way
/// `install_lsp_providers` attaches the tinymist bridge, so this exercises
/// the same seam the real app takes.
#[gpui::test]
fn completion_menu_opens_and_enter_accepts(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    attach_completions(
        &view,
        vcx,
        vec![labeled("figure"), labeled("fig-size"), labeled("place")],
    );

    vcx.simulate_keystrokes("#f");
    vcx.run_until_parked();
    let _ = draw(vcx);

    let (open, items) = menu_state(&view, vcx);
    assert!(open, "typing a trigger character must open the menu");
    assert!(
        items >= 1,
        "the provider's items must reach the menu: {items}"
    );

    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);
    let (open_after, _) = menu_state(&view, vcx);
    assert!(!open_after, "enter must accept and close the menu");
    let text = editor_text(&view, vcx);
    assert!(
        text.contains("figure"),
        "accepting must insert the item: {text:?}"
    );
}

/// Escape dismisses without inserting and without disturbing the text.
#[gpui::test]
fn escape_dismisses_the_menu_without_inserting(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    attach_completions(&view, vcx, vec![labeled("figure")]);

    vcx.simulate_keystrokes("#f");
    vcx.run_until_parked();
    let (open, _) = menu_state(&view, vcx);
    assert!(open, "the menu must open before the escape leg");
    let before = editor_text(&view, vcx);

    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let _ = draw(vcx);
    let (open_after, _) = menu_state(&view, vcx);
    assert!(!open_after, "escape must close the menu");
    assert_eq!(
        editor_text(&view, vcx),
        before,
        "escape must not insert the item"
    );
}

/// Tab confirms while the menu is open; with the menu closed Tab keeps its
/// indent behavior and never re-opens anything.
#[gpui::test]
fn tab_accepts_the_open_menu_and_stays_indent_when_closed(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    attach_completions(&view, vcx, vec![labeled("figure")]);

    vcx.simulate_keystrokes("#f");
    vcx.run_until_parked();
    let (open, _) = menu_state(&view, vcx);
    assert!(open, "the menu must open before the tab leg");

    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    let _ = draw(vcx);
    let (open_after, _) = menu_state(&view, vcx);
    assert!(!open_after, "tab must accept and close the menu");
    let text = editor_text(&view, vcx);
    assert!(
        text.contains("figure"),
        "tab must insert the highlighted item: {text:?}"
    );

    // With no menu open, Tab must not type into the buffer as a completion
    // and must not panic; whatever the indent action does to an empty
    // buffer, the completion machinery stays out of the way.
    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    let _ = draw(vcx);
    let (reopened, _) = menu_state(&view, vcx);
    assert!(!reopened, "tab without a menu must not open one");
}

/// Ctrl+Space summons the menu by hand, without a trigger character: the
/// editor's ShowCompletions action asks the provider for suggestions at the
/// caret whatever the caret sits on.
#[gpui::test]
fn ctrl_space_summons_the_menu_without_a_trigger(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    attach_completions(&view, vcx, vec![labeled("place"), labeled("figure")]);

    vcx.simulate_keystrokes("ctrl-space");
    vcx.run_until_parked();
    let _ = draw(vcx);
    let (open, items) = menu_state(&view, vcx);
    assert!(open, "ctrl-space must summon the menu");
    assert!(
        items >= 2,
        "the summoned menu lists the provider's items: {items}"
    );
}

/// The real round trip: the harness spawns the actual tinymist subprocess,
/// an opened disk document rides the same provider attachment the app
/// takes, and typing a trigger character must surface server-backed items
/// in the menu. Skips where tinymist is not installed (CI runners).
#[gpui::test]
fn tinymist_completions_arrive_when_typing_a_trigger(cx: &mut TestAppContext) {
    if std::process::Command::new("tinymist")
        .arg("--version")
        .output()
        .is_err()
    {
        return; // no language server on PATH: nothing to exercise here
    }

    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("e2e.typ");
    std::fs::write(
        &doc,
        "#set page(width: 400pt, height: 300pt, margin: 10pt)\n\n\n",
    )
    .unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc);

    // The server rides a real process: poll its readiness instead of
    // assuming a parked executor sees it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        vcx.run_until_parked();
        let ready = vcx.update(|_, cx| view.read_with(cx, |view, _| view.lsp_ready()));
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "tinymist never became ready"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = draw(vcx);
    }
    let _ = draw(vcx);

    // Type the trigger character and a prefix; the server-backed menu must
    // open with figure completions reachable through the prefix.
    vcx.simulate_keystrokes("#fig");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        vcx.run_until_parked();
        let _ = draw(vcx);
        let (open, items) = menu_state(&view, vcx);
        if open && items > 0 {
            let labels = vcx.update(|_, cx| {
                view.read_with(cx, |view, _| {
                    view.editor_entity()
                        .read(cx)
                        .completion_menu_state()
                        .items
                        .iter()
                        .map(|item| item.label.to_string())
                        .collect::<Vec<_>>()
                })
            });
            let matched = labels.iter().filter(|l| l.contains("fig")).count();
            assert!(
                matched > 0,
                "the menu must offer figure completions from tinymist: {labels:?}"
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "typing a trigger character must open the menu with server items \
             (open={open}, items={items})"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
