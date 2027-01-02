//! Path helpers for the file operations the workspace performs around the
//! directory tree and the Save As dialog: completing a typed name, judging
//! whether a name can be a file name at all, finding a free name in a
//! folder, and moving paths along when a folder is renamed.
//!
//! Everything here is a plain function over `Path`/`PathBuf` (plus one
//! existence probe per candidate name), so the operations that call them
//! stay testable without a window.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

/// Characters no file name may contain on Windows, and so nowhere: a name
/// typed into the tree has to work on every platform the app ships on.
const FORBIDDEN_CHARS: &[char] = &['<', '>', ':', '"', '|', '?', '*', '/', '\\'];

/// Device names Windows reserves in every directory, with or without an
/// extension (`CON`, `con.typ`). The superscript forms `COM¹`/`COM²`/`COM³`
/// and `LPT¹`/`LPT²`/`LPT³` are reserved by Windows as well; the check maps
/// those three superscript digits to ASCII before looking the stem up here.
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
    if extension.is_empty() {
        return path.to_path_buf();
    }
    let Some(file_name) = path.file_name() else {
        // A root, `.`/`..`, or an empty path has no file name to extend.
        return path.to_path_buf();
    };
    if path.extension().is_some() || is_dotfile(path) {
        return path.to_path_buf();
    }
    let mut name = file_name.to_os_string();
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
    let normalized: String = stem
        .chars()
        .map(|ch| match ch {
            '¹' => '1',
            '²' => '2',
            '³' => '3',
            other => other,
        })
        .collect();
    if RESERVED_STEMS.contains(&normalized.to_ascii_uppercase().as_str()) {
        return Some("这是系统保留的名字");
    }
    None
}

/// Whether `name` can serve as a file name on every platform (see
/// [`invalid_name_reason`]).
pub fn is_plain_name(name: &str) -> bool {
    invalid_name_reason(name).is_none()
}

/// Whether `name` is exactly one normal path component and nothing else.
///
/// The public name rules already reject separators, but this check is the
/// safety precondition the path-joining helper relies on: no current
/// directory, parent directory, prefix or multiple components may slip
/// through and escape `dir`.
fn is_single_normal_component(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(component)), None) if component == OsStr::new(name)
    )
}

/// A child of `dir` named `name`, numbered when that name is taken:
/// `未命名.typ` next to an existing one becomes `未命名-2.typ`, then
/// `-3`, and so on. The number goes before the extension; a dotfile or an
/// extension-less name is numbered as a whole (`新建文件夹-2`).
///
/// This is the fallible form for names that come from user input. The name
/// must be a single valid file-name component ([`invalid_name_reason`]);
/// otherwise the directory is left untouched and the reason is returned.
/// [`unique_child_path`] keeps the original infallible signature for
/// trusted constant names and makes the same validation a panic.
pub fn try_unique_child_path(dir: &Path, name: &str) -> Result<PathBuf, &'static str> {
    if let Some(reason) = invalid_name_reason(name) {
        return Err(reason);
    }
    if !is_single_normal_component(name) {
        return Err("名字必须是单个路径段");
    }
    let candidate = dir.join(name);
    if !candidate.exists() {
        return Ok(candidate);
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
    Ok((2u64..)
        .map(|n| dir.join(format!("{stem}-{n}{extension}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or(candidate))
}

/// [`try_unique_child_path`] for trusted names.
///
/// # Panics
///
/// Panics when `name` is not a single valid file-name component. Callers
/// handling user-typed names should use [`try_unique_child_path`] and show
/// the reason instead.
pub fn unique_child_path(dir: &Path, name: &str) -> PathBuf {
    try_unique_child_path(dir, name)
        .unwrap_or_else(|reason| panic!("invalid child name {name:?}: {reason}"))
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

    fn ensure(path: &str, extension: &str) -> PathBuf {
        ensure_extension(Path::new(path), extension)
    }

    #[test]
    fn a_bare_name_gains_the_extension() {
        assert_eq!(ensure("未命名", "typ"), PathBuf::from("未命名.typ"));
        assert_eq!(ensure("notes", "typ"), PathBuf::from("notes.typ"));
    }

    #[test]
    fn the_parent_is_kept() {
        assert_eq!(
            ensure("drafts/未命名", "typ"),
            Path::new("drafts").join("未命名.typ")
        );
        assert_eq!(
            ensure("tmp/paper/notes", "typ"),
            Path::new("tmp").join("paper").join("notes.typ")
        );
    }

    #[test]
    fn a_name_with_an_extension_is_left_alone() {
        assert_eq!(ensure("notes.md", "typ"), PathBuf::from("notes.md"));
        assert_eq!(ensure("paper.typ", "typ"), PathBuf::from("paper.typ"));
        assert_eq!(
            ensure("archive.tar.gz", "typ"),
            PathBuf::from("archive.tar.gz")
        );
    }

    #[test]
    fn a_dotfile_is_left_alone() {
        assert_eq!(ensure(".gitignore", "typ"), PathBuf::from(".gitignore"));
        assert_eq!(
            ensure(".config/notes", "typ"),
            Path::new(".config").join("notes.typ")
        );
    }

    #[test]
    fn extension_boundaries_leave_nameless_and_already_dotted_paths_alone() {
        // No file name to extend.
        assert_eq!(ensure("", "typ"), PathBuf::from(""));
        assert_eq!(ensure(".", "typ"), PathBuf::from("."));
        assert_eq!(ensure("..", "typ"), PathBuf::from(".."));
        assert_eq!(ensure("/", "typ"), PathBuf::from("/"));
        // An empty extension changes nothing.
        assert_eq!(ensure("notes", ""), PathBuf::from("notes"));
        // A trailing dot already reads as an (empty) extension.
        assert_eq!(ensure("notes.", "typ"), PathBuf::from("notes."));
        // A directory path is extended through its final component only.
        assert_eq!(
            ensure("drafts/final", "typ"),
            Path::new("drafts").join("final.typ")
        );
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
        for name in [
            "CON",
            "con",
            "nul.typ",
            "aux.md",
            "COM1",
            "lpt9.txt",
            "COM¹",
            "com².typ",
            "LPT³",
            "lpt².log",
        ] {
            assert!(invalid_name_reason(name).is_some(), "{name}");
        }
        // The stem is what counts: `console` and `com10` are fine.
        assert_eq!(invalid_name_reason("console.typ"), None);
        assert_eq!(invalid_name_reason("COM10"), None);
        assert_eq!(invalid_name_reason("COM¹⁰"), None);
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
    fn unique_child_path_rejects_names_that_could_escape_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "",
            ".",
            "..",
            "../escape",
            "a/b",
            "a\\b",
            "CON",
            "notes.",
            "notes ",
            "a\u{0}b",
        ] {
            assert!(try_unique_child_path(dir.path(), name).is_err(), "{name:?}");
        }
        // Valid names are unchanged, including dotfiles.
        assert_eq!(
            try_unique_child_path(dir.path(), ".gitignore").unwrap(),
            dir.path().join(".gitignore")
        );
    }

    #[test]
    #[should_panic(expected = "invalid child name")]
    fn unique_child_path_panics_on_an_invalid_trusted_name() {
        let dir = tempfile::tempdir().unwrap();
        let _ = unique_child_path(dir.path(), "../escape");
    }

    #[test]
    fn a_dotfile_is_numbered_as_a_whole() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".gitignore"), "").unwrap();
        assert_eq!(
            try_unique_child_path(dir.path(), ".gitignore").unwrap(),
            dir.path().join(".gitignore-2")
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
        let from = Path::new("papers");
        let to = Path::new("archive/papers");
        assert_eq!(
            replace_prefix(Path::new("papers/ch/1.typ"), from, to),
            Some(Path::new("archive/papers").join("ch").join("1.typ"))
        );
        assert_eq!(
            replace_prefix(Path::new("papers"), from, to),
            Some(Path::new("archive/papers").to_path_buf())
        );
        assert_eq!(
            replace_prefix(Path::new("papers-old/notes.typ"), from, to),
            None,
            "a shared leading component is not a prefix"
        );
        assert_eq!(replace_prefix(Path::new("other.typ"), from, to), None);
    }

    #[test]
    fn prefix_boundaries() {
        let from = Path::new("papers");
        let to = Path::new("archive/papers");
        // A trailing separator on either side is normalized by components.
        assert_eq!(
            replace_prefix(Path::new("papers/ch/1.typ"), Path::new("papers/"), to),
            Some(Path::new("archive/papers").join("ch").join("1.typ"))
        );
        assert_eq!(
            replace_prefix(Path::new("papers/"), from, to),
            Some(Path::new("archive/papers").to_path_buf())
        );
        // A longer prefix cannot match a shorter path.
        assert_eq!(
            replace_prefix(Path::new("papers"), Path::new("papers/ch"), to),
            None
        );
        // Relative and absolute spellings are different components.
        assert_eq!(
            replace_prefix(Path::new("papers/ch/1.typ"), Path::new("/papers"), to),
            None
        );
    }
}
