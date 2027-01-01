//! Path helpers for the file operations the workspace performs around the
//! directory tree and the Save As dialog.
//!
//! Pure functions over `Path`/`PathBuf`, so the operations that call them
//! stay testable without a disk or a window.

use std::path::{Path, PathBuf};

/// The file name of `path` is a dotfile: it starts with a dot and carries
/// no other, so the leading dot is part of the name rather than the start
/// of an extension (`.gitignore`, not `notes.md`).
fn is_dotfile(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.strip_prefix('.')
                .is_some_and(|rest| !rest.is_empty() && !rest.contains('.'))
        })
}

/// `path` with `.` and `extension` appended to its file name when the name
/// has no extension of its own: a name typed into Save As as「未命名」
/// becomes `未命名.typ`. A name that already carries an extension
/// (`notes.md`) is left exactly as typed, and so is a dotfile (`.gitignore`),
/// whose only dot belongs to the name.
pub fn ensure_extension(path: &Path, extension: &str) -> PathBuf {
    if path.extension().is_some() || is_dotfile(path) {
        return path.to_path_buf();
    }
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(".");
    name.push(extension);
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn ensure(path: &str, extension: &str) -> String {
        ensure_extension(Path::new(path), extension)
            .to_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn a_bare_name_gains_the_extension() {
        assert_eq!(ensure("未命名", "typ"), "未命名.typ");
        assert_eq!(ensure("notes", "typ"), "notes.typ");
    }

    #[test]
    fn the_parent_is_kept() {
        assert_eq!(ensure("drafts/未命名", "typ"), "drafts/未命名.typ");
        assert_eq!(ensure("/tmp/paper/notes", "typ"), "/tmp/paper/notes.typ");
    }

    #[test]
    fn a_name_with_an_extension_is_left_alone() {
        assert_eq!(ensure("notes.md", "typ"), "notes.md");
        assert_eq!(ensure("paper.typ", "typ"), "paper.typ");
        assert_eq!(ensure("archive.tar.gz", "typ"), "archive.tar.gz");
    }

    #[test]
    fn a_dotfile_is_left_alone() {
        assert_eq!(ensure(".gitignore", "typ"), ".gitignore");
        assert_eq!(ensure(".config/notes", "typ"), ".config/notes.typ");
    }
}
