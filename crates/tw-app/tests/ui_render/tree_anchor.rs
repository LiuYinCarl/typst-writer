//! Geometry contract of the directory tree column: it is mounted at the
//! workspace root as the window's leftmost column and spans the full main
//! area height. Whatever the preview side, the pane visibility
//! combination, the split arrangement and the split direction are, the
//! tree never moves out of the leftmost slot and its right edge is
//! exactly where the neighboring area begins.

use gpui::{TestAppContext, px, size};
use tw_app::workspace::WorkspaceView;

use super::*;

/// Tolerance for adjacent-edge comparisons; layout rounds to whole pixels
/// and borders sit on the seam.
const SEAM: gpui::Pixels = px(2.0);

/// The tree column hugs the window's left edge, ends exactly where
/// `adjacent` begins, and spans the main area vertically: its top matches
/// `adjacent`'s top and its bottom matches `bottom`'s (the element that
/// reaches lowest in the main area, which differs from `adjacent` only in
/// the vertically split arrangements).
fn assert_tree_anchors_left(
    vcx: &mut gpui::VisualTestContext,
    adjacent_selector: &'static str,
    bottom_selector: Option<&'static str>,
) {
    let tree = vcx
        .debug_bounds("tree-column")
        .expect("the tree column is mounted");
    let panel = vcx
        .debug_bounds("tree-panel")
        .expect("the tree panel fills the column");
    let adjacent = vcx
        .debug_bounds(adjacent_selector)
        .unwrap_or_else(|| panic!("{adjacent_selector} bounds"));
    let bottom = match bottom_selector {
        Some(selector) => vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} bounds")),
        None => adjacent,
    };
    assert!(
        tree.left() < px(2.0),
        "the tree column hugs the window's left edge: {tree:?}"
    );
    assert!(
        (panel.left() - tree.left()).abs() < SEAM
            && (panel.size.width - tree.size.width).abs() < SEAM,
        "the panel fills the column, so the slide-in has settled: column {tree:?}, panel {panel:?}"
    );
    assert!(
        (adjacent.left() - tree.right()).abs() < SEAM,
        "{adjacent_selector} starts exactly at the tree column's right edge: tree {tree:?}, adjacent {adjacent:?}"
    );
    assert!(
        (tree.top() - adjacent.top()).abs() < SEAM,
        "the tree starts at the main area's top: tree {tree:?}, adjacent {adjacent:?}"
    );
    assert!(
        (tree.bottom() - bottom.bottom()).abs() < SEAM,
        "the tree reaches the main area's bottom: tree {tree:?}, bottom {bottom:?}"
    );
}

/// Open the split, drive a state, and settle one drawn frame.
fn set_split_open(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
}

/// The full anchor contract for one arrangement: whatever sits next to the
/// tree (the preview pane or the editor group row) starts at the tree's
/// right edge, and the tree spans the main area's full height.
#[gpui::test]
fn tree_column_anchors_the_left_edge_across_preview_sides(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // Preview right: tree, then the editor group row, then the preview.
    assert_tree_anchors_left(vcx, "editor-pane", None);
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane");
    let preview = vcx.debug_bounds("preview-pane").expect("preview pane");
    assert!(
        (preview.left() - editor.right()).abs() < SEAM && preview.right() > px(1198.0),
        "with the preview right it sits beside the editor and reaches the window edge: editor {editor:?}, preview {preview:?}"
    );

    // Preview left: the preview takes the slot beside the tree, the editor
    // group row moves to the far side, and the tree stays put.
    vcx.dispatch_action(tw_app::TogglePreviewSide);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "preview-pane", None);
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane");
    let preview = vcx.debug_bounds("preview-pane").expect("preview pane");
    assert!(
        (editor.left() - preview.right()).abs() < SEAM && editor.right() > px(1198.0),
        "with the preview left the editor group row reaches the window edge: editor {editor:?}, preview {preview:?}"
    );

    // Back to right, so the following tests start from the default.
    vcx.dispatch_action(tw_app::TogglePreviewSide);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "editor-pane", None);
}

#[gpui::test]
fn tree_column_leads_the_split_in_both_directions_and_sides(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(900.)));
    set_split_open(&view, vcx);

    // Horizontal split, preview right: the tree leads the group row.
    assert_tree_anchors_left(vcx, "editor-pane", None);
    let primary = vcx.debug_bounds("editor-pane").expect("primary group");
    let secondary = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary group");
    assert!(
        secondary.left() >= primary.right() - SEAM,
        "horizontal: the groups sit side by side: primary {primary:?}, secondary {secondary:?}"
    );
    assert!(
        (tree_height(vcx) - primary.size.height).abs() < SEAM,
        "horizontal: the tree spans the groups' shared height: tree {:?}, primary {primary:?}",
        tree_bounds(vcx)
    );

    // Vertical split, preview right: the groups stack under the tree's
    // reach, and the tree spans both of them.
    vcx.dispatch_action(tw_app::SplitVertical);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "editor-pane", Some("editor-pane-secondary"));
    let primary = vcx.debug_bounds("editor-pane").expect("primary group");
    let secondary = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary group");
    assert!(
        secondary.top() >= primary.bottom() - SEAM,
        "vertical: the second group stacks below the first: primary {primary:?}, secondary {secondary:?}"
    );
    assert!(
        tree_height(vcx) >= primary.size.height + secondary.size.height - SEAM,
        "vertical: the tree spans both stacked groups: tree {:?}",
        tree_bounds(vcx)
    );

    // Vertical split, preview left: the preview takes the slot beside the
    // tree; the stacked groups keep the far side.
    vcx.dispatch_action(tw_app::TogglePreviewSide);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "preview-pane", Some("editor-pane-secondary"));

    // Back to horizontal with the preview left, closing the direction
    // matrix: the preview stays beside the tree and the group row beside
    // the preview. (The resizable panels can leave a gap at the window's
    // far edge after a direction flip swaps their contents -- a
    // pre-existing resizable-state quirk, outside the tree's contract.)
    vcx.dispatch_action(tw_app::SplitHorizontal);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "preview-pane", None);
    let preview = vcx.debug_bounds("preview-pane").expect("preview pane");
    let primary = vcx.debug_bounds("editor-pane").expect("primary group");
    assert!(
        primary.left() >= preview.right() - SEAM,
        "horizontal + preview left: the group row stays beside the preview: preview {preview:?}, primary {primary:?}"
    );
}

/// Hiding one pane while the split is open collapses the main area to the
/// remaining surface; the tree keeps its slot in front of whatever that is,
/// in both split directions.
#[gpui::test]
fn tree_column_holds_when_a_pane_hides_inside_an_open_split(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(900.)));
    set_split_open(&view, vcx);

    // Editor hidden, horizontal split: the preview is the sole neighbor.
    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("editor-pane").is_none());
    assert_tree_anchors_left(vcx, "preview-pane", None);

    // Same under the preview-left preference.
    vcx.dispatch_action(tw_app::TogglePreviewSide);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "preview-pane", None);

    // Preview hidden instead: the editor-only group row, vertically split,
    // fills the main area and the tree spans both of its groups.
    vcx.dispatch_action(tw_app::TogglePreviewSide);
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("preview-pane").is_none());
    vcx.dispatch_action(tw_app::SplitVertical);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "editor-pane", Some("editor-pane-secondary"));
    let primary = vcx.debug_bounds("editor-pane").expect("primary group");
    let secondary = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary group");
    assert!(
        tree_height(vcx) >= primary.size.height + secondary.size.height - SEAM,
        "vertical, editor-only: the tree spans both stacked groups: tree {:?}",
        tree_bounds(vcx)
    );

    // Restoring both panes returns the dual layout, still tree-first.
    vcx.dispatch_action(tw_app::SplitHorizontal);
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "editor-pane", None);
}

#[gpui::test]
fn tree_column_holds_in_single_pane_layouts(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // Preview only: the tree keeps its slot and the preview fills the rest.
    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "preview-pane", None);
    let preview = vcx.debug_bounds("preview-pane").expect("preview pane");
    assert!(
        (preview.size.width + tree_width(vcx) - px(1200.)).abs() < px(4.0),
        "tree and preview share the window width: preview {preview:?}, tree {:?}",
        tree_bounds(vcx)
    );

    // Same for the preview-left preference, which no longer moves the tree.
    vcx.dispatch_action(tw_app::TogglePreviewSide);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "preview-pane", None);

    // Editor only: the group row is the neighbor, on both side settings.
    vcx.dispatch_action(tw_app::TogglePreviewSide);
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("preview-pane").is_none(), "preview hidden");
    assert_tree_anchors_left(vcx, "editor-pane", None);
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane");
    assert!(
        (editor.size.width + tree_width(vcx) - px(1200.)).abs() < px(4.0),
        "tree and editor share the window width: editor {editor:?}, tree {:?}",
        tree_bounds(vcx)
    );

    // And with the preview-left preference under an editor-only layout.
    vcx.dispatch_action(tw_app::TogglePreviewSide);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_tree_anchors_left(vcx, "editor-pane", None);
}

/// Collapsing the tree hands the whole left edge back to the main area;
/// reopening puts the column back in front of it.
#[gpui::test]
fn closed_tree_returns_the_left_edge_to_the_main_area(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    close_tree_panel(&view, vcx);
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("tree-column").is_none() && vcx.debug_bounds("tree-panel").is_none(),
        "the collapsed tree unmounts its column"
    );
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane");
    assert!(
        editor.left() < px(2.0),
        "the main area takes the window's left edge back: {editor:?}"
    );

    open_tree_panel(&view, vcx);
    assert_tree_anchors_left(vcx, "editor-pane", None);
}

/// The tree spans exactly the area between the title bar and the status
/// bar; the diagnostics panel keeps spanning the full window width below
/// the main area, shrinking the tree with it.
#[gpui::test]
fn tree_column_spans_the_main_area_and_yields_to_the_diagnostics_panel(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    let tree = tree_bounds(vcx);
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane");
    let status = vcx.debug_bounds("status-bar").expect("status bar");
    assert!(
        (tree.top() - editor.top()).abs() < SEAM,
        "the tree starts where the editor area starts, below the title bar: tree {tree:?}, editor {editor:?}"
    );
    assert!(
        (tree.bottom() - status.top()).abs() < SEAM,
        "the tree reaches down to the status bar: tree {tree:?}, status {status:?}"
    );

    // Opening the diagnostics panel compresses the main area; the tree
    // shrinks with it while the panel spans the full window width.
    vcx.dispatch_action(tw_app::ToggleDiagnostics);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let tree = tree_bounds(vcx);
    let status = vcx.debug_bounds("status-bar").expect("status bar");
    let diagnostics = vcx
        .debug_bounds("diagnostics-panel")
        .expect("diagnostics panel");
    assert!(
        diagnostics.left() < px(2.0) && diagnostics.size.width > px(1198.0),
        "the diagnostics panel spans the full window width, tree column included: {diagnostics:?}"
    );
    assert!(
        (tree.bottom() - diagnostics.top()).abs() < SEAM
            && (diagnostics.bottom() - status.top()).abs() < SEAM,
        "the tree yields its lower edge to the diagnostics panel: tree {tree:?}, diagnostics {diagnostics:?}"
    );
    assert!(
        vcx.debug_bounds("editor-pane")
            .is_none_or(|editor| tree.bottom() <= editor.bottom() + SEAM),
        "the tree never reaches below the main area: tree {tree:?}"
    );
}

fn tree_bounds(vcx: &mut gpui::VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    vcx.debug_bounds("tree-column").expect("tree column bounds")
}

fn tree_height(vcx: &mut gpui::VisualTestContext) -> gpui::Pixels {
    tree_bounds(vcx).size.height
}

fn tree_width(vcx: &mut gpui::VisualTestContext) -> gpui::Pixels {
    tree_bounds(vcx).size.width
}
