//! Directory tree sidebar: browse the active document's folder and open
//! files by click. Mounting follows the symbol panel: a slide-in layer over
//! the editor pane with a toolbar toggle, a menu entry, a shortcut and a
//! persisted `tree_visible` switch. This module holds the pure scanning and
//! filtering logic plus the lazy-load model; the rendering lives in the
//! `WorkspaceView` extension below.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_base::motion::{Presence, Transition};
use gpui_base::{TreeEntry, TreeItem};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::list::ListItem;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use gpui_component::tree::tree;
use gpui_component::{ActiveTheme, Sizable as _, h_flex, v_flex};

/// Directory and file names the tree never shows: dot-prefixed hidden
/// entries plus the build output folders of common toolchains. Matching is
/// by exact name, so a project folder called `Target` still shows.
pub fn entry_visible(name: &str) -> bool {
    if name.starts_with('.') {
        return false;
    }
    !BUILD_ARTIFACTS.contains(&name)
}

/// Exact directory names treated as build output.
const BUILD_ARTIFACTS: [&str; 6] = [
    "target",
    "node_modules",
    "dist",
    "build",
    "__pycache__",
    "out",
];

/// Width of the panel.
const PANEL_WIDTH: f32 = 240.0;
/// Duration of the slide in and out.
const MOTION: Duration = Duration::from_millis(220);
/// Height of one tree row.
const ROW_HEIGHT: f32 = 24.0;
/// Extra left padding per depth level.
const DEPTH_INDENT: f32 = 14.0;
/// Height of the collapse strip pinned under the tree.
const COLLAPSE_STRIP_HEIGHT: f32 = 28.0;

/// What a scanned file-system entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
}

/// One scanned directory entry with its real path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
}

/// Total order used by [`scan_directory`]: directories first, then files,
/// each group sorted by name case-insensitively (raw bytes break ties).
pub fn entry_order(a: &FsEntry, b: &FsEntry) -> std::cmp::Ordering {
    match (a.kind, b.kind) {
        (EntryKind::Dir, EntryKind::File) => std::cmp::Ordering::Less,
        (EntryKind::File, EntryKind::Dir) => std::cmp::Ordering::Greater,
        _ => {
            let (left, right) = (a.name.to_lowercase(), b.name.to_lowercase());
            left.cmp(&right).then_with(|| a.name.cmp(&b.name))
        }
    }
}

/// Read one directory level: the entries [`entry_visible`] keeps, ordered
/// by [`entry_order`]. Unreadable entries (broken symlinks, permission
/// losses) are skipped; a failing directory itself returns the error.
pub fn scan_directory(dir: &Path) -> std::io::Result<Vec<FsEntry>> {
    let mut entries: Vec<FsEntry> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry_visible(&name) {
            continue;
        }
        // Symlinks count as what they point at, so a linked folder expands.
        let is_dir = match entry.file_type() {
            Ok(file_type) if !file_type.is_symlink() => file_type.is_dir(),
            _ => std::fs::metadata(entry.path())
                .map(|meta| meta.is_dir())
                .unwrap_or(false),
        };
        entries.push(FsEntry {
            path: entry.path(),
            kind: if is_dir {
                EntryKind::Dir
            } else {
                EntryKind::File
            },
            name,
        });
    }
    entries.sort_by(entry_order);
    Ok(entries)
}

/// Tree items for one scanned directory level. Directories carry the
/// folder mark without children so they can be expanded (and lazily
/// loaded) later; ids are the full paths as strings.
pub fn entries_to_tree_items(entries: &[FsEntry]) -> Vec<TreeItem> {
    entries
        .iter()
        .map(|entry| {
            let item = TreeItem::new(entry.path.to_string_lossy(), entry.name.clone());
            match entry.kind {
                EntryKind::Dir => item.folder(true),
                EntryKind::File => item,
            }
        })
        .collect()
}

/// Replace the shared expansion flag of an item in place. The flag lives in
/// a reference-counted cell shared with the tree state, so this is the one
/// way to set it from the model side.
pub(crate) fn set_expanded(item: &mut TreeItem, expanded: bool) {
    let taken = std::mem::replace(item, TreeItem::new(String::new(), String::new()));
    *item = taken.expanded(expanded);
}

/// The panel's model of the scanned tree. Only the root level is read when
/// the model is pointed at a directory; every deeper level is read the
/// first time its folder expands, so a large project never pays a whole
/// tree walk up front.
#[derive(Default)]
pub struct TreeModel {
    root: Option<PathBuf>,
    items: Vec<TreeItem>,
    /// Directories whose children are currently loaded in [`Self::items`].
    loaded: HashSet<PathBuf>,
    /// The workspace inputs the current root was resolved from. Reusing the
    /// cached root while these are unchanged keeps the per-frame sync from
    /// statting the pinned folder and file on every paint.
    root_key: Option<TreeRootKey>,
}

/// The cheap, path-only inputs of [`WorkspaceView::tree_root_dir`]. Existence
/// checks happen only when this key changes or a refresh asks for them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TreeRootKey {
    pinned_root: Option<PathBuf>,
    pinned_entry: Option<PathBuf>,
    active_file: Option<PathBuf>,
}

impl TreeModel {
    /// The directory the model is rooted at, if any.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Point the model at `root` and scan its top level. `None` clears it.
    pub fn set_root(&mut self, root: Option<PathBuf>) {
        self.root = root.clone();
        self.loaded.clear();
        self.items.clear();
        let Some(root) = root else {
            return;
        };
        if let Ok(entries) = scan_directory(&root) {
            self.loaded.insert(root);
            self.items = entries_to_tree_items(&entries);
        }
    }

    /// The root-level items, to mirror into the shared tree state.
    pub fn items(&self) -> &[TreeItem] {
        &self.items
    }

    /// The cached root for `key`, when the root was already resolved from
    /// exactly these inputs. `None` means the paths need resolving (an input
    /// changed or a refresh invalidated the cache).
    fn root_for_key(&self, key: &TreeRootKey) -> Option<Option<PathBuf>> {
        (self.root_key.as_ref() == Some(key)).then(|| self.root.clone())
    }

    /// Remember which inputs produced the current root.
    fn remember_root_key(&mut self, key: TreeRootKey) {
        self.root_key = Some(key);
    }

    /// Force the next root resolution to re-check existence, used by an
    /// explicit refresh.
    fn forget_root_key(&mut self) {
        self.root_key = None;
    }

    /// Whether the root is known but its top level still has to be read (the
    /// previous scan failed). A failed scan is never cached as an empty,
    /// loaded directory, so the next sync retries it.
    fn root_scan_pending(&self) -> bool {
        self.root
            .as_ref()
            .is_some_and(|root| !self.loaded.contains(root))
    }

    /// Look up an item anywhere in the model by its path id.
    pub fn find_item(&self, id: &Path) -> Option<&TreeItem> {
        let id = id.to_string_lossy();
        fn walk<'a>(items: &'a [TreeItem], id: &str) -> Option<&'a TreeItem> {
            for item in items {
                if item.id.as_ref() == id {
                    return Some(item);
                }
                if let Some(found) = walk(&item.children, id) {
                    return Some(found);
                }
            }
            None
        }
        walk(&self.items, id.as_ref())
    }

    /// Mutable lookup, for filling in children and flags.
    fn find_item_mut(&mut self, id: &Path) -> Option<&mut TreeItem> {
        fn walk<'a>(items: &'a mut [TreeItem], id: &str) -> Option<&'a mut TreeItem> {
            for item in items.iter_mut() {
                if item.id.as_ref() == id {
                    return Some(item);
                }
                if let Some(found) = walk(&mut item.children, id) {
                    return Some(found);
                }
            }
            None
        }
        let id = id.to_string_lossy();
        walk(&mut self.items, id.as_ref())
    }

    /// Whether `dir` is a directory of this model whose children still need
    /// loading.
    fn needs_children(&self, dir: &Path) -> bool {
        if self.loaded.contains(dir) {
            return false;
        }
        self.find_item(dir).is_some_and(|item| item.is_folder())
    }

    /// Scan `dir` and attach its children to the model, unless they are
    /// already loaded. Returns whether the model changed.
    pub fn load_children(&mut self, dir: &Path) -> bool {
        if !self.needs_children(dir) {
            return false;
        }
        // A failing scan must leave the folder unloaded. Caching an empty
        // child list would hide the folder's real contents until an unrelated
        // refresh, and the next expansion should retry instead.
        let Ok(entries) = scan_directory(dir) else {
            return false;
        };
        let Some(item) = self.find_item_mut(dir) else {
            return false;
        };
        item.children = entries_to_tree_items(&entries);
        self.loaded.insert(dir.to_path_buf());
        true
    }

    /// Load every directory on the way to `path` so the tree can show it.
    /// Returns whether `path` itself is part of the model afterwards.
    pub fn reveal(&mut self, path: &Path) -> bool {
        let Some(root) = self.root.clone() else {
            return false;
        };
        let Ok(relative) = path.strip_prefix(&root) else {
            return false;
        };
        let Some(ancestors) = relative.parent() else {
            return false;
        };
        let mut current = root;
        for component in ancestors.components() {
            current.push(component);
            self.load_children(&current);
        }
        let Some(parent) = path.parent() else {
            return false;
        };
        self.load_children(parent);
        self.find_item(path).is_some()
    }

    /// Paths of the directories the model currently shows as expanded.
    fn expanded_paths(&self) -> HashSet<PathBuf> {
        fn walk(items: &[TreeItem], out: &mut HashSet<PathBuf>) {
            for item in items {
                if item.is_folder() && item.is_expanded() {
                    out.insert(PathBuf::from(item.id.as_ref()));
                    walk(&item.children, out);
                }
            }
        }
        let mut out = HashSet::new();
        walk(&self.items, &mut out);
        out
    }

    /// Ids of every entry the model would show right now, in display order:
    /// the flat list a fully expanded walk produces.
    pub fn visible_ids(&self) -> Vec<String> {
        fn walk(items: &[TreeItem], out: &mut Vec<String>) {
            for item in items {
                out.push(item.id.to_string());
                if item.is_folder() && item.is_expanded() {
                    walk(&item.children, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, &mut out);
        out
    }

    /// Rescan the root and every expanded directory in place, keeping which
    /// folders are expanded and which files are selected.
    pub fn refresh(&mut self) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let expanded = self.expanded_paths();
        self.set_root(Some(root));
        Self::reload_expanded(&mut self.items, &expanded, &mut self.loaded);
    }

    /// Restore expansion and rescan the children of every directory in
    /// `expanded`, walking the freshly rebuilt root level.
    fn reload_expanded(
        items: &mut [TreeItem],
        expanded: &HashSet<PathBuf>,
        loaded: &mut HashSet<PathBuf>,
    ) {
        for item in items.iter_mut() {
            if !item.is_folder() {
                continue;
            }
            let path = PathBuf::from(item.id.as_ref());
            if !expanded.contains(&path) {
                continue;
            }
            set_expanded(item, true);
            if let Ok(entries) = scan_directory(&path) {
                item.children = entries_to_tree_items(&entries);
                loaded.insert(path.clone());
                Self::reload_expanded(&mut item.children, expanded, loaded);
            } else {
                item.children = Vec::new();
                loaded.remove(&path);
            }
        }
    }
}

use crate::ToggleTree;
use crate::assets::Lucide;
use crate::controls::{PANEL_HEADER_HEIGHT, SMALL_TEXT};
use crate::workspace::WorkspaceView;

impl WorkspaceView {
    /// The directory the tree is rooted at, in strict priority order: the
    /// folder opened with「打开目录…」while it still exists on disk; else
    /// the pinned preview entry's folder while the pin exists and its file
    /// still sits on disk; else the active document's folder.
    /// A stale manual pin (its folder deleted) falls through to the
    /// automatic semantics, the same way a deleted pinned entry does, so a
    /// removed folder never leaves the tree empty on purpose. Without any
    /// of the three the tree stays empty.
    pub(crate) fn tree_root_dir(&self) -> Option<PathBuf> {
        if let Some(pinned_root) = self.pinned_tree_root.as_deref()
            && pinned_root.is_dir()
        {
            return Some(pinned_root.to_path_buf());
        }
        if let Some(pinned) = self.pinned_entry.as_deref()
            && pinned.is_file()
        {
            return pinned.parent().map(Path::to_path_buf);
        }
        self.active_doc()
            .file_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    }

    /// The「打开目录…」core, shared by the directory chooser, the empty
    /// tree's button, the tests and the agent command: root the tree at
    /// `dir`, above the pinned entry and the active document, and remember
    /// the folder ([`Settings::workspace_folder`]) so the next launch opens
    /// it again while it still exists.
    pub(crate) fn pin_tree_root_to(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if self.pinned_tree_root.as_deref() == Some(dir.as_path()) {
            return;
        }
        self.pinned_tree_root = Some(dir.clone());
        self.settings.workspace_folder = Some(dir);
        self.save_settings();
        cx.notify();
    }

    /// The「打开目录…」command once a folder is chosen: root the tree there
    /// and bring the tree panel up, since a folder one cannot see is of no
    /// use.
    pub(crate) fn open_folder(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pin_tree_root_to(dir, cx);
        if !self.settings.tree_visible {
            self.set_tree_visible(true, window, cx);
        }
    }

    /// The「关闭目录」command and tree-header button: forget the opened
    /// folder so the root falls back to the pinned entry, then the active
    /// document. Re-rooting happens on the next render through
    /// [`Self::sync_tree`], like every other root change.
    pub(crate) fn unpin_tree_root(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if self.pinned_tree_root.take().is_none() {
            return;
        }
        self.settings.workspace_folder = None;
        self.save_settings();
        cx.notify();
    }

    /// Test hook: the directory chooser cannot be driven in every headless
    /// run, so the pin core is callable directly.
    #[doc(hidden)]
    pub fn pin_tree_root_for_testing(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.pin_tree_root_to(dir, cx);
    }

    /// The file the tree highlights: the active document, when it lives
    /// inside the tree's root.
    fn tree_highlight_target(&self) -> Option<PathBuf> {
        let path = self.active_doc().file_path.clone()?;
        match self.tree_model.root() {
            Some(root) if path.starts_with(root) => Some(path),
            _ => None,
        }
    }

    /// The path-only inputs that select the tree root. No filesystem call is
    /// made here; the cached root is reused while these stay the same.
    fn tree_root_key(&self) -> TreeRootKey {
        TreeRootKey {
            pinned_root: self.pinned_tree_root.clone(),
            pinned_entry: self.pinned_entry.clone(),
            active_file: self.active_doc().file_path.clone(),
        }
    }

    /// Resolve the tree root, reusing the cached one when the selecting
    /// inputs did not change. `tree_root_dir` stats the pinned paths, so
    /// calling it only on input changes keeps a repaint from touching the
    /// filesystem.
    fn resolve_tree_root(&mut self) -> Option<PathBuf> {
        let key = self.tree_root_key();
        if let Some(cached) = self.tree_model.root_for_key(&key) {
            return cached;
        }
        let root = self.tree_root_dir();
        self.tree_model.remember_root_key(key);
        root
    }

    /// Keep the model and its mirror in the shared tree state in step with
    /// the tree root (the opened folder when there is one, else the pinned
    /// entry's folder, else the active document's): a new folder becomes
    /// the root, a tab switch moves the highlight (loading whatever the path
    /// needs).
    pub(crate) fn sync_tree(&mut self, cx: &mut Context<Self>) {
        let root = self.resolve_tree_root();
        let mut root_moved = false;
        // A root whose scan failed is retried, never cached as an empty
        // loaded directory.
        let retry_root = self.tree_model.root_scan_pending();
        if self.tree_model.root() != root.as_deref() || retry_root {
            self.tree_model.set_root(root);
            self.tree_highlight = None;
            root_moved = true;
        }
        let want = self.tree_highlight_target();
        // A root move with nothing left to highlight (the active document
        // lives outside the pinned root) must still push the rescanned
        // items, or the shared state would keep showing the old folder.
        if root_moved || self.tree_highlight != want {
            if let Some(path) = want.as_deref() {
                self.tree_model.reveal(path);
            }
            self.tree_highlight = want;
            self.push_tree_items(cx);
        }
    }

    /// Mirror the model into the tree state and reselect the highlighted
    /// document. Expansion flags live in cells shared between the model and
    /// the tree state, so they survive the rebuild.
    fn push_tree_items(&mut self, cx: &mut Context<Self>) {
        let items = self.tree_model.items().to_vec();
        let selected = self
            .tree_highlight
            .as_deref()
            .and_then(|path| self.tree_model.find_item(path))
            .cloned();
        self.tree_state.update(cx, |state, cx| {
            state.set_items(items, cx);
            if let Some(item) = selected {
                // Selecting expands the ancestors through the shared cells,
                // which is exactly what `reveal` prepared the model for.
                state.set_selected_item(Some(&item), cx);
            }
        });
    }

    /// A folder expanded: read its children once, then rebuild the mirror.
    pub(crate) fn on_tree_event(&mut self, event: &gpui_base::TreeEvent, cx: &mut Context<Self>) {
        let gpui_base::TreeEvent::Expanded(id) = event else {
            return;
        };
        let path = PathBuf::from(id.as_ref());
        if !self.tree_model.load_children(&path) {
            return;
        }
        self.push_tree_items(cx);
    }

    /// Re-read the root and every expanded folder, then restore the
    /// highlight.
    pub(crate) fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        // An explicit refresh re-checks whether the pinned paths still exist
        // instead of trusting the cached root selection.
        self.tree_model.forget_root_key();
        let root = self.resolve_tree_root();
        if self.tree_model.root() != root.as_deref() || self.tree_model.root_scan_pending() {
            self.tree_model.set_root(root);
        } else {
            self.tree_model.refresh();
        }
        self.tree_highlight = None;
        let want = self.tree_highlight_target();
        if let Some(path) = want.as_deref() {
            self.tree_model.reveal(path);
        }
        self.tree_highlight = want;
        self.push_tree_items(cx);
        cx.notify();
    }

    pub fn set_tree_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if self.settings.tree_visible == visible {
            return;
        }
        self.settings.tree_visible = visible;
        self.save_settings();
        if visible {
            // Scan the root right away so the first painted frame is full.
            self.sync_tree(cx);
        } else {
            // Typing belongs back in the document.
            self.focus_editor(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn toggle_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = !self.settings.tree_visible;
        self.set_tree_visible(visible, window, cx);
    }

    /// The directory tree as the window's leftmost column, mounted at the
    /// workspace root beside the whole main area, or `None` while it is
    /// fully hidden. Same slide-in treatment as the symbol panel: the
    /// column widens with the slide progress, pushing the main area aside
    /// instead of covering it. The tree lives outside the editor pane and
    /// the preview pane, so its position is independent of the preview
    /// side and of the panes' visibility.
    pub(crate) fn render_tree_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.settings.tree_visible {
            self.tree_naming_lost_focus(window, cx);
            self.sync_tree(cx);
        }
        let presence = Presence::new("tree-panel", self.settings.tree_visible)
            .transition(Transition::new(MOTION))
            .sample(window, cx);
        if !presence.should_render() {
            return None;
        }
        let progress = presence.progress;
        let theme = cx.theme().clone();

        let empty = self.tree_model.root().is_none();
        let state = self.tree_state.clone();
        let workspace = cx.entity().downgrade();
        let menu_workspace = workspace.clone();
        // The row being named, for its renderer: the box lives in the row
        // while the naming lasts.
        let naming = self
            .tree_naming
            .as_ref()
            .map(|naming| (naming.path.clone(), naming.input.clone()));
        // Snapshots the row renderer reads per entry; the workspace entity
        // is unreachable from the render closure's `&mut App`.
        let dirty: HashSet<PathBuf> = self
            .documents
            .iter()
            .filter(|doc| doc.dirty)
            .filter_map(|doc| doc.file_path.clone())
            .collect();
        // The header reports where the tree actually is right now (manual
        // pin, pinned entry or active folder), abbreviated the way the
        // window title abbreviates the home directory. The label doubles as
        // the flex spacer when no root exists yet.
        let root_label = self
            .tree_model
            .root()
            .map(crate::title_bar::abbreviate_home);
        let manually_pinned = self.pinned_tree_root.is_some();

        let mut panel = v_flex()
            .id("tree-drawer")
            .debug_selector(|| "tree-panel".into())
            .role(Role::Complementary)
            .aria_label("目录树")
            // The name box's Enter and Escape are caught here, on the way
            // down, before the box sees them: its own Enter event arrives
            // after the keystroke's text input, which would delete the
            // selected stem first, and its Escape is an action that
            // propagates rather than an event. Same arrangement as the
            // goto-line dialog.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.tree_naming.is_none() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "enter" => {
                        window.prevent_default();
                        cx.stop_propagation();
                        this.confirm_tree_naming(window, cx);
                    }
                    "escape" => {
                        window.prevent_default();
                        cx.stop_propagation();
                        this.cancel_tree_naming(window, cx);
                    }
                    _ => {}
                }
            }))
            // Clicks inside the drawer belong to the tree; without this
            // they also reach the editor underneath and move its caret.
            .occlude()
            .relative()
            .h_full()
            .flex_none()
            .w(px(PANEL_WIDTH))
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .opacity(progress)
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(px(PANEL_HEADER_HEIGHT))
                    .px(px(12.0))
                    .child(
                        Lucide::FolderTree
                            .svg()
                            .flex_none()
                            .size(px(14.0))
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child("目录"),
                    )
                    .child(div().id("tree-root-path").min_w_0().flex_1().when_some(
                        root_label,
                        |label, text| {
                            let tooltip_text = text.clone();
                            label
                                .truncate()
                                .text_size(px(SMALL_TEXT))
                                .text_color(theme.muted_foreground)
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tooltip_text.clone()).build(window, cx)
                                })
                                .child(text)
                        },
                    ))
                    .when(manually_pinned, |header| {
                        header.child(
                            Button::new("tree-unpin")
                                .ghost()
                                .xsmall()
                                .debug_selector(|| "tree-unpin".to_string())
                                .icon(Lucide::PinOff)
                                .tooltip("关闭目录")
                                .on_click(cx.listener(|this, _, _, cx| this.unpin_tree_root(cx))),
                        )
                    })
                    .when(!empty, |header| {
                        header
                            .child(
                                Button::new("tree-new-file")
                                    .ghost()
                                    .xsmall()
                                    .debug_selector(|| "tree-new-file".to_string())
                                    .icon(Lucide::FilePlus)
                                    .tooltip("新建文件")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.new_tree_file_in_root(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("tree-new-folder")
                                    .ghost()
                                    .xsmall()
                                    .debug_selector(|| "tree-new-folder".to_string())
                                    .icon(Lucide::FolderPlus)
                                    .tooltip("新建文件夹")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.new_tree_folder_in_root(window, cx)
                                    })),
                            )
                    })
                    .child(
                        Button::new("tree-refresh")
                            .ghost()
                            .xsmall()
                            .debug_selector(|| "tree-refresh".to_string())
                            .icon(Lucide::RefreshCw)
                            .tooltip("刷新目录")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_tree(cx))),
                    )
                    .child(
                        Button::new("tree-close")
                            .ghost()
                            .xsmall()
                            .debug_selector(|| "tree-close".to_string())
                            .icon(Lucide::X)
                            .tooltip_with_action("关闭目录树", &ToggleTree, None)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_tree_visible(false, window, cx)
                            })),
                    ),
            );
        if empty {
            // No folder to show yet: offer the way in instead of only
            // describing it. Opening a single file roots the tree at that
            // file's folder by itself.
            panel = panel.child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .px(px(16.0))
                    .text_size(px(SMALL_TEXT))
                    .text_color(theme.muted_foreground)
                    .child("打开一个目录，在这里浏览和新建文件")
                    .child(
                        Button::new("tree-open-folder")
                            .outline()
                            .small()
                            .debug_selector(|| "tree-open-folder".to_string())
                            .label("打开目录…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.handle_pin_tree_root(window, cx)
                            })),
                    ),
            );
        } else {
            panel = panel.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .px(px(4.0))
                    .pb(px(8.0))
                    .child(
                        tree(&state, move |ix, entry, _, _, cx| {
                            tree_row(ix, entry, &dirty, naming.as_ref(), workspace.clone(), cx)
                        })
                        .context_menu(move |_, entry, menu, _, _| {
                            tree_context_menu(entry, menu, menu_workspace.clone())
                        }),
                    ),
            );
        }

        // Why the name box refused the last confirmation, for as long as
        // the box stays up.
        if let Some(error) = self
            .tree_naming
            .as_ref()
            .and_then(|naming| naming.error.clone())
        {
            panel = panel.child(
                div()
                    .debug_selector(|| "tree-naming-error".into())
                    .flex_none()
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_size(px(SMALL_TEXT))
                    .text_color(theme.danger)
                    .child(error),
            );
        }

        // The bottom collapse strip: a short bar along the panel's lower
        // edge with its own「收起目录树」button, so the tree can be folded
        // from inside it as well as through the header's close button.
        panel = panel.child(
            h_flex()
                .flex_none()
                .h(px(COLLAPSE_STRIP_HEIGHT))
                .items_center()
                .px(px(6.0))
                .child(
                    Button::new("tree-collapse")
                        .ghost()
                        .xsmall()
                        .debug_selector(|| "tree-collapse".to_string())
                        .icon(Lucide::FolderTree)
                        .tooltip_with_action("收起目录树", &ToggleTree, None)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_tree_visible(false, window, cx)
                        })),
                ),
        );

        Some(
            div()
                .debug_selector(|| "tree-column".into())
                .flex_none()
                .h_full()
                .overflow_hidden()
                // The column widens with the slide progress, so the main
                // area beside it is pushed aside instead of covered: the
                // gutter and the line starts stay readable while the tree
                // is open.
                .w(px(PANEL_WIDTH * progress))
                .child(h_flex().size_full().justify_start().child(panel))
                .into_any_element(),
        )
    }
}

/// One row of the tree: a chevron for folders, a file or folder icon, the
/// name, and an unsaved dot for open-and-dirty documents. Clicking a file
/// opens it in its tab; folders toggle through the tree's own handler.
/// The row being named shows the name box in place of its label.
fn tree_row(
    ix: usize,
    entry: &TreeEntry,
    dirty: &HashSet<PathBuf>,
    naming: Option<&(PathBuf, Entity<InputState>)>,
    workspace: gpui::WeakEntity<WorkspaceView>,
    cx: &mut gpui::App,
) -> ListItem {
    use gpui::ParentElement as _;

    let theme = cx.theme().clone();
    let item = entry.item();
    let depth = entry.depth();
    let expanded = entry.is_expanded();
    let is_dir = item.is_folder();
    let name: SharedString = item.label.clone();
    let path = PathBuf::from(item.id.as_ref());
    let dirty = !is_dir && dirty.contains(&path);
    let naming_input = naming
        .filter(|(named, _)| named == &path)
        .map(|(_, input)| input.clone());

    let icon = if is_dir {
        Lucide::Folder
    } else if name.ends_with(".typ") {
        Lucide::FileText
    } else {
        Lucide::File
    };

    let mut row = ListItem::new(ix)
        .h(px(ROW_HEIGHT))
        .pl(px(6.0 + depth as f32 * DEPTH_INDENT))
        .rounded(px(6.0))
        .text_size(px(12.0));
    if !is_dir {
        row = row.on_click(move |_, window, cx| {
            if let Some(workspace) = workspace.upgrade() {
                workspace.update(cx, |this, cx| {
                    this.open_path_in_background(path.clone(), window, cx);
                });
            }
        });
    }
    let content = h_flex()
        .min_w_0()
        .flex_1()
        .items_center()
        .gap(px(4.0))
        .child(
            // The chevron column keeps file labels aligned with the
            // folder labels next to them.
            div()
                .flex_none()
                .w(px(14.0))
                .flex()
                .justify_center()
                .children(is_dir.then(|| {
                    let chevron = if expanded {
                        Lucide::ChevronDown
                    } else {
                        Lucide::ChevronRight
                    };
                    chevron
                        .svg()
                        .size(px(12.0))
                        .text_color(theme.muted_foreground)
                })),
        )
        .child(
            icon.svg()
                .flex_none()
                .size(px(13.0))
                .text_color(theme.muted_foreground),
        )
        .child(match naming_input {
            Some(input) => div()
                .debug_selector(|| "tree-naming-input".into())
                .min_w_0()
                .flex_1()
                .child(
                    Input::new(&input)
                        .h(px(ROW_HEIGHT - 6.0))
                        .text_size(px(12.0))
                        .aria_label("名称"),
                )
                .into_any_element(),
            None => {
                let id = name.clone();
                div()
                    .debug_selector(move || format!("tree-item-{}", id))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(theme.foreground)
                    .child(name.clone())
                    .into_any_element()
            }
        })
        .when_some(
            dirty.then(|| {
                let id = name.clone();
                div()
                    .debug_selector(move || format!("tree-dirty-{}", id))
                    .flex_none()
                    .size(px(5.0))
                    .ml(px(4.0))
                    .rounded_full()
                    .bg(theme.muted_foreground)
            }),
            |row, dot| row.child(dot),
        );
    row.child(content)
}

/// The tree's row menu: creating inside a folder is offered on the
/// folder's own row, while renaming, revealing and deleting apply to
/// files and folders alike.
fn tree_context_menu(
    entry: &TreeEntry,
    menu: PopupMenu,
    workspace: gpui::WeakEntity<WorkspaceView>,
) -> PopupMenu {
    let item = entry.item();
    let path = PathBuf::from(item.id.as_ref());
    let mut menu = menu;
    if item.is_folder() {
        let folder = path.clone();
        menu = menu
            .item(tree_menu_item("新建文件", &workspace, {
                let folder = folder.clone();
                move |this, window, cx| this.new_tree_file_in(&folder, window, cx)
            }))
            .item(tree_menu_item(
                "新建文件夹",
                &workspace,
                move |this, window, cx| this.new_tree_folder_in(&folder, window, cx),
            ))
            .separator();
    }
    let rename = path.clone();
    let reveal = path.clone();
    let delete = path;
    menu.item(tree_menu_item(
        "重命名",
        &workspace,
        move |this, window, cx| this.rename_tree_path(rename.clone(), window, cx),
    ))
    .separator()
    .item(tree_menu_item(
        crate::reveal_menu_label(),
        &workspace,
        move |this, _, cx| this.reveal_path(&reveal, cx),
    ))
    .separator()
    .item(PopupMenuItem::new("删除").danger().on_click({
        let workspace = workspace.clone();
        move |_, window, cx| {
            workspace
                .update(cx, |this, cx| {
                    this.delete_tree_path(delete.clone(), window, cx)
                })
                .ok();
        }
    }))
}

/// A menu item that runs `run` on the workspace when clicked.
fn tree_menu_item(
    label: &'static str,
    workspace: &gpui::WeakEntity<WorkspaceView>,
    run: impl Fn(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
) -> PopupMenuItem {
    let workspace = workspace.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        workspace.update(cx, |this, cx| run(this, window, cx)).ok();
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn hidden_files_and_build_artifacts_are_filtered() {
        for hidden in [".git", ".env", ".DS_Store", ".hidden-dir"] {
            assert!(!entry_visible(hidden), "{hidden} must be hidden");
        }
        for artifact in [
            "target",
            "node_modules",
            "dist",
            "build",
            "__pycache__",
            "out",
        ] {
            assert!(!entry_visible(artifact), "{artifact} must be hidden");
        }
        for visible in ["main.typ", "README.md", "src", "Target", "build2", "分布"] {
            assert!(entry_visible(visible), "{visible} must be visible");
        }
    }

    #[test]
    fn scan_orders_directories_first_and_names_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("main.typ"), "= x\n");
        write(&root.join("README.md"), "x");
        write(&root.join("Beta.typ"), "x");
        fs::create_dir(root.join("assets")).unwrap();
        fs::create_dir(root.join("target")).unwrap();
        write(&root.join(".env"), "secret");

        let entries = scan_directory(root).unwrap();
        assert_eq!(
            entries,
            vec![
                FsEntry {
                    name: "assets".to_string(),
                    path: root.join("assets"),
                    kind: EntryKind::Dir,
                },
                FsEntry {
                    name: "Beta.typ".to_string(),
                    path: root.join("Beta.typ"),
                    kind: EntryKind::File,
                },
                FsEntry {
                    name: "main.typ".to_string(),
                    path: root.join("main.typ"),
                    kind: EntryKind::File,
                },
                FsEntry {
                    name: "README.md".to_string(),
                    path: root.join("README.md"),
                    kind: EntryKind::File,
                },
            ],
            "directory first, then files case-insensitively, hidden and build entries gone"
        );
    }

    #[test]
    fn missing_directory_is_an_error_and_empties_are_ok() {
        assert!(scan_directory(Path::new("/no/such/dir")).is_err());
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(scan_directory(dir.path()).unwrap(), Vec::new());
    }

    #[test]
    fn tree_items_mark_directories_and_id_by_path() {
        let entries = vec![
            FsEntry {
                name: "src".to_string(),
                path: PathBuf::from("/p/src"),
                kind: EntryKind::Dir,
            },
            FsEntry {
                name: "main.typ".to_string(),
                path: PathBuf::from("/p/main.typ"),
                kind: EntryKind::File,
            },
        ];
        let items = entries_to_tree_items(&entries);
        assert!(items[0].is_folder());
        assert!(!items[0].is_expanded(), "folders start collapsed");
        assert!(!items[1].is_folder());
        assert_eq!(items[0].id.as_ref(), "/p/src");
        assert_eq!(items[1].label.as_ref(), "main.typ");
    }

    #[test]
    fn root_scan_stays_shallow_until_a_folder_loads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("main.typ"), "= x\n");
        write(&root.join("sub").join("nested.typ"), "= deep\n");

        let mut model = TreeModel::default();
        model.set_root(Some(root.to_path_buf()));

        let ids = model.visible_ids();
        assert_eq!(ids.len(), 2, "root level only: {ids:?}");
        assert!(
            model
                .find_item(&root.join("sub").join("nested.typ"))
                .is_none(),
            "lazy: the nested file must not be in the model yet"
        );

        assert!(model.load_children(&root.join("sub")), "first load changes");
        assert!(
            !model.load_children(&root.join("sub")),
            "second load is a no-op"
        );
        assert!(
            model
                .find_item(&root.join("sub").join("nested.typ"))
                .is_some(),
            "the nested file is part of the model now"
        );
    }

    #[test]
    fn reveal_loads_ancestors_and_reports_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("a").join("b").join("keep.typ"), "= x\n");

        let mut model = TreeModel::default();
        model.set_root(Some(root.to_path_buf()));
        assert!(
            model.reveal(&root.join("a").join("b").join("keep.typ")),
            "a real file reveals"
        );
        assert!(
            model
                .find_item(&root.join("a").join("b").join("keep.typ"))
                .is_some(),
            "the whole chain is loaded"
        );
        assert!(
            !model.reveal(&root.join("a").join("b").join("gone.typ")),
            "a missing file reveals to nothing"
        );

        let outside = dir.path().parent().unwrap().to_path_buf();
        assert!(
            !model.reveal(&outside.join("elsewhere.typ")),
            "outside root"
        );
    }

    #[test]
    fn refresh_rescans_loaded_levels_and_keeps_expansion() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("sub").join("old.typ"), "= x\n");

        let mut model = TreeModel::default();
        model.set_root(Some(root.to_path_buf()));
        model.load_children(&root.join("sub"));
        set_expanded(model.find_item_mut(&root.join("sub")).unwrap(), true);

        // New files appear on disk: a fresh top-level file and one in sub,
        // while an existing one is deleted.
        write(&root.join("new.typ"), "= n\n");
        write(&root.join("sub").join("added.typ"), "= a\n");
        fs::remove_file(root.join("sub").join("old.typ")).unwrap();
        model.refresh();

        let ids = model.visible_ids();
        assert!(ids.contains(&root.join("new.typ").to_string_lossy().into_owned()));
        assert!(
            ids.contains(
                &root
                    .join("sub")
                    .join("added.typ")
                    .to_string_lossy()
                    .into_owned()
            ),
            "the expanded folder was rescanned: {ids:?}"
        );
        assert!(
            !ids.contains(
                &root
                    .join("sub")
                    .join("old.typ")
                    .to_string_lossy()
                    .into_owned()
            ),
            "a deleted file disappears"
        );

        // Collapsed folders stay collapsed and unloaded.
        fs::create_dir(root.join("other")).unwrap();
        write(&root.join("other").join("inner.typ"), "= i\n");
        model.refresh();
        assert!(
            !model.visible_ids().contains(
                &root
                    .join("other")
                    .join("inner.typ")
                    .to_string_lossy()
                    .into_owned()
            )
        );
        assert!(
            model
                .visible_ids()
                .contains(&root.join("other").to_string_lossy().into_owned()),
            "the new folder itself shows at the root level"
        );
    }

    #[test]
    fn set_root_none_clears_the_model() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("x.typ"), "x");
        let mut model = TreeModel::default();
        model.set_root(Some(dir.path().to_path_buf()));
        assert_eq!(model.visible_ids().len(), 1);
        model.set_root(None);
        assert!(model.root().is_none());
        assert!(model.visible_ids().is_empty());
    }

    #[test]
    fn failed_root_scan_is_pending_not_cached_as_an_empty_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("created-later");
        let mut model = TreeModel::default();
        model.set_root(Some(root.clone()));
        assert_eq!(model.root(), Some(root.as_path()));
        assert!(
            model.root_scan_pending(),
            "a failed root scan must remain retryable"
        );
        assert!(model.visible_ids().is_empty());

        // The directory appears; the retried scan loads it.
        fs::create_dir(&root).unwrap();
        write(&root.join("main.typ"), "= x\n");
        model.set_root(Some(root.clone()));
        assert!(!model.root_scan_pending());
        assert_eq!(
            model.visible_ids(),
            vec![root.join("main.typ").to_string_lossy().into_owned()]
        );
    }

    #[test]
    fn failed_child_scan_is_not_cached_and_can_be_retried() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("sub")).unwrap();
        let mut model = TreeModel::default();
        model.set_root(Some(root.to_path_buf()));

        // The folder vanishes after the root was scanned, so expanding it
        // fails. That failure must not be remembered as an empty loaded dir.
        fs::remove_dir(root.join("sub")).unwrap();
        assert!(!model.load_children(&root.join("sub")));

        // It comes back with content; the next attempt reads it.
        fs::create_dir(root.join("sub")).unwrap();
        let inside = root.join("sub").join("inside.typ");
        write(&inside, "= in\n");
        assert!(model.load_children(&root.join("sub")));
        assert!(
            model.find_item(&inside).is_some(),
            "the retried scan loaded the child"
        );
    }

    #[test]
    fn root_resolution_is_cached_per_input_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = TreeModel::default();
        let key = TreeRootKey {
            pinned_root: Some(dir.path().to_path_buf()),
            pinned_entry: None,
            active_file: None,
        };
        model.set_root(Some(dir.path().to_path_buf()));
        model.remember_root_key(key.clone());
        assert_eq!(
            model.root_for_key(&key),
            Some(Some(dir.path().to_path_buf()))
        );
        let changed = TreeRootKey {
            active_file: Some(dir.path().join("other.typ")),
            ..key.clone()
        };
        assert_eq!(
            model.root_for_key(&changed),
            None,
            "changed inputs force a fresh root resolution"
        );
        model.forget_root_key();
        assert_eq!(model.root_for_key(&key), None);
    }
}
