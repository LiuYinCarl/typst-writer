//! Path helpers for the file operations the workspace performs around the
//! directory tree and the Save As dialog: completing a typed name, judging
//! whether a name can be a file name at all, finding a free name in a
//! folder, and moving paths along when a folder is renamed.
//!
//! Everything here is a plain function over `Path`/`PathBuf` (plus one
//! existence probe per candidate name), so the operations that call them
//! stay testable without a window.

use std::path::{Path, PathBuf};

/// Characters no file name may contain on Windows, and so nowhere: a name
/// typed into the tree has to work on every platform the app ships on.
const FORBIDDEN_CHARS: &[char] = &['<', '>', ':', '"', '|', '?', '*', '/', '\\'];

/// Device names Windows reserves in every directory, with or without an
/// extension (`CON`, `con.typ`).
const RESERVED_STEMS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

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

/// Why `name` cannot be the sole component of a file name, or `None` when
/// it can. The rule is the intersection of what the three platforms accept:
/// non-empty, no path separator, no control character, none of Windows'
/// forbidden characters or reserved device names, neither `.` nor `..`, and
/// no trailing dot or space (Windows strips both, which would leave a file
/// under a name other than the one typed).
pub fn invalid_name_reason(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("名字不能为空");
    }
    if name == "." || name == ".." {
        return Some("「.」和「..」不能用作名字");
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Some("名字不能以点或空格结尾");
    }
    if name
        .chars()
        .any(|c| c.is_control() || FORBIDDEN_CHARS.contains(&c))
    {
        return Some("名字不能包含 / \\ : * ? \" < > | 或控制字符");
    }
    let stem = name.split('.').next().unwrap_or_default();
    if RESERVED_STEMS.contains(&stem.to_ascii_uppercase().as_str()) {
        return Some("这是系统保留的名字");
    }
    None
}

/// Whether `name` can serve as a file name on every platform (see
/// [`invalid_name_reason`]).
pub fn is_plain_name(name: &str) -> bool {
    invalid_name_reason(name).is_none()
}

/// A child of `dir` named `name`, numbered when that name is taken:
/// `未命名.typ` next to an existing one becomes `未命名-2.typ`, then
/// `-3`, and so on. The number goes before the extension; a dotfile or an
/// extension-less name is numbered as a whole (`新建文件夹-2`).
pub fn unique_child_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let bare = Path::new(name);
    let stem = bare
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string());
    let extension = bare
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| dir.join(format!("{stem}-{n}{extension}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or(candidate)
}

/// `path` with its `from` prefix replaced by `to`, or `None` when `path`
/// does not live under `from`. Components are compared, so `papers` is not
/// a prefix of `papers-old/notes.typ`.
pub fn replace_prefix(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    path.strip_prefix(from).ok().map(|rest| to.join(rest))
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

    #[test]
    fn ordinary_names_pass() {
        for name in [
            "未命名.typ",
            "新建文件夹",
            "notes.md",
            ".gitignore",
            "chapter-2.final.typ",
            "报告 2027.md",
            "a.b.c",
        ] {
            assert_eq!(invalid_name_reason(name), None, "{name}");
        }
    }

    #[test]
    fn empty_dotted_and_trailing_names_are_rejected() {
        assert!(invalid_name_reason("").is_some());
        assert!(invalid_name_reason(".").is_some());
        assert!(invalid_name_reason("..").is_some());
        assert!(invalid_name_reason("notes.").is_some());
        assert!(invalid_name_reason("notes ").is_some());
    }

    #[test]
    fn separators_and_forbidden_characters_are_rejected() {
        for name in [
            "a/b", "a\\b", "a:b", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b", "a\u{0}b", "a\nb",
        ] {
            assert!(invalid_name_reason(name).is_some(), "{name:?}");
        }
    }

    #[test]
    fn windows_device_names_are_rejected_in_any_case_and_extension() {
        for name in ["CON", "con", "nul.typ", "aux.md", "COM1", "lpt9.txt"] {
            assert!(invalid_name_reason(name).is_some(), "{name}");
        }
        // The stem is what counts: `console` and `com10` are fine.
        assert_eq!(invalid_name_reason("console.typ"), None);
        assert_eq!(invalid_name_reason("COM10"), None);
    }

    #[test]
    fn is_plain_name_agrees_with_the_reason() {
        assert!(is_plain_name("未命名.typ"));
        assert!(!is_plain_name("a/b"));
    }

    #[test]
    fn a_free_name_is_used_as_is() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            unique_child_path(dir.path(), "未命名.typ"),
            dir.path().join("未命名.typ")
        );
    }

    #[test]
    fn a_taken_name_is_numbered_before_the_extension() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("未命名.typ"), "").unwrap();
        assert_eq!(
            unique_child_path(dir.path(), "未命名.typ"),
            dir.path().join("未命名-2.typ")
        );
        std::fs::write(dir.path().join("未命名-2.typ"), "").unwrap();
        std::fs::create_dir(dir.path().join("未命名-3.typ")).unwrap();
        assert_eq!(
            unique_child_path(dir.path(), "未命名.typ"),
            dir.path().join("未命名-4.typ")
        );
    }

    #[test]
    fn a_folder_name_is_numbered_as_a_whole() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("新建文件夹")).unwrap();
        assert_eq!(
            unique_child_path(dir.path(), "新建文件夹"),
            dir.path().join("新建文件夹-2")
        );
    }

    #[test]
    fn the_number_does_not_disturb_a_later_free_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("未命名.typ"), "").unwrap();
        std::fs::write(dir.path().join("未命名-2.typ"), "").unwrap();
        std::fs::write(dir.path().join("未命名-5.typ"), "").unwrap();
        assert_eq!(
            unique_child_path(dir.path(), "未命名.typ"),
            dir.path().join("未命名-3.typ")
        );
    }

    #[test]
    fn a_prefix_is_replaced_component_wise() {
        let from = Path::new("/papers");
        let to = Path::new("/archive/papers");
        assert_eq!(
            replace_prefix(Path::new("/papers/ch/1.typ"), from, to),
            Some(PathBuf::from("/archive/papers/ch/1.typ"))
        );
        assert_eq!(
            replace_prefix(Path::new("/papers"), from, to),
            Some(PathBuf::from("/archive/papers"))
        );
        assert_eq!(
            replace_prefix(Path::new("/papers-old/notes.typ"), from, to),
            None,
            "a shared leading component is not a prefix"
        );
        assert_eq!(replace_prefix(Path::new("/other.typ"), from, to), None);
    }
}
