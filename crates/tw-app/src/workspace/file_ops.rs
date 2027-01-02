//! File operations behind the directory tree: creating files and folders
//! under a chosen folder, naming them (or renaming existing entries) in
//! the row itself, and moving entries to the system trash. Every operation
//! that moves a path on disk ends with the same state repair the save
//! paths use: open documents, the pinned entry, the recent list and the
//! language-server entries all follow the file to its new name, without
//! touching any buffer.

use super::*;
use tw_text::paths::{invalid_name_reason, unique_child_path};

/// Default name of a freshly created file; a taken name is numbered.
pub(crate) const NEW_FILE_NAME: &str = "未命名.typ";
/// Default name of a freshly created folder, numbered the same way.
const NEW_FOLDER_NAME: &str = "新建文件夹";

/// What a tree row's inline name box is set to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NamingKind {
    /// The file was just created under its default name (and opened in a
    /// tab); confirming renames it to the typed name.
    NewFile,
    /// The same for a folder.
    NewFolder,
    /// An existing entry changes its name; nothing happens on disk until
    /// a valid name is confirmed.
    Rename,
}

/// A tree row being named inline: the entry on disk (the default-named
/// new file or folder, or the path being renamed), the name box, and the
/// reason the last confirmation was refused, shown under the list while
/// set.
pub(crate) struct TreeNaming {
    pub(crate) path: PathBuf,
    pub(crate) input: Entity<InputState>,
    pub(crate) error: Option<String>,
    /// Whether the box has held the focus at a paint yet. The panel reads
    /// the focus on every paint to notice the box losing it
    /// ([`WorkspaceView::tree_naming_lost_focus`]); this flag keeps the
    /// very first paint, before the box is ever focused, from counting as
    /// a blur.
    pub(crate) focused_seen: bool,
}

/// Moves a path to the system trash, as a function type so tests can swap
/// in a plain removal instead of filling the developer's trash.
pub(crate) type TrashFn = fn(&Path) -> std::result::Result<(), String>;

/// The real deletion: the system trash, with the error rendered to text.
pub(crate) fn move_to_trash(path: &Path) -> std::result::Result<(), String> {
    trash::delete(path).map_err(|error| error.to_string())
}

/// Where the system puts deleted files, by platform: macOS calls it the
/// Trash, the others the recycle bin.
fn trash_noun() -> &'static str {
    if cfg!(target_os = "macos") {
        "废纸篓"
    } else {
        "回收站"
    }
}

/// The name of `path`'s last component, whatever its encoding.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Whether `path` is `root` itself or lives somewhere below it, compared
/// component by component.
fn lives_under(path: &Path, root: &Path) -> bool {
    path_is_within(path, root)
}

/// What confirming `typed` as the new name of `path` means: `Ok(None)`
/// when the name is unchanged, `Ok(Some(target))` when the entry moves to
/// `target`, `Err` with the reason when the name cannot be used.
fn naming_target(path: &Path, typed: &str) -> Result<Option<PathBuf>, String> {
    let typed = typed.trim();
    if typed == file_name(path) {
        return Ok(None);
    }
    if let Some(reason) = invalid_name_reason(typed) {
        return Err(reason.to_string());
    }
    let target = path.with_file_name(typed);
    // A name that differs only in case is a real rename on the
    // case-insensitive platforms (Windows, macOS) even though `exists()`
    // already reports the old entry; allow it. A different entry at the
    // target still refuses.
    if target.exists() && !paths_equal(path, &target) {
        return Err("已有同名的文件或文件夹".to_string());
    }
    Ok(Some(target))
}

/// The first open document with unsaved changes that is `path` itself or
/// lives below it, as a message naming it.
fn dirty_document_message(documents: &[OpenDocument], path: &Path) -> Option<String> {
    documents
        .iter()
        .find(|doc| {
            doc.dirty
                && doc
                    .file_path
                    .as_deref()
                    .is_some_and(|file| lives_under(file, path))
        })
        .map(|doc| {
            format!(
                "「{}」有未保存的修改，请先保存或关闭再删除",
                doc.file_path.as_deref().map(file_name).unwrap_or_default()
            )
        })
}

impl WorkspaceView {
    /// The tree header's「新建文件」: a new file directly under the tree's
    /// root folder.
    pub(crate) fn new_tree_file_in_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(root) = self.tree_root_dir() {
            self.new_tree_file_in(&root, window, cx);
        }
    }

    /// The tree header's「新建文件夹」: a new folder directly under the
    /// tree's root folder.
    pub(crate) fn new_tree_folder_in_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(root) = self.tree_root_dir() {
            self.new_tree_folder_in(&root, window, cx);
        }
    }

    /// Create an empty file in `dir` (numbered past existing names), open
    /// it in a tab right away, and let its name be typed in its tree row.
    /// The tab follows the rename when the name is confirmed.
    pub(crate) fn new_tree_file_in(
        &mut self,
        dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        let path = unique_child_path(dir, NEW_FILE_NAME);
        if let Err(error) = write_document_atomic(&path, "") {
            self.show_command_notice(format!("无法新建文件：{error}"), NoticeKind::Error, cx);
            return;
        }
        self.open_path(path.clone(), window, cx);
        self.refresh_tree(cx);
        self.begin_tree_naming(path, NamingKind::NewFile, window, cx);
    }

    /// [`Self::new_tree_file_in`] for a folder.
    pub(crate) fn new_tree_folder_in(
        &mut self,
        dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        let path = unique_child_path(dir, NEW_FOLDER_NAME);
        if let Err(error) = std::fs::create_dir(&path) {
            self.show_command_notice(format!("无法新建文件夹：{error}"), NoticeKind::Error, cx);
            return;
        }
        self.refresh_tree(cx);
        self.begin_tree_naming(path, NamingKind::NewFolder, window, cx);
    }

    /// Start renaming `path` in its row.
    pub(crate) fn rename_tree_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        self.begin_tree_naming(path, NamingKind::Rename, window, cx);
    }

    /// Put the name box on `path`: the entry's current name fills it with
    /// the stem selected (the extension survives typing over it; a
    /// folder's whole name is selected, since a dot in it is no
    /// extension), and the box takes focus. Only one row is named at a
    /// time; a box already open closes with the entry keeping its current
    /// name.
    fn begin_tree_naming(
        &mut self,
        path: PathBuf,
        kind: NamingKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_tree_naming(None, cx);
        let current = file_name(&path);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current.clone()));
        // A folder's name is one word even when it holds a dot, so only
        // file names keep their extension out of the selection.
        let folder = kind == NamingKind::NewFolder || (kind == NamingKind::Rename && path.is_dir());
        let stem_len = if folder {
            current.len()
        } else {
            Path::new(&current)
                .file_stem()
                .map(|stem| stem.len())
                .unwrap_or(current.len())
        };
        input.update(cx, |input, cx| {
            input.set_selections(vec![(0..stem_len, false)], cx);
        });
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            this.on_tree_naming_event(event, cx)
        })
        .detach();
        window.focus(&input.focus_handle(cx), cx);
        self.tree_naming = Some(TreeNaming {
            path,
            input,
            error: None,
            focused_seen: false,
        });
        cx.notify();
    }

    /// The name box reports a fresh keystroke: an earlier refusal is
    /// withdrawn. The box's own Enter event also lands here when the panel
    /// confirms the name first, and must not withdraw anything; Escape and
    /// the loss of focus never arrive here at all (see
    /// [`Self::tree_naming_lost_focus`]).
    fn on_tree_naming_event(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        if let Some(naming) = self.tree_naming.as_mut()
            && naming.error.take().is_some()
        {
            cx.notify();
        }
    }

    /// Called by the tree panel on every paint: confirm the typed name once
    /// the box has lost the focus it held, since a rename box that needs
    /// Enter is a box one can walk away from with nothing done. The input's
    /// own blur event is not what drives this: its focus listener is
    /// registered afresh on every paint and sits pending while the frame's
    /// focus events are dispatched, so the event is not reliably delivered.
    pub(crate) fn tree_naming_lost_focus(&mut self, window: &Window, cx: &mut Context<Self>) {
        let blurred = match self.tree_naming.as_mut() {
            Some(naming) => {
                if naming.input.focus_handle(cx).is_focused(window) {
                    naming.focused_seen = true;
                    false
                } else {
                    naming.focused_seen
                }
            }
            None => false,
        };
        if blurred {
            self.confirm_tree_naming_blurred(cx);
        }
    }

    /// Apply the typed name: renamed on disk, with every open document and
    /// remembered path following along. A refused name keeps the box up
    /// with the reason under the list. Runs from the tree panel's key
    /// handler on Enter.
    pub(crate) fn confirm_tree_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, typed)) = self.naming_input(cx) else {
            return;
        };
        match naming_target(&path, &typed) {
            Ok(None) => self.end_tree_naming(Some(window), cx),
            Ok(Some(target)) => match self.rename_entry(path, target, cx) {
                Ok(()) => self.end_tree_naming(Some(window), cx),
                Err(reason) => self.refuse_tree_naming(reason, cx),
            },
            Err(reason) => self.refuse_tree_naming(reason, cx),
        }
    }

    /// The box lost focus: a usable name is applied like on Enter, an
    /// unusable one leaves the entry as it is, with the reason said in the
    /// status bar since the box is gone.
    fn confirm_tree_naming_blurred(&mut self, cx: &mut Context<Self>) {
        let Some((path, typed)) = self.naming_input(cx) else {
            return;
        };
        let refused = match naming_target(&path, &typed) {
            Ok(None) => None,
            Ok(Some(target)) => self.rename_entry(path, target, cx).err(),
            Err(reason) => Some(reason),
        };
        self.end_tree_naming(None, cx);
        if let Some(reason) = refused {
            self.show_command_notice(format!("未重命名：{reason}"), NoticeKind::Error, cx);
        }
    }

    /// The path being named and the text currently in its box.
    fn naming_input(&self, cx: &App) -> Option<(PathBuf, String)> {
        let naming = self.tree_naming.as_ref()?;
        Some((
            naming.path.clone(),
            naming.input.read(cx).value().to_string(),
        ))
    }

    /// Rename `from` to `to` on disk and repair the workspace's paths.
    fn rename_entry(
        &mut self,
        from: PathBuf,
        to: PathBuf,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        // Any auto-save still pending for a document under the renamed
        // path is superseded first, and an auto-save already writing holds
        // the document's write lock until it finishes, so the rename never
        // races a write of the old name.
        self.supersede_writes_under(&from);
        let locks = self.write_locks_under(&from);
        let rename = {
            let _guards: Vec<_> = locks
                .iter()
                .map(|lock| {
                    lock.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                })
                .collect();
            std::fs::rename(&from, &to)
        };
        rename.map_err(|error| format!("无法重命名：{error}"))?;
        self.path_moved_on_disk(&from, &to, cx);
        Ok(())
    }

    /// Invalidate pending writes of every document whose file is `path`
    /// itself or lives below it.
    fn supersede_writes_under(&mut self, path: &Path) {
        let ids: Vec<u64> = self
            .documents
            .iter()
            .filter(|doc| {
                doc.file_path
                    .as_deref()
                    .is_some_and(|file| lives_under(file, path))
            })
            .map(|doc| doc.id)
            .collect();
        for id in ids {
            self.supersede_writes(id);
        }
    }

    /// The write locks of the documents under `path`, for a caller that is
    /// about to move or remove that path and must wait out an in-flight
    /// write of any of them.
    fn write_locks_under(&self, path: &Path) -> Vec<Arc<Mutex<()>>> {
        self.documents
            .iter()
            .filter(|doc| {
                doc.file_path
                    .as_deref()
                    .is_some_and(|file| lives_under(file, path))
            })
            .map(|doc| self.write_gate.lock_for(doc.id))
            .collect()
    }

    /// Keep the box up and show `reason` under the list.
    fn refuse_tree_naming(&mut self, reason: String, cx: &mut Context<Self>) {
        if let Some(naming) = self.tree_naming.as_mut() {
            naming.error = Some(reason);
        }
        cx.notify();
    }

    /// Escape: the box closes with the entry keeping its current name (a
    /// new file or folder keeps its default name).
    pub(crate) fn cancel_tree_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree_naming.is_some() {
            self.end_tree_naming(Some(window), cx);
        }
    }

    /// Close the name box and re-read the tree so the row shows the name
    /// the entry ended with. Focus returns to the editor only when the box
    /// still held it (Enter or Escape); after a blur it has moved on by
    /// itself and must not be pulled back, which is why the blur path
    /// passes no window.
    fn end_tree_naming(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(naming) = self.tree_naming.take() else {
            return;
        };
        if let Some(window) = window
            && naming.input.focus_handle(cx).is_focused(window)
        {
            self.focus_editor(window, cx);
        }
        self.refresh_tree(cx);
    }

    /// Ask before moving `path` to the trash. A file with unsaved changes
    /// is refused outright: deleting it would strand the edits.
    pub(crate) fn delete_tree_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        if let Some(message) = dirty_document_message(&self.documents, &path) {
            self.show_command_notice(message, NoticeKind::Error, cx);
            return;
        }
        let title = if path.is_dir() {
            "删除文件夹"
        } else {
            "删除文件"
        };
        let message = format!("「{}」将被移到{}。", file_name(&path), trash_noun());
        let prompt = window.prompt(
            PromptLevel::Warning,
            title,
            Some(&message),
            &[
                PromptButton::new(format!("移到{}", trash_noun())),
                PromptButton::cancel("取消"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(0) = prompt.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                if let Err(error) = this.trash_tree_path(path, window, cx) {
                    this.show_command_notice(error, NoticeKind::Error, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The confirmed deletion: close the (clean) documents that lived
    /// there, move the entry to the trash, and forget the path everywhere
    /// it was remembered. Also the agent `delete` command's downstream
    /// method; the refusal reasons come back instead of becoming notices.
    pub(crate) fn trash_tree_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !path.exists() {
            return Err(format!("{} 不存在", path.display()));
        }
        // The prompt was up for a while: the cheap dirty check runs again.
        if let Some(message) = dirty_document_message(&self.documents, &path) {
            return Err(message);
        }
        let open: Vec<u64> = self
            .documents
            .iter()
            .filter(|doc| {
                doc.file_path
                    .as_deref()
                    .is_some_and(|file| lives_under(file, &path))
            })
            .map(|doc| doc.id)
            .collect();
        // Move the entry to the trash first: a failed deletion must leave
        // every open tab exactly where it was, and a successful one must not
        // be reported while a write of the old path is still in flight.
        self.supersede_writes_under(&path);
        let locks = self.write_locks_under(&path);
        let trashed = {
            let _guards: Vec<_> = locks
                .iter()
                .map(|lock| {
                    lock.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                })
                .collect();
            (self.trash_delete)(&path)
        };
        trashed.map_err(|error| format!("无法删除：{error}"))?;
        for id in open {
            self.close_confirmed(id, window, cx);
        }
        let remembered_root = self
            .pinned_tree_root
            .as_deref()
            .is_some_and(|root| lives_under(root, &path));
        if self
            .pinned_entry
            .as_deref()
            .is_some_and(|pinned| lives_under(pinned, &path))
        {
            self.pinned_entry = None;
        }
        let before = self.settings.recent_files.len();
        self.settings
            .recent_files
            .retain(|recent| !lives_under(recent, &path));
        if remembered_root {
            self.pinned_tree_root = None;
            self.settings.workspace_folder = None;
        }
        if remembered_root || self.settings.recent_files.len() != before {
            self.save_settings();
            self.refresh_app_menus(cx);
        }
        self.refresh_tree(cx);
        Ok(())
    }

    /// `from` on disk is now `to`: every path the workspace remembers
    /// follows, and open documents recompile under their new name with the
    /// language server told, exactly as after a Save As -- buffers are not
    /// touched.
    fn path_moved_on_disk(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let moved = |path: &Path| replace_path_prefix(path, from, to);
        let touched: Vec<(u64, PathBuf, PathBuf)> = self
            .documents
            .iter()
            .filter_map(|doc| {
                let old = doc.file_path.as_deref()?;
                let new_path = moved(old)?;
                Some((doc.id, old.to_path_buf(), new_path))
            })
            .collect();
        let mut pinned_moved = false;
        if let Some(entry) = self.pinned_entry.as_deref().and_then(moved) {
            self.pinned_entry = Some(entry);
            pinned_moved = true;
        }
        let mut settings_changed = false;
        if let Some(root) = self.pinned_tree_root.as_deref().and_then(moved) {
            self.pinned_tree_root = Some(root.clone());
            self.settings.workspace_folder = Some(root);
            settings_changed = true;
        }
        for recent in &mut self.settings.recent_files {
            if let Some(new_path) = moved(recent) {
                *recent = new_path;
                settings_changed = true;
            }
        }
        if settings_changed {
            self.save_settings();
            self.refresh_app_menus(cx);
        }
        for (id, old_path, new_path) in touched {
            // The same helper Save As uses: kind, outline, highlighter,
            // language-server entry, compile of the entry (also when the
            // renamed document is a pinned one that is not focused) and the
            // tree refresh all follow the new path together.
            self.apply_document_path_change(id, Some(old_path.as_path()), &new_path, cx);
        }
        if pinned_moved && self.pinned_doc_index().is_none() {
            // A detached pin whose file was renamed has no tab to carry the
            // path change: its artifacts are stale, so drop them and compile
            // the new path (or settle it as Markdown) right away.
            self.clear_pinned_slots();
            self.reset_preview_follow();
            self.submit_entry(cx);
            self.sync_tree(cx);
            self.refresh_tree(cx);
            cx.notify();
        }
        // The renamed row itself moved even when no open tab or pinned entry
        // followed it, so the tree is re-read in every case (the agent
        // rename command relies on this too).
        self.sync_tree(cx);
        self.refresh_tree(cx);
    }

    /// Make document `id` live at `new_path`: recompute its kind from the
    /// extension, move the editor grammar, outline, compile pipeline and
    /// language-server entry along, and refresh the tree. Shared by Save As
    /// and a tree rename, so both move a `.typ` <-> `.md` change through the
    /// exact same sequence.
    ///
    /// A document leaving Typst has its old language-server entry closed and
    /// its providers cleared before the kind switches; the Markdown sync then
    /// finds nothing left to leak. A renamed pinned document recompiles even
    /// while another tab holds the focus.
    pub(crate) fn apply_document_path_change(
        &mut self,
        id: u64,
        old_path: Option<&Path>,
        new_path: &Path,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.document_index(id) else {
            return;
        };
        // The document moved to another path/kind: entry identity, outline,
        // diagnostics and text caches may all change.
        self.invalidate_diagnostics_cache();
        let text = self.documents[ix].editor_text(cx);
        let old_kind = old_path
            .map(|path| DocumentKind::of(Some(path)))
            .unwrap_or(self.documents[ix].kind);
        let new_kind = DocumentKind::of(Some(new_path));
        if old_kind == DocumentKind::Typst && new_kind == DocumentKind::Markdown {
            self.lsp_close_document(ix);
            self.clear_lsp_providers_for(ix, cx);
            self.documents[ix].lsp_diagnostics.clear();
        }
        {
            let doc = &mut self.documents[ix];
            doc.file_path = Some(new_path.to_path_buf());
            doc.kind = new_kind;
            doc.disk_snapshot = DiskSnapshot::stat(new_path);
            doc.outline_entries = outline_for(new_kind, &text);
            doc.compile_status = CompileStatus::Compiling;
            if old_kind != new_kind {
                // Artifacts of the old format do not describe the new one.
                doc.pages.clear();
                doc.page_sizes.clear();
                doc.last_output = None;
                doc.engine_diagnostics.clear();
                doc.lsp_diagnostics.clear();
                doc.compiled_version = 0;
            }
        }
        let language = new_kind.language();
        self.documents[ix].editor.update(cx, |ed, cx| {
            ed.set_highlighter(language, cx);
        });
        self.cache_file_text(new_path, &text);
        if let Some(old_path) = old_path {
            self.forget_file_text(old_path);
        }
        // The language server learns the new URI (closing the old entry and
        // opening the new one), or forgets the document entirely when the
        // new kind is Markdown.
        self.lsp_sync_document_uri(ix, &text, cx);
        // Compile the preview entry when this document is it: the focused
        // document without a pin, or the pinned document -- even while its
        // tab is not focused -- while a pin holds.
        let is_entry = self.pinned_doc_index() == Some(ix)
            || (self.pinned_entry.is_none() && self.focus_doc_index() == ix);
        if is_entry {
            self.submit_entry(cx);
        }
        self.apply_doc_diagnostics(ix, &text, cx);
        // The saved/renamed file is new on disk (a first save, a Save As to
        // another name or folder, or a renamed tree row): re-read the tree
        // now so it lists the file, following the root to the document's new
        // folder when the tree had none of its own.
        self.sync_tree(cx);
        self.refresh_tree(cx);
    }

    /// The agent `new-file` command: create an empty file at `path`. The
    /// name is validated, the parent must exist and the target must be
    /// free -- an agent states the final path instead of naming inline.
    pub(crate) fn agent_new_file(
        &mut self,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if let Some(reason) = invalid_name_reason(&file_name(&path)) {
            return Err(format!("{}：{reason}", path.display()));
        }
        if !path.parent().is_some_and(|parent| parent.is_dir()) {
            return Err(format!("父目录不存在：{}", path.display()));
        }
        if path.exists() {
            return Err(format!("{} 已存在", path.display()));
        }
        write_document_atomic(&path, "").map_err(|error| format!("无法新建文件：{error}"))?;
        self.refresh_tree(cx);
        Ok(())
    }

    /// The agent `new-folder` command, with the same rules.
    pub(crate) fn agent_new_folder(
        &mut self,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if let Some(reason) = invalid_name_reason(&file_name(&path)) {
            return Err(format!("{}：{reason}", path.display()));
        }
        if !path.parent().is_some_and(|parent| parent.is_dir()) {
            return Err(format!("父目录不存在：{}", path.display()));
        }
        if path.exists() {
            return Err(format!("{} 已存在", path.display()));
        }
        std::fs::create_dir(&path).map_err(|error| format!("无法新建文件夹：{error}"))?;
        self.refresh_tree(cx);
        Ok(())
    }

    /// The agent `rename` command: `to` is the entry's new name (not a
    /// path), validated and checked against the folder like the inline
    /// naming; every remembered path follows.
    pub(crate) fn agent_rename(
        &mut self,
        from: PathBuf,
        to: &str,
        cx: &mut Context<Self>,
    ) -> Result<PathBuf, String> {
        if !from.exists() {
            return Err(format!("{} 不存在", from.display()));
        }
        match naming_target(&from, to)? {
            Some(target) => {
                self.rename_entry(from, target.clone(), cx)?;
                Ok(target)
            }
            None => Ok(from),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unchanged_name_moves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("未命名.typ");
        std::fs::write(&path, "").unwrap();
        assert_eq!(naming_target(&path, "未命名.typ"), Ok(None));
        assert_eq!(naming_target(&path, " 未命名.typ "), Ok(None));
    }

    #[test]
    fn a_new_valid_name_names_the_target_next_to_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("未命名.typ");
        std::fs::write(&path, "").unwrap();
        assert_eq!(
            naming_target(&path, "chapter.typ"),
            Ok(Some(dir.path().join("chapter.typ")))
        );
    }

    #[test]
    fn invalid_and_taken_names_are_refused_with_a_reason() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("未命名.typ");
        std::fs::write(&path, "").unwrap();
        std::fs::write(dir.path().join("taken.typ"), "").unwrap();
        assert_eq!(naming_target(&path, ""), Err("名字不能为空".to_string()));
        assert_eq!(
            naming_target(&path, "a/b"),
            Err("名字不能包含 / \\ : * ? \" < > | 或控制字符".to_string())
        );
        assert_eq!(
            naming_target(&path, "taken.typ"),
            Err("已有同名的文件或文件夹".to_string())
        );
    }

    #[test]
    fn a_case_only_rename_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.typ");
        std::fs::write(&path, "").unwrap();
        // On case-insensitive file systems `target.exists()` is already true
        // for the old entry; the rename is still a real case-only change and
        // must not be refused as a name collision.
        assert_eq!(
            naming_target(&path, "Notes.typ"),
            Ok(Some(dir.path().join("Notes.typ")))
        );
    }
}
