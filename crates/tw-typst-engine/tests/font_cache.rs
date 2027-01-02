//! Font discovery is cached process-wide per normalized directory list.
//! These tests pin the two halves of that contract: repeated engine creation
//! reuses the scanned store, and `refresh_font_cache` makes a later engine
//! rescan after files change.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tw_typst_engine::{Engine, EngineConfig, refresh_font_cache};

const LOCAL_FAMILY: &str = "TeX Gyre Termes Math";

/// Both tests clear the process-wide cache, so they must not overlap.
static TEST_LOCK: Mutex<()> = Mutex::new(());

fn test_font() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("testdata")
        .join("nudt-paper")
        .join("font")
        .join("texgyretermes-math.otf")
}

fn engine_with_fonts(fonts: &Path) -> Engine {
    Engine::new(EngineConfig {
        font_dirs: vec![fonts.to_path_buf()],
        ..EngineConfig::default()
    })
    .expect("engine creation")
}

fn has_local_family(engine: &Engine) -> bool {
    engine
        .font_families()
        .iter()
        .any(|family| family.eq_ignore_ascii_case(LOCAL_FAMILY))
}

#[test]
fn font_cache_is_reused_until_explicitly_refreshed() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let temp = tempfile::tempdir().expect("tempdir");
    let fonts = temp.path().join("fonts");
    std::fs::create_dir_all(&fonts).expect("font dir");

    // First engine scans an empty directory (only embedded fonts exist).
    let before = engine_with_fonts(&fonts);
    assert!(!has_local_family(&before));
    assert_eq!(before.skipped_font_files(), 0);

    // Installing files changes the directory, but the cached store is reused
    // for the same normalized directory list.
    std::fs::copy(test_font(), fonts.join("texgyretermes-math.otf")).expect("copy font");
    std::fs::write(fonts.join("garbage.ttf"), b"definitely not a font").expect("garbage font");
    let cached = engine_with_fonts(&fonts);
    assert!(
        !has_local_family(&cached),
        "without a refresh the new engine must see the cached snapshot"
    );
    assert_eq!(
        cached.skipped_font_files(),
        0,
        "the cached snapshot predates the garbage file"
    );

    // An explicit refresh drops the cache; the next engine rescans.
    refresh_font_cache();
    let fresh = engine_with_fonts(&fonts);
    assert!(
        has_local_family(&fresh),
        "after refresh the local font must be discovered"
    );
    assert_eq!(fresh.skipped_font_files(), 1);

    // Engines created before the refresh keep their immutable snapshot.
    assert!(!has_local_family(&before));
    assert!(!has_local_family(&cached));

    // A configured directory claimed by an engine still works after the
    // global cache was cleared: the engine itself owns its font store.
    fresh.submit("Hello".to_owned());
    let output = fresh
        .compile_blocking(std::time::Duration::from_secs(60))
        .expect("compile with the refreshed fonts");
    assert!(!output.pages.is_empty());
}

#[test]
fn equivalent_font_directory_spellings_share_one_store() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let temp = tempfile::tempdir().expect("tempdir");
    let fonts = temp.path().join("fonts");
    std::fs::create_dir_all(fonts.join("nested")).expect("font dir");
    std::fs::copy(test_font(), fonts.join("texgyretermes-math.otf")).expect("copy font");

    refresh_font_cache();
    let plain = engine_with_fonts(&fonts);
    assert!(has_local_family(&plain));

    // Write another broken font; a differently spelled path to the same
    // directory must hit the same cache entry, not rescan.
    std::fs::write(fonts.join("garbage.ttf"), b"not a font").expect("garbage");
    for spelling in [fonts.join("."), fonts.join("nested").join("..")] {
        let equivalent = engine_with_fonts(&spelling);
        assert!(has_local_family(&equivalent));
        assert_eq!(
            equivalent.skipped_font_files(),
            0,
            "{} normalizes to the cached directory",
            spelling.display()
        );
    }
}
