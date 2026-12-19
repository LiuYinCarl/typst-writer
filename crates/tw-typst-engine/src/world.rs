//! The `typst::World` implementation and font loading.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use jiff::Zoned;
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
    /// In-memory replacements for project files, keyed by virtual path
    /// (`/chapter/b.typ` form). Open editor buffers land here so a compile
    /// whose entry is one file still sees the unsaved contents of the files
    /// it imports; entries absent from the map read from disk as usual.
    overrides: Arc<HashMap<String, String>>,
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
            overrides: Arc::new(HashMap::new()),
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

    pub fn set_root_dir(&mut self, root_dir: Option<PathBuf>) {
        self.root_dir = root_dir;
    }

    /// Replace the project-file overrides. Keys are virtual paths in the
    /// `/relative/name.typ` form; keys missing the leading slash are
    /// normalized so callers can pass plain relative paths.
    pub fn set_overrides(&mut self, overrides: HashMap<String, String>) {
        let normalized = overrides
            .into_iter()
            .map(|(path, text)| {
                let path = if path.starts_with('/') {
                    path
                } else {
                    format!("/{path}")
                };
                (path, text)
            })
            .collect();
        self.overrides = Arc::new(normalized);
    }

    /// The override text for a project file id, if one is registered. The
    /// main source is never overridden: it is submitted directly.
    fn override_text(&self, id: FileId) -> Option<&str> {
        if id == self.main_id {
            return None;
        }
        match id.root() {
            typst::syntax::VirtualRoot::Project => self
                .overrides
                .get(id.vpath().get_with_slash())
                .map(String::as_str),
            typst::syntax::VirtualRoot::Package(_) => None,
        }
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
        if let Some(text) = self.override_text(id) {
            return Ok(Source::new(id, text.to_owned()));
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
        if let Some(text) = self.override_text(id) {
            return Ok(Bytes::from_string(text.to_owned()));
        }
        self.read_external_file(id)
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.fonts.get(index).cloned()
    }

    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        match offset {
            // Typst's World contract requires the local date/time when no
            // explicit offset is requested.
            None => local_datetime(),
            Some(offset) => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
                let now_secs = i64::try_from(now.as_secs()).ok()?;
                let secs = now_secs.checked_add(duration_seconds(offset)?)?;
                datetime_from_unix_seconds(secs)
            }
        }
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

/// Current date and time in the operating system's local timezone.
fn local_datetime() -> Option<Datetime> {
    let now = Zoned::now();
    Datetime::from_ymd_hms(
        i32::from(now.year()),
        u8::try_from(now.month()).ok()?,
        u8::try_from(now.day()).ok()?,
        u8::try_from(now.hour()).ok()?,
        u8::try_from(now.minute()).ok()?,
        u8::try_from(now.second()).ok()?,
    )
}

/// Convert Typst's calendar-based duration into a checked number of seconds.
fn duration_seconds(offset: Duration) -> Option<i64> {
    let [weeks, days, hours, minutes, seconds] = offset.decompose();
    let parts = [
        weeks.checked_mul(7 * 24 * 60 * 60)?,
        days.checked_mul(24 * 60 * 60)?,
        hours.checked_mul(60 * 60)?,
        minutes.checked_mul(60)?,
        seconds,
    ];
    parts
        .into_iter()
        .try_fold(0i64, |total, part| total.checked_add(part))
}

/// Convert seconds since the Unix epoch into a Typst date-time value.
fn datetime_from_unix_seconds(secs: i64) -> Option<Datetime> {
    let days = secs.div_euclid(24 * 60 * 60);
    let time_of_day = secs.rem_euclid(24 * 60 * 60);
    let (year, month, day) = civil_from_days(days);
    Datetime::from_ymd_hms(
        i32::try_from(year).ok()?,
        month,
        day,
        (time_of_day / 3600) as u8,
        ((time_of_day % 3600) / 60) as u8,
        (time_of_day % 60) as u8,
    )
}

/// Convert days since the Unix epoch into a civil (year, month, day) triple.
/// Howard Hinnant's algorithm, used for explicit UTC offsets.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_epoch_converts_to_expected_datetime() {
        let datetime = datetime_from_unix_seconds(0).expect("epoch is valid");
        assert_eq!(datetime.year(), Some(1970));
        assert_eq!(datetime.month(), Some(1));
        assert_eq!(datetime.day(), Some(1));
        assert_eq!(datetime.hour(), Some(0));
        assert_eq!(datetime.minute(), Some(0));
        assert_eq!(datetime.second(), Some(0));
    }

    #[test]
    fn unix_timestamp_conversion_handles_leap_day_and_negative_time() {
        let leap = datetime_from_unix_seconds(1_709_164_800).expect("valid timestamp");
        assert_eq!(leap.year(), Some(2024));
        assert_eq!(leap.month(), Some(2));
        assert_eq!(leap.day(), Some(29));
        assert_eq!(leap.hour(), Some(0));

        let before_epoch = datetime_from_unix_seconds(-1).expect("valid timestamp");
        assert_eq!(before_epoch.year(), Some(1969));
        assert_eq!(before_epoch.month(), Some(12));
        assert_eq!(before_epoch.day(), Some(31));
        assert_eq!(before_epoch.hour(), Some(23));
        assert_eq!(before_epoch.minute(), Some(59));
        assert_eq!(before_epoch.second(), Some(59));
    }

    #[test]
    fn local_datetime_tracks_the_system_timezone() {
        for _ in 0..3 {
            let expected = Zoned::now();
            let actual = local_datetime().expect("local clock is available");
            let same_date = actual.year() == Some(i32::from(expected.year()))
                && actual.month() == u8::try_from(expected.month()).ok()
                && actual.day() == u8::try_from(expected.day()).ok();
            if same_date {
                // Allow a one-second boundary crossing while the test reads
                // the clock.
                let actual_secs = i64::from(actual.hour().unwrap()) * 3600
                    + i64::from(actual.minute().unwrap()) * 60
                    + i64::from(actual.second().unwrap());
                let expected_secs = i64::from(expected.hour()) * 3600
                    + i64::from(expected.minute()) * 60
                    + i64::from(expected.second());
                assert!((actual_secs - expected_secs).abs() <= 1);
                return;
            }
        }
        panic!("local_datetime did not match the system timezone");
    }
}
