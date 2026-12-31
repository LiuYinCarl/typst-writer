//! Image asset handling for the insert-image flow: the `assets/` path
//! policy beside a document, conflict detection against stored copies, and
//! the copying itself.
//!
//! Split out of tw-markup so the markup crate stays a pure text library;
//! these functions own the file system and the path strategy, and the
//! snippet built from the resulting reference comes from
//! `tw_markup::insert::image_snippet`.

use std::path::{Path, PathBuf};

/// The `assets` directory kept next to a document. Documents without a
/// parent directory (a root path) resolve against the current directory;
/// a bare file name keeps the reference relative (`assets/...`).
pub(crate) fn assets_dir(document: &Path) -> PathBuf {
    document.parent().unwrap_or(Path::new(".")).join("assets")
}

/// Destination of a picked image inside the document's [`assets_dir`]: the
/// original file name, kept verbatim.
pub(crate) fn asset_destination(document: &Path, image: &Path) -> PathBuf {
    assets_dir(document).join(file_name_of(image))
}

/// The document-relative reference a snippet uses for an image copied
/// beside the document.
pub(crate) fn asset_reference(image: &Path) -> String {
    format!("assets/{}", file_name_of(image).to_string_lossy())
}

/// What stands between a picked image and its destination name under the
/// document's `assets` directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AssetConflict {
    /// No file under the destination name yet.
    Missing,
    /// The destination exists with byte-identical content: the same image
    /// is being re-inserted, so the stored copy can be reused as it is.
    SameContent,
    /// The destination exists with different content: another file owns
    /// the name, and replacing it is the user's call to make.
    DifferentContent,
}

/// Compare a picked image with whatever already sits at its destination
/// name under the document's [`assets_dir`]. Reading the destination
/// failing counts as [`AssetConflict::Missing`]; a failure reading the
/// picked image surfaces to the caller.
pub(crate) fn asset_conflict(document: &Path, image: &Path) -> std::io::Result<AssetConflict> {
    let destination = asset_destination(document, image);
    let Ok(existing) = std::fs::read(&destination) else {
        return Ok(AssetConflict::Missing);
    };
    let picked = std::fs::read(image)?;
    Ok(if existing == picked {
        AssetConflict::SameContent
    } else {
        AssetConflict::DifferentContent
    })
}

/// The next free numbered variant of the destination name (`figure-2.png`,
/// `figure-3.png`, ...), for when the user renames instead of replacing.
pub(crate) fn renamed_asset_destination(document: &Path, image: &Path) -> PathBuf {
    let destination = asset_destination(document, image);
    let file_name = file_name_of(image).to_string_lossy().into_owned();
    let (stem, extension) = match file_name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem.to_owned(), extension.to_owned()),
        _ => (file_name, String::new()),
    };
    let parent = destination.parent().unwrap_or(Path::new("."));
    for index in 2..u32::MAX {
        let candidate = if extension.is_empty() {
            parent.join(format!("{stem}-{index}"))
        } else {
            parent.join(format!("{stem}-{index}.{extension}"))
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("a free numbered name always exists below u32::MAX")
}

/// Copy a picked image into the document's `assets` directory and return
/// its destination path. The copy replaces a file already under the
/// destination name, so callers resolve an [`AssetConflict::DifferentContent`]
/// with the user before reaching for it.
///
/// Path policy: images live beside the document under `assets/`, keeping
/// the document portable across machines (absolute local paths would break
/// the preview on any other box). The file name is kept verbatim -- no
/// `-1`/`-2` dedup -- so a confirmed overwrite refreshes the copy in place.
pub(crate) fn copy_image_to_assets(document: &Path, image: &Path) -> std::io::Result<PathBuf> {
    copy_to(document, image, asset_destination(document, image))
}

/// Copy a picked image under the next free numbered name beside the
/// document ([`renamed_asset_destination`]) and return that path. Never
/// replaces an existing file.
pub(crate) fn copy_image_as_renamed(document: &Path, image: &Path) -> std::io::Result<PathBuf> {
    copy_to(document, image, renamed_asset_destination(document, image))
}

fn copy_to(document: &Path, image: &Path, destination: PathBuf) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(assets_dir(document))?;
    std::fs::copy(image, &destination)?;
    Ok(destination)
}

/// File name of `path`, with a neutral fallback for degenerate paths
/// (a root or empty path has none).
fn file_name_of(path: &Path) -> std::borrow::Cow<'_, std::ffi::OsStr> {
    path.file_name()
        .map(std::borrow::Cow::from)
        .unwrap_or_else(|| std::borrow::Cow::Borrowed(std::ffi::OsStr::new("image")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_live_beside_the_document() {
        assert_eq!(
            assets_dir(Path::new("/tmp/paper/main.typ")),
            PathBuf::from("/tmp/paper/assets")
        );
        assert_eq!(
            asset_destination(Path::new("/tmp/paper/main.typ"), Path::new("/dl/pic.png")),
            PathBuf::from("/tmp/paper/assets/pic.png")
        );
        assert_eq!(asset_reference(Path::new("/dl/pic.png")), "assets/pic.png");
        // A bare file name resolves against the current directory.
        assert_eq!(assets_dir(Path::new("main.typ")), PathBuf::from("assets"));
    }

    #[test]
    fn copy_places_the_image_into_the_assets_directory() {
        let dir = tempfile::tempdir().unwrap();
        let document = dir.path().join("main.typ");
        std::fs::write(&document, "= x\n").unwrap();
        let source = dir.path().join("pic.png");
        std::fs::write(&source, b"png").unwrap();

        let destination = copy_image_to_assets(&document, &source).unwrap();
        assert_eq!(destination, dir.path().join("assets").join("pic.png"));
        assert_eq!(std::fs::read(&destination).unwrap(), b"png");
    }

    /// The conflict states drive the flow: a fresh name reads Missing, the
    /// identical image reads SameContent, and another file under the same
    /// name reads DifferentContent -- the one state that must reach the
    /// user before anything is replaced.
    #[test]
    fn asset_conflict_tells_the_three_situations_apart() {
        let dir = tempfile::tempdir().unwrap();
        let document = dir.path().join("main.typ");
        std::fs::write(&document, "= x\n").unwrap();
        let source = dir.path().join("pic.png");
        std::fs::write(&source, b"png").unwrap();

        assert_eq!(
            asset_conflict(&document, &source).unwrap(),
            AssetConflict::Missing
        );
        let destination = copy_image_to_assets(&document, &source).unwrap();
        assert_eq!(
            asset_conflict(&document, &source).unwrap(),
            AssetConflict::SameContent
        );
        std::fs::write(&source, b"different bytes").unwrap();
        assert_eq!(
            asset_conflict(&document, &source).unwrap(),
            AssetConflict::DifferentContent
        );
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"png",
            "checking the conflict never touches the stored file"
        );
    }

    /// Renaming stores the picked image under the next free numbered name
    /// and leaves every existing file alone.
    #[test]
    fn renamed_copies_land_on_the_next_free_numbered_name() {
        let dir = tempfile::tempdir().unwrap();
        let document = dir.path().join("main.typ");
        std::fs::write(&document, "= x\n").unwrap();
        let source = dir.path().join("pic.png");
        std::fs::write(&source, b"new").unwrap();
        let assets = dir.path().join("assets");
        std::fs::create_dir(&assets).unwrap();
        std::fs::write(assets.join("pic.png"), b"taken").unwrap();

        let renamed = renamed_asset_destination(&document, &source);
        assert_eq!(renamed, assets.join("pic-2.png"));
        let destination = copy_image_as_renamed(&document, &source).unwrap();
        assert_eq!(destination, renamed);
        assert_eq!(std::fs::read(&destination).unwrap(), b"new");
        assert_eq!(
            std::fs::read(assets.join("pic.png")).unwrap(),
            b"taken",
            "renaming never replaces the stored file"
        );

        // The numbering steps past whatever is already there, and a name
        // without an extension gets the suffix directly.
        std::fs::write(assets.join("pic-2.png"), b"also taken").unwrap();
        assert_eq!(
            renamed_asset_destination(&document, &source),
            assets.join("pic-3.png")
        );
        let no_ext = dir.path().join("rawfile");
        std::fs::write(&no_ext, b"x").unwrap();
        assert_eq!(
            renamed_asset_destination(&document, &no_ext),
            assets.join("rawfile-2")
        );
    }
}
