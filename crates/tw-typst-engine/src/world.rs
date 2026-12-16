//! The `typst::World` implementation and font loading.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use typst::LibraryExt;
use typst::diag::{FileError, FileResult, PackageError};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, World};

/// The virtual path of the main source file inside the project root.
const MAIN_VPATH: &str = "main.typ";

/// Shared, immutable font state created once per engine.
#[derive(Debug)]
pub(crate) struct FontStore {
    pub book: LazyHash<FontBook>,
    pub fonts: Vec<Font>,
    /// Number of font files that could not be parsed and were skipped.
    pub skipped_files: usize,
}

/// Font files with these extensions are considered during scanning.
const FONT_EXTENSIONS: [&str; 3] = ["otf", "ttf", "ttc"];

/// Build the font store: embedded typst-assets fonts plus a recursive scan
/// of `font_dirs`. Unparseable files are counted in `skipped_files` instead
/// of causing errors.
///
/// The result is cached globally per directory list so repeated engine
/// construction (tests, window re-open) does not rescan the system.
pub(crate) fn load_fonts(font_dirs: &[PathBuf]) -> Arc<FontStore> {
    static CACHE: OnceLock<Mutex<HashMap<Vec<PathBuf>, Arc<FontStore>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = match cache.lock() {
        Ok(map) => map,
        // A previous holder panicked while building fonts; rebuild without
        // caching rather than poison the whole engine.
        Err(poisoned) => poisoned.into_inner(),
    };
    map.entry(font_dirs.to_vec())
        .or_insert_with(|| Arc::new(build_font_store(font_dirs)))
        .clone()
}

fn build_font_store(font_dirs: &[PathBuf]) -> FontStore {
    let mut fonts = Vec::new();
    let mut book = FontBook::new();
    let mut skipped = 0usize;

    // Embedded default fonts (Libertinus Serif, New Computer Modern Math,
    // DejaVu Sans Mono). Each asset is a single face.
    for data in typst_assets::fonts() {
        push_font_data(Bytes::new(data), &mut fonts, &mut book, &mut skipped);
    }

    for dir in font_dirs {
        scan_dir(dir, &mut fonts, &mut book, &mut skipped);
    }

    FontStore {
        book: LazyHash::new(book),
        fonts,
        skipped_files: skipped,
    }
}

/// Parse every face in `data` (single fonts and TrueType collections) and add
/// them to the store.
fn push_font_data(data: Bytes, fonts: &mut Vec<Font>, book: &mut FontBook, skipped: &mut usize) {
    let before = fonts.len();
    for font in Font::iter(data) {
        book.push(font.info().clone());
        fonts.push(font);
    }
    if fonts.len() == before {
        *skipped += 1;
    }
}

fn scan_dir(dir: &Path, fonts: &mut Vec<Font>, book: &mut FontBook, skipped: &mut usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        // Missing or unreadable directories are silently ignored.
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(ft) if ft.is_dir() => scan_dir(&path, fonts, book, skipped),
            Ok(_) => {
                if !is_font_file(&path) {
                    continue;
                }
                match std::fs::read(&path) {
                    Ok(bytes) => push_font_data(Bytes::new(bytes), fonts, book, skipped),
                    Err(_) => *skipped += 1,
                }
            }
            Err(_) => *skipped += 1,
        }
    }
}

fn is_font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .is_some_and(|ext| FONT_EXTENSIONS.contains(&ext.as_str()))
}

/// A snapshot world handed out with every [`crate::CompileOutput`] so that
/// jump queries can resolve spans against exactly the source of that
/// compilation.
#[derive(Clone)]
pub(crate) struct TwWorld {
    fonts: Arc<FontStore>,
    library: Arc<LazyHash<Library>>,
    root_dir: Option<PathBuf>,
    package_cache_dirs: Arc<Vec<PathBuf>>,
    main_id: FileId,
    source: Arc<Source>,
}

impl std::fmt::Debug for TwWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwWorld")
            .field("main_id", &self.main_id)
            .field("root_dir", &self.root_dir)
            .field("fonts", &self.fonts.fonts.len())
            .finish_non_exhaustive()
    }
}

impl TwWorld {
    pub fn new(
        fonts: Arc<FontStore>,
        root_dir: Option<PathBuf>,
        package_cache_dirs: Arc<Vec<PathBuf>>,
        text: String,
    ) -> Self {
        Self {
            fonts,
            library: Arc::new(LazyHash::new(Library::builder().build())),
            root_dir,
            package_cache_dirs,
            main_id: main_file_id(),
            source: Arc::new(Source::new(main_file_id(), text)),
        }
    }

    pub fn main_id(&self) -> FileId {
        self.main_id
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    pub fn set_source(&mut self, text: String) {
        self.source = Arc::new(Source::new(self.main_id, text));
    }

    /// Human-facing path for a file id: resolved against `root_dir` when the
    /// file belongs to the project and a root is configured.
    pub fn file_path(&self, id: FileId) -> PathBuf {
        let vpath = id.vpath().get_with_slash();
        match (id.root(), &self.root_dir) {
            (VirtualRoot::Project, Some(root)) => root.join(vpath.trim_start_matches('/')),
            (VirtualRoot::Project, None) => PathBuf::from(vpath),
            (VirtualRoot::Package(spec), _) => PathBuf::from(format!("{spec}{vpath}")),
        }
    }

    /// Resolve a project file id to a disk path. Returns `FileError::NotFound`
    /// when no disk root is configured (the contract for `root_dir = None`).
    fn realize_project_file(&self, id: FileId) -> FileResult<PathBuf> {
        let Some(root) = &self.root_dir else {
            return Err(FileError::NotFound(PathBuf::from(
                id.vpath().get_with_slash(),
            )));
        };
        let path = id.vpath().realize(root)?;
        Ok(path)
    }

    /// Load the bytes of any file except the (shadowed) main source.
    fn read_external_file(&self, id: FileId) -> FileResult<Bytes> {
        match id.root() {
            // Packages are served from the local Typst package storage; the
            // engine itself never downloads (the companion tinymist process
            // populates the cache).
            VirtualRoot::Package(spec) => self.read_package_file(spec, id),
            VirtualRoot::Project => {
                let path = self.realize_project_file(id)?;
                let bytes = std::fs::read(&path).map_err(|err| FileError::from_io(err, &path))?;
                Ok(Bytes::new(bytes))
            }
        }
    }

    /// Resolve `<cache>/<namespace>/<name>/<version><vpath>` across the
    /// configured package roots; the first readable file wins.
    fn read_package_file(
        &self,
        spec: &typst::syntax::package::PackageSpec,
        id: FileId,
    ) -> FileResult<Bytes> {
        for dir in self.package_cache_dirs.iter() {
            let pkg_root = dir
                .join(spec.namespace.as_str())
                .join(spec.name.as_str())
                .join(spec.version.to_string());
            let Ok(path) = id.vpath().realize(&pkg_root) else {
                continue;
            };
            if let Ok(bytes) = std::fs::read(&path) {
                return Ok(Bytes::new(bytes));
            }
        }
        Err(FileError::Package(PackageError::NotFound(spec.clone())))
    }
}

impl World for TwWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.fonts.book
    }

    fn main(&self) -> FileId {
        self.main_id
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main_id {
            return Ok((*self.source).clone());
        }
        let bytes = self.read_external_file(id)?;
        let text = bytes
            .as_str()
            .map_err(|_| FileError::InvalidUtf8)?
            .to_owned();
        Ok(Source::new(id, text))
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.main_id {
            return Ok(Bytes::from_string(self.source.text().to_owned()));
        }
        self.read_external_file(id)
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.fonts.get(index).cloned()
    }

    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        let mut secs = now.as_secs() as i64;
        if let Some(offset) = offset {
            // typst `Duration` exposes its parts via `decompose`.
            let [weeks, days, hours, minutes, seconds] = offset.decompose();
            secs +=
                weeks * 7 * 24 * 3600 + days * 24 * 3600 + hours * 3600 + minutes * 60 + seconds;
        }
        let days = secs.div_euclid(24 * 3600);
        let time_of_day = secs.rem_euclid(24 * 3600);
        let (year, month, day) = civil_from_days(days);
        Datetime::from_ymd_hms(
            year as i32,
            month,
            day,
            (time_of_day / 3600) as u8,
            ((time_of_day % 3600) / 60) as u8,
            (time_of_day % 60) as u8,
        )
    }
}

/// `typst-ide` works against `&dyn IdeWorld`; the engine world already
/// provides everything it needs.
impl typst_ide::IdeWorld for TwWorld {
    fn upcast(&self) -> &dyn World {
        self
    }
}

/// The interned `FileId` of the shadowed main source file.
pub(crate) fn main_file_id() -> FileId {
    static MAIN_ID: OnceLock<FileId> = OnceLock::new();
    *MAIN_ID.get_or_init(|| {
        // "main.typ" is a valid virtual path, so construction cannot fail.
        let vpath = VirtualPath::new(MAIN_VPATH).expect("main.typ is a valid vpath");
        RootedPath::new(VirtualRoot::Project, vpath).intern()
    })
}

/// Convert days since the Unix epoch into a civil (year, month, day) triple.
/// Howard Hinnant's algorithm; keeps the engine free of a timezone crate.
fn civil_from_days(days: i64) -> (i64, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}
