//! The `typst::World` implementation and font loading.
//!
//! # Isolation model
//!
//! Project paths are resolved against `root_dir` through Typst's virtual
//! file system. That boundary is lexical: `VirtualPath::realize` rejects
//! `..` segments that would climb out of the root, but the resulting disk
//! path is opened as-is. A symlink placed inside the root that points
//! outside it is therefore followed. The root is a project-layout rule, not
//! a sandbox for untrusted documents.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use jiff::Zoned;
use typst::LibraryExt;
use typst::diag::{FileError, FileResult, PackageError};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, World};

/// Synthetic root-level virtual path used when the caller does not name the
/// entry's place in the project. The entry's [`FileId`] is unique, so this
/// name is never resolved back to the entry by a path lookup.
const DEFAULT_ENTRY_VPATH: &str = "/__typst_writer_entry__.typ";

/// Upper bound on cached font stores. Each entry can hold a full scan of the
/// configured directories; keeping the cache bounded stops long-lived
/// processes that see many temporary font directories from retaining them
/// forever.
const FONT_CACHE_CAPACITY: usize = 8;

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
/// The result is cached globally per normalized directory list so repeated
/// engine construction (tests, window re-open) does not rescan the system.
/// Cache misses are built without holding the cache lock, and concurrent
/// builds are resolved by keeping the store another thread inserted first.
/// Call [`refresh_font_cache`] after installing or removing font
/// files to make later engines see the change; existing engines keep their
/// snapshot.
pub(crate) fn load_fonts(font_dirs: &[PathBuf]) -> Arc<FontStore> {
    let key = normalize_font_dirs(font_dirs);
    if let Some(store) = lock_font_cache().get(&key) {
        return store;
    }

    // Font scanning touches the filesystem and can take hundreds of
    // milliseconds for the system directories. Build outside the lock so
    // engines with other directory lists are not blocked behind this one.
    let built = Arc::new(build_font_store(&key));

    // Another thread may have finished first; prefer its store so every
    // caller shares one Arc and the cache holds only one copy.
    lock_font_cache().insert(key, built)
}

/// Drop every cached font store. Engines created afterwards rescan their
/// configured directories; engines already created keep their immutable
/// snapshot (fonts and jump data of past outputs stay valid).
///
/// Normal font installation needs no explicit refresh: the first engine
/// created after the files appear has a cache miss for a directory it has
/// not seen, or this function is called to force a rescan of a directory
/// list that was already cached.
pub fn refresh_font_cache() {
    let mut cache = lock_font_cache();
    cache.entries.clear();
    cache.order.clear();
}

#[derive(Default)]
struct FontCache {
    entries: HashMap<Vec<PathBuf>, Arc<FontStore>>,
    order: VecDeque<Vec<PathBuf>>,
}

impl FontCache {
    fn get(&mut self, key: &[PathBuf]) -> Option<Arc<FontStore>> {
        let store = self.entries.get(key)?.clone();
        if let Some(position) = self.order.iter().position(|entry| entry == key) {
            let entry = self
                .order
                .remove(position)
                .expect("position came from iter");
            self.order.push_back(entry);
        }
        Some(store)
    }

    fn insert(&mut self, key: Vec<PathBuf>, store: Arc<FontStore>) -> Arc<FontStore> {
        if let Some(existing) = self.entries.get(&key) {
            return existing.clone();
        }
        while self.entries.len() >= FONT_CACHE_CAPACITY {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, store.clone());
        store
    }
}

fn font_cache() -> &'static Mutex<FontCache> {
    static CACHE: OnceLock<Mutex<FontCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(FontCache::default()))
}

/// A panic while holding the cache lock can only come from bookkeeping on
/// the map itself (font parsing happens outside the lock). The map remains
/// structurally usable, so take the inner guard instead of disabling the
/// cache for the rest of the process.
fn lock_font_cache() -> MutexGuard<'static, FontCache> {
    font_cache().lock().unwrap_or_else(PoisonError::into_inner)
}

fn normalize_font_dirs(font_dirs: &[PathBuf]) -> Vec<PathBuf> {
    font_dirs
        .iter()
        .map(|dir| normalize_font_dir(dir))
        .collect()
}

/// Canonicalize an existing directory so `fonts`, `fonts/.` and symlink
/// aliases share one cache key. Missing directories cannot be canonicalized
/// and are made absolute plus lexically normalized instead.
fn normalize_font_dir(dir: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(dir) {
        return canonical;
    }
    let absolute = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    lexical_normalize(&absolute)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !path.is_absolute() {
                    out.push(component.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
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
    #[cfg(test)]
    pub fn new(
        fonts: Arc<FontStore>,
        root_dir: Option<PathBuf>,
        package_cache_dirs: Arc<Vec<PathBuf>>,
        text: String,
    ) -> Self {
        let main_id = entry_file_id(None).expect("the default entry path is valid");
        Self::new_with_entry_id(fonts, root_dir, package_cache_dirs, text, main_id)
    }

    pub fn new_with_entry_id(
        fonts: Arc<FontStore>,
        root_dir: Option<PathBuf>,
        package_cache_dirs: Arc<Vec<PathBuf>>,
        text: String,
        main_id: FileId,
    ) -> Self {
        Self {
            fonts,
            library: Arc::new(LazyHash::new(Library::builder().build())),
            root_dir,
            package_cache_dirs,
            main_id,
            source: Arc::new(Source::new(main_id, text)),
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

    /// Change where the entry sits in the project. The entry keeps a unique
    /// identifier, so moving its virtual directory never makes it shadow a
    /// real file; it only changes how relative paths inside it resolve.
    pub fn set_entry_id(&mut self, main_id: FileId) {
        if self.main_id == main_id {
            return;
        }
        self.main_id = main_id;
        let text = self.source.text().to_owned();
        self.source = Arc::new(Source::new(main_id, text));
    }

    pub fn set_root_dir(&mut self, root_dir: Option<PathBuf>) {
        self.root_dir = root_dir;
    }

    /// Replace the project-file overrides. Keys are virtual paths in the
    /// `/relative/name.typ` form. Backslashes count as separators, missing
    /// leading slashes and `.` segments are normalized, and `..` segments
    /// are collapsed. A key that would climb above the project root is
    /// invalid and ignored: it cannot name a project file.
    pub fn set_overrides(&mut self, overrides: HashMap<String, String>) {
        let normalized = overrides
            .into_iter()
            .filter_map(|(path, text)| normalize_override_key(&path).map(|key| (key, text)))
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

    /// Human-facing path for a file id. Project files resolve against
    /// `root_dir` when configured. Package files have no single disk path
    /// here: they are reported as the package spec followed by the virtual
    /// path, e.g. `@preview/package:1.0.0/src/lib.typ`.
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

    /// Load the bytes of a non-main file id. The main id is unique and never
    /// reaches this path: source requests for it are answered from the
    /// submitted text by `World::source` and `World::file`.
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

    /// Resolve `<cache>/<namespace>/<name>/<version><vpath>`.
    ///
    /// The first configured root that contains the package directory owns
    /// every file of that package for this read. Files are never stitched
    /// together across roots. Once the package exists, a missing or
    /// unreadable file is a file error; only a package absent from every
    /// root is a package-not-found error.
    fn read_package_file(
        &self,
        spec: &typst::syntax::package::PackageSpec,
        id: FileId,
    ) -> FileResult<Bytes> {
        let mut package_root = None;
        for dir in self.package_cache_dirs.iter() {
            let candidate = dir
                .join(spec.namespace.as_str())
                .join(spec.name.as_str())
                .join(spec.version.to_string());
            match std::fs::metadata(&candidate) {
                Ok(metadata) if metadata.is_dir() => {
                    package_root = Some(candidate);
                    break;
                }
                // A non-directory at the package location is not a package;
                // an absent namespace/name/version directory is likewise
                // absent. Keep searching the remaining roots.
                Ok(_) => continue,
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    continue;
                }
                // The path exists (or its parent is unreadable) but cannot
                // be inspected. That is a file-access error, not proof that
                // no root holds the package.
                Err(err) => return Err(FileError::from_io(err, &candidate)),
            }
        }
        let Some(package_root) = package_root else {
            return Err(FileError::Package(PackageError::NotFound(spec.clone())));
        };

        let path = id.vpath().realize(&package_root)?;
        let bytes = std::fs::read(&path).map_err(|err| FileError::from_io(err, &path))?;
        Ok(Bytes::new(bytes))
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

/// Build the unique [`FileId`] of the entry source. `entry_path` is relative
/// to the project root; `None` uses a synthetic root-level location. The vpath
/// anchors relative path resolution, while the id itself is unique and thus
/// unreachable by any path lookup (a real `/main.typ` stays readable).
pub(crate) fn entry_file_id(entry_path: Option<&Path>) -> Result<FileId, String> {
    let vpath = match entry_path {
        Some(path) => {
            let raw = path.to_string_lossy().replace('\\', "/");
            if raw.is_empty() {
                return Err("entry_path must not be empty".to_owned());
            }
            let candidate = format!("/{}", raw.trim_start_matches('/'));
            VirtualPath::new(&candidate).map_err(|err| {
                format!(
                    "entry_path {} is not a valid project path: {err}",
                    path.display()
                )
            })?
        }
        None => VirtualPath::new(DEFAULT_ENTRY_VPATH).expect("default entry vpath is valid"),
    };
    if vpath.is_root() {
        return Err(format!(
            "entry_path {:?} must name a file inside the project root",
            entry_path
        ));
    }
    Ok(FileId::unique(RootedPath::new(VirtualRoot::Project, vpath)))
}

/// Normalize a caller-supplied project path to the `/a/b.typ` form used by
/// overrides. Backslashes and `.` are accepted, `..` is collapsed, and a
/// path that escapes the root is rejected.
fn normalize_override_key(path: &str) -> Option<String> {
    let slash = path.replace('\\', "/");
    let candidate = format!("/{}", slash.trim_start_matches('/'));
    let vpath = VirtualPath::new(candidate).ok()?;
    if vpath.is_root() {
        return None;
    }
    Some(vpath.get_with_slash().to_owned())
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

    /// `refresh_font_cache` clears the process-wide cache, so tests that
    /// assert reuse across calls must not overlap with it.
    static CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn lock_cache_tests() -> MutexGuard<'static, ()> {
        CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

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

    fn project_id(path: &str) -> FileId {
        RootedPath::new(
            VirtualRoot::Project,
            VirtualPath::new(path).expect("valid project path"),
        )
        .intern()
    }

    #[test]
    fn entry_id_is_unique_and_never_shadows_a_real_file() {
        let entry = entry_file_id(None).expect("default entry");
        assert_eq!(
            entry.vpath().get_with_slash(),
            DEFAULT_ENTRY_VPATH,
            "the default entry sits at the root under a synthetic name"
        );
        assert_ne!(
            entry,
            project_id("/main.typ"),
            "a path lookup for main.typ must stay a different file id"
        );
        assert_ne!(
            entry,
            project_id(DEFAULT_ENTRY_VPATH),
            "the synthetic name is not even reachable by path"
        );
        // Every call yields a fresh identity, so two worlds never share a
        // main file id by accident.
        assert_ne!(entry, entry_file_id(None).expect("default entry"));
    }

    #[test]
    fn entry_path_normalizes_subdirectories_and_parent_segments() {
        let nested = entry_file_id(Some(Path::new("chapters/intro.typ"))).expect("nested entry");
        assert_eq!(nested.vpath().get_with_slash(), "/chapters/intro.typ");

        let windows = entry_file_id(Some(Path::new("chapters\\intro.typ"))).expect("win entry");
        assert_eq!(windows.vpath().get_with_slash(), "/chapters/intro.typ");

        let collapsed =
            entry_file_id(Some(Path::new("chapters/../main.typ"))).expect("collapsed entry");
        assert_eq!(collapsed.vpath().get_with_slash(), "/main.typ");

        assert!(
            entry_file_id(Some(Path::new("../main.typ"))).is_err(),
            "an entry outside the project root must be rejected"
        );
        assert!(entry_file_id(Some(Path::new(""))).is_err());
        assert!(entry_file_id(Some(Path::new("/"))).is_err());
    }

    #[test]
    fn overrides_normalize_windows_separators_and_dot_segments() {
        let mut world = TwWorld::new(
            load_fonts(&[]),
            None,
            Arc::new(Vec::new()),
            "entry".to_owned(),
        );
        let mut overrides = HashMap::new();
        overrides.insert("chapter\\sub\\..\\b.typ".to_owned(), "windows".to_owned());
        overrides.insert("./a.typ".to_owned(), "dot".to_owned());
        overrides.insert("/nested/./c.typ".to_owned(), "abs".to_owned());
        overrides.insert("../escape.typ".to_owned(), "invalid".to_owned());
        overrides.insert("a/../../escape.typ".to_owned(), "invalid".to_owned());
        world.set_overrides(overrides);

        assert_eq!(
            world.override_text(project_id("/chapter/b.typ")),
            Some("windows")
        );
        assert_eq!(world.override_text(project_id("/a.typ")), Some("dot"));
        assert_eq!(
            world.override_text(project_id("/nested/c.typ")),
            Some("abs")
        );
        assert_eq!(world.override_text(project_id("/escape.typ")), None);
        assert_eq!(
            world.override_text(project_id("/a/escape.typ")),
            None,
            "a rejected key must not leave a partial override behind"
        );
    }

    #[test]
    fn package_file_paths_are_display_paths_not_disk_paths() {
        let spec: typst::syntax::package::PackageSpec =
            "@preview/pkg:1.2.3".parse().expect("valid package spec");
        let id = RootedPath::new(
            VirtualRoot::Package(spec),
            VirtualPath::new("src/lib.typ").expect("valid package path"),
        )
        .intern();
        let world = TwWorld::new(
            load_fonts(&[]),
            Some(PathBuf::from("/root")),
            Arc::new(Vec::new()),
            String::new(),
        );
        assert_eq!(
            world.file_path(id),
            PathBuf::from("@preview/pkg:1.2.3/src/lib.typ"),
            "package diagnostics name the package and virtual path, not a guessed disk path"
        );
    }

    #[test]
    fn font_cache_reuses_equivalent_directory_keys() {
        let _guard = lock_cache_tests();
        let temp = tempfile::tempdir().expect("tempdir");
        let fonts = temp.path().join("fonts");
        std::fs::create_dir_all(fonts.join("nested")).expect("font dirs");

        let first = load_fonts(std::slice::from_ref(&fonts));
        let dotted = load_fonts(&[fonts.join(".")]);
        let collapsed = load_fonts(&[fonts.join("nested").join("..")]);
        assert!(Arc::ptr_eq(&first, &dotted));
        assert!(Arc::ptr_eq(&first, &collapsed));

        // Missing directories cannot be canonicalized; lexical normalization
        // still gives both spellings one key.
        let missing = temp.path().join("missing");
        let plain = load_fonts(std::slice::from_ref(&missing));
        let with_parent = load_fonts(&[missing.join("nested").join("..")]);
        assert!(Arc::ptr_eq(&plain, &with_parent));
    }

    #[test]
    fn font_cache_is_bounded() {
        let _guard = lock_cache_tests();
        let temp = tempfile::tempdir().expect("tempdir");
        for index in 0..FONT_CACHE_CAPACITY + 4 {
            let dir = temp.path().join(format!("fonts-{index}"));
            let _ = load_fonts(std::slice::from_ref(&dir));
        }
        let cache = lock_font_cache();
        assert!(cache.entries.len() <= FONT_CACHE_CAPACITY);
        assert_eq!(cache.entries.len(), cache.order.len());
    }

    #[test]
    fn refresh_font_cache_makes_a_rescan_happen() {
        let _guard = lock_cache_tests();
        let temp = tempfile::tempdir().expect("tempdir");
        let fonts = temp.path().join("fonts");
        std::fs::create_dir_all(&fonts).expect("font dir");
        let garbage = fonts.join("garbage.ttf");
        std::fs::write(&garbage, b"not a font").expect("write garbage");

        let cached = load_fonts(std::slice::from_ref(&fonts));
        assert_eq!(cached.skipped_files, 1);

        std::fs::remove_file(&garbage).expect("remove garbage");
        let still_cached = load_fonts(std::slice::from_ref(&fonts));
        assert!(Arc::ptr_eq(&cached, &still_cached));
        assert_eq!(
            still_cached.skipped_files, 1,
            "the cache keeps serving the snapshot taken before the change"
        );

        refresh_font_cache();
        let rescanned = load_fonts(std::slice::from_ref(&fonts));
        assert!(!Arc::ptr_eq(&cached, &rescanned));
        assert_eq!(rescanned.skipped_files, 0);
    }
}
