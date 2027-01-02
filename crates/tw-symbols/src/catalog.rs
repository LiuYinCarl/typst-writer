//! The flat symbol catalog built from the codex `SYM` module.

use std::collections::HashMap;

use codex::{Def, Module};

use crate::category::{Category, categorize};

/// One modifier variant of a symbol.
///
/// `modifier` is the dotted modifier string without the base name
/// (`""` for the default variant, `"alt"` for `alpha.alt`, `"r.long"` for
/// `arrow.r.long`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SymbolVariant {
    /// The modifier string (`""` marks the default variant).
    pub modifier: String,
    /// The Unicode character this variant renders as.
    pub char: char,
}

/// A single selectable symbol entry.
///
/// Every variant of every codex symbol becomes one entry: `alpha` and
/// `alpha.alt` are two entries that reference each other through `variants`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SymbolEntry {
    /// Full dotted typst name, e.g. `alpha`, `alpha.alt`, `arrow.r.long`.
    pub path: String,
    /// Base name with modifier suffixes removed (`alpha.alt` -> `alpha`).
    pub base: String,
    /// The Unicode character this entry inserts.
    pub char: char,
    /// codex-provided text for this entry, cleaned to a single line.
    ///
    /// codex 0.3.0 does not ship documentation strings; the only per-definition
    /// text it exposes is the deprecation message, which is surfaced here.
    /// Empty for everything that is not deprecated.
    pub doc: String,
    /// Panel category assigned by the rules documented in [`crate::category`].
    pub category: Category,
    /// All *other* single-char variants of the same base name.
    pub variants: Vec<SymbolVariant>,
}

/// Search score tiers, higher is better. Documented in [`SymbolCatalog::search`].
const SCORE_EXACT: u8 = 4;
const SCORE_PATH_PREFIX: u8 = 3;
const SCORE_SUBSTRING: u8 = 2;
const SCORE_FUZZY: u8 = 1;

/// Flat, sorted catalog of every symbol variant in codex `SYM`.
///
/// Entries are ordered by category (in [`Category::ALL`] order) and then by
/// path lexicographically, so iteration order is stable across builds.
#[derive(Clone, Debug)]
pub struct SymbolCatalog {
    entries: Vec<SymbolEntry>,
    index: HashMap<String, usize>,
}

/// One codex symbol: a base name plus all of its usable variants.
struct SymbolGroup {
    base: String,
    /// `(modifier, char, doc)` triples; `modifier` is `""` for the default.
    variants: Vec<(String, char, String)>,
}

impl SymbolCatalog {
    /// Build the catalog by walking `codex::SYM`, including nested modules.
    ///
    /// Variants whose value is not exactly one Unicode scalar (codex models
    /// some emoji-style sequences such as `square.stroked.tiny` with a
    /// variation selector) are skipped, because the panel inserts single
    /// `char`s only.
    pub fn build() -> Self {
        let mut groups = Vec::new();
        collect_groups(codex::SYM, "", &mut groups);

        let mut entries = Vec::new();
        for group in &groups {
            for (position, (modifier, rendered, doc)) in group.variants.iter().enumerate() {
                let path = if modifier.is_empty() {
                    group.base.clone()
                } else {
                    format!("{}.{}", group.base, modifier)
                };
                let variants = group
                    .variants
                    .iter()
                    .enumerate()
                    .filter(|(other, _)| *other != position)
                    .map(|(_, (modifier, rendered, _))| SymbolVariant {
                        modifier: modifier.clone(),
                        char: *rendered,
                    })
                    .collect();
                entries.push(SymbolEntry {
                    path,
                    base: group.base.clone(),
                    char: *rendered,
                    doc: doc.clone(),
                    category: categorize(&group.base, *rendered),
                    variants,
                });
            }
        }

        Self::from_entries(entries)
    }

    /// Build the lookup structure from collected entries, sorting them and
    /// defensively dropping duplicate paths.
    ///
    /// codex data currently has unique paths, but a future codex release must
    /// not be able to break the invariant that every index entry maps back to
    /// its own catalog row. The first row in sorted order wins; any later
    /// duplicate path is discarded before the index is built.
    fn from_entries(mut entries: Vec<SymbolEntry>) -> Self {
        entries.sort_by(|a, b| {
            a.category
                .cmp(&b.category)
                .then_with(|| a.path.cmp(&b.path))
        });
        entries.dedup_by(|later, earlier| later.path == earlier.path);
        let index: HashMap<String, usize> = entries
            .iter()
            .enumerate()
            .map(|(position, entry)| (entry.path.clone(), position))
            .collect();
        debug_assert_eq!(index.len(), entries.len());
        Self { entries, index }
    }

    /// All entries, sorted by category then path.
    pub fn entries(&self) -> &[SymbolEntry] {
        &self.entries
    }

    /// Look up an entry by full dotted path (`alpha`, `arrow.r.long`, ...).
    pub fn get(&self, path: &str) -> Option<&SymbolEntry> {
        self.index
            .get(path)
            .map(|&position| &self.entries[position])
    }

    /// Deterministic fuzzy search.
    ///
    /// Matching is case-insensitive. Score tiers, highest first:
    ///
    /// 1. exact match on the path;
    /// 2. path starts with the query;
    /// 3. path contains the query;
    /// 4. the query is a single char equal (case-insensitively) to the entry
    ///    char, or the query is a subsequence of the path.
    ///
    /// Two other prefix shapes are unreachable by construction and so not
    /// tiers of their own: the base name starting with the query implies the
    /// path (base plus modifiers) does too, and a `.`-separated path token
    /// starting with the query implies the path contains it.
    ///
    /// Ties are broken by the stable entry order, so the same query always
    /// yields the same results. An empty (or whitespace-only) query and a
    /// limit of zero return an empty list.
    pub fn search(&self, query: &str, limit: usize) -> Vec<&SymbolEntry> {
        let query = query.trim().to_lowercase();
        if query.is_empty() || limit == 0 {
            return Vec::new();
        }
        let single_char = if query.chars().count() == 1 {
            query.chars().next()
        } else {
            None
        };
        let mut scored: Vec<(u8, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(position, entry)| {
                score_entry(entry, &query, single_char).map(|score| (score, position))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored
            .into_iter()
            .take(limit)
            .map(|(_, position)| &self.entries[position])
            .collect()
    }

    /// Non-empty categories with their entry counts, in [`Category::ALL`]
    /// order.
    pub fn groups(&self) -> Vec<(Category, usize)> {
        Category::ALL
            .iter()
            .filter_map(|category| {
                let count = self
                    .entries
                    .iter()
                    .filter(|entry| entry.category == *category)
                    .count();
                (count > 0).then_some((*category, count))
            })
            .collect()
    }

    /// All categories in display order.
    pub fn categories() -> &'static [Category] {
        Category::ALL
    }

    /// Number of entries in the catalog.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the catalog has no entries (never true for codex data).
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The string to insert into the buffer for this entry: the character itself.
///
/// typst math mode natively accepts Unicode, so this is the preferred form.
pub fn unicode_form(entry: &SymbolEntry) -> String {
    entry.char.to_string()
}

/// The name form of this entry as typed in typst math mode (`alpha.alt`).
pub fn name_form(entry: &SymbolEntry) -> String {
    entry.path.clone()
}

/// Recursively collect one [`SymbolGroup`] per codex symbol.
fn collect_groups(module: Module, prefix: &str, out: &mut Vec<SymbolGroup>) {
    for (name, binding) in module.iter() {
        let base = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}.{name}")
        };
        match binding.def {
            Def::Module(nested) => collect_groups(nested, &base, out),
            Def::Symbol(symbol) => {
                let variants = symbol
                    .variants()
                    .filter_map(|(modifiers, value, deprecation)| {
                        let mut chars = value.chars();
                        let rendered = chars.next()?;
                        (chars.next().is_none()).then(|| {
                            let doc = deprecation
                                .or(binding.deprecation)
                                .map(clean_text)
                                .unwrap_or_default();
                            (modifiers.as_str().to_string(), rendered, doc)
                        })
                    })
                    .collect();
                out.push(SymbolGroup { base, variants });
            }
        }
    }
}

/// Collapse a codex text to a single line of single-spaced words.
fn clean_text(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<&str>>().join(" ")
}

/// Score one entry against the query; `None` means no match.
fn score_entry(entry: &SymbolEntry, query: &str, single_char: Option<char>) -> Option<u8> {
    let path = entry.path.to_lowercase();
    if path == query {
        return Some(SCORE_EXACT);
    }
    if path.starts_with(query) {
        return Some(SCORE_PATH_PREFIX);
    }
    if path.contains(query) {
        return Some(SCORE_SUBSTRING);
    }
    if let Some(query_char) = single_char
        && entry.char.to_lowercase().eq(std::iter::once(query_char))
    {
        return Some(SCORE_FUZZY);
    }
    if is_subsequence(query, &path) {
        return Some(SCORE_FUZZY);
    }
    None
}

/// Whether `needle` is a (not necessarily contiguous) subsequence of
/// `haystack`. Separator dots on both sides are ignored, so a query such as
/// `ar.r.l` can match `arrow.r.long` without counting the dots as characters
/// to align. A needle made only of dots has no meaningful match.
fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut chars = needle.chars().filter(|c| *c != '.');
    let mut next = chars.next();
    if next.is_none() {
        return false;
    }
    for candidate in haystack.chars().filter(|c| *c != '.') {
        match next {
            None => return true,
            Some(expected) if expected == candidate => next = chars.next(),
            Some(_) => {}
        }
    }
    next.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> SymbolCatalog {
        SymbolCatalog::build()
    }

    #[test]
    fn build_is_large_enough() {
        assert!(catalog().len() >= 800);
    }

    #[test]
    fn alpha_entry() {
        let catalog = catalog();
        let alpha = catalog.get("alpha").expect("alpha exists");
        assert_eq!(alpha.char, 'α');
        assert_eq!(alpha.base, "alpha");
        assert_eq!(alpha.category, Category::Greek);
        // codex 0.3.0 defines alpha as a single-char symbol without variants;
        // the "alt" Greek variants live on theta, beta, phi, ... instead.
        assert!(alpha.variants.is_empty());
        let theta = catalog.get("theta").expect("theta exists");
        assert!(
            theta
                .variants
                .iter()
                .any(|variant| variant.modifier == "alt" && variant.char == 'ϑ')
        );
        assert_eq!(catalog.get("theta.alt").map(|entry| entry.char), Some('ϑ'));
    }

    #[test]
    fn arrow_long_variant() {
        let catalog = catalog();
        let long = catalog.get("arrow.r.long").expect("arrow.r.long exists");
        assert_eq!(long.char, '⟶');
        assert_eq!(long.base, "arrow");
        assert_eq!(long.category, Category::Arrow);
        // The bare `arrow` name has no default variant in codex 0.3.0; every
        // arrow variant carries a direction modifier.
        assert!(catalog.get("arrow").is_none());
    }

    #[test]
    fn paths_unique_and_wellformed() {
        let catalog = catalog();
        let mut seen = std::collections::HashSet::new();
        for entry in catalog.entries() {
            assert!(!entry.path.is_empty());
            assert!(!entry.path.starts_with('.') && !entry.path.ends_with('.'));
            assert!(!entry.path.contains(".."));
            assert!(seen.insert(entry.path.as_str()), "duplicate {}", entry.path);
            // Single scalar by construction, but pin the invariant here.
            let as_string = entry.char.to_string();
            let mut chars = as_string.chars();
            assert!(chars.next().is_some() && chars.next().is_none());
        }
        assert_eq!(seen.len(), catalog.len());
    }

    #[test]
    fn entries_sorted_by_category_then_path() {
        let catalog = catalog();
        for pair in catalog.entries().windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let ord = a.category.cmp(&b.category);
            assert!(
                ord.is_le() && (ord.is_lt() || a.path.as_str() <= b.path.as_str()),
                "order violated: {} then {}",
                a.path,
                b.path
            );
        }
    }

    #[test]
    fn category_spot_checks() {
        let catalog = catalog();
        let expect = [
            ("alpha", Category::Greek),
            ("Alpha", Category::Greek),
            ("theta.alt", Category::Greek),
            ("plus", Category::MathOperator),
            ("lt.eq", Category::Relation),
            ("forall", Category::Logic),
            ("union", Category::SetTheory),
            ("square.stroked", Category::Geometry),
            ("note.quarter.alt", Category::Music),
            ("euro", Category::Currency),
            ("quote.double", Category::Punctuation),
            ("control.nul", Category::Other),
        ];
        for (path, category) in expect {
            let entry = catalog
                .get(path)
                .unwrap_or_else(|| panic!("{path} should exist"));
            assert_eq!(entry.category, category, "category of {path}");
        }
        // Symbols whose codex definition starts directly with variants have
        // no bare path.
        for bare in ["note", "quote", "square"] {
            assert!(catalog.get(bare).is_none(), "{bare} has no default");
        }
    }

    #[test]
    fn variants_reference_siblings() {
        let catalog = catalog();
        let alt = catalog.get("theta.alt").expect("theta.alt exists");
        assert_eq!(alt.char, 'ϑ');
        assert!(
            alt.variants
                .iter()
                .any(|variant| variant.modifier.is_empty() && variant.char == 'θ')
        );
        // Every variant of every entry resolves to a real entry path.
        for entry in catalog.entries() {
            for variant in &entry.variants {
                let path = if variant.modifier.is_empty() {
                    entry.base.clone()
                } else {
                    format!("{}.{}", entry.base, variant.modifier)
                };
                assert!(catalog.get(&path).is_some(), "dangling variant {path}");
            }
        }
    }

    #[test]
    fn groups_match_categories_and_counts() {
        let catalog = catalog();
        let groups = catalog.groups();
        assert!(!groups.is_empty());
        let all = SymbolCatalog::categories();
        let mut positions = all
            .iter()
            .map(|category| groups.iter().position(|g| g.0 == *category));
        assert!(positions.all(|position| position.is_some()));
        for window in groups.windows(2) {
            let a = all.iter().position(|c| *c == window[0].0).unwrap();
            let b = all.iter().position(|c| *c == window[1].0).unwrap();
            assert!(a < b, "groups not in categories() order");
        }
        assert_eq!(groups.iter().map(|g| g.1).sum::<usize>(), catalog.len());
        let greek = groups.iter().find(|g| g.0 == Category::Greek).unwrap();
        assert!(greek.1 >= 50, "greek group suspiciously small");
    }

    #[test]
    fn search_exact_and_family() {
        let catalog = catalog();
        let results = catalog.search("alpha", 100);
        // Exact tier first; case-insensitive exact matches tie and fall back
        // to the stable entry order, where `Alpha` sorts before `alpha`.
        assert_eq!(results[0].path.to_lowercase(), "alpha");
        assert!(
            results
                .iter()
                .all(|entry| entry.base.eq_ignore_ascii_case("alpha"))
        );
        assert!(results.iter().any(|entry| entry.path == "alpha"));
        assert!(results.iter().any(|entry| entry.path == "Alpha"));
    }

    #[test]
    fn search_arrow_prefix_and_subsequence() {
        let catalog = catalog();
        for query in ["arrow", "arw", "ARROW"] {
            let results = catalog.search(query, 1000);
            assert!(!results.is_empty(), "query {query} matched nothing");
            // The arrow family dominates the head of the result list. At the
            // fuzzy tier a few distant matches (paths containing an `arrow`
            // token such as `plus.o.arrow`, or "narrow" as a subsequence)
            // are legitimate but must not crowd out real arrows.
            assert!(
                results
                    .iter()
                    .take(10)
                    .all(|entry| entry.base.starts_with("arrow") || entry.path.contains("arrow")),
                "query {query} head is not arrow family"
            );
        }
        let results = catalog.search("arrow", 1000);
        assert!(results.iter().any(|entry| entry.path == "arrow.r.long"));
        assert!(
            results.iter().all(|entry| entry.path.contains("arrow")),
            "query arrow matched path without arrow token"
        );
        let arw = catalog.search("arw", 1000);
        let total = arw.len();
        let arrowish = arw
            .iter()
            .filter(|entry| entry.base.starts_with("arrow"))
            .count();
        assert!(
            arrowish * 10 > total,
            "arrow family lost: {arrowish}/{total}"
        );
    }

    #[test]
    fn search_by_unicode_char() {
        let catalog = catalog();
        let results = catalog.search("α", 100);
        assert!(results.iter().any(|entry| entry.path == "alpha"));
        // Case folding applies to chars too: capital Alpha matches.
        assert!(results.iter().any(|entry| entry.path == "Alpha"));
    }

    #[test]
    fn search_case_insensitive() {
        let catalog = catalog();
        let lower = catalog.search("alpha", 100);
        let upper = catalog.search("ALPHA", 100);
        assert_eq!(lower, upper);
    }

    #[test]
    fn search_limit_and_determinism() {
        let catalog = catalog();
        assert_eq!(catalog.search("arrow", 3).len(), 3);
        assert_eq!(catalog.search("arrow", 0).len(), 0);
        let first = catalog.search("arrow", 50);
        let second = catalog.search("arrow", 50);
        assert_eq!(first, second);
        let limited = catalog.search("arrow", 5);
        assert_eq!(limited, first.iter().take(5).copied().collect::<Vec<_>>());
    }

    #[test]
    fn search_empty_query() {
        let catalog = catalog();
        assert!(catalog.search("", 10).is_empty());
        assert!(catalog.search("   ", 10).is_empty());
    }

    #[test]
    fn search_miss_is_empty() {
        let catalog = catalog();
        assert!(catalog.search("zzzzqqqq", 10).is_empty());
    }

    #[test]
    fn dotted_queries_ignore_separator_dots_on_both_sides() {
        let catalog = catalog();
        let exact = catalog.search("arrow.r.long", 10);
        assert_eq!(
            exact.first().map(|entry| entry.path.as_str()),
            Some("arrow.r.long")
        );
        let fuzzy = catalog.search("ar.r.l", 1000);
        assert!(
            fuzzy.iter().any(|entry| entry.path == "arrow.r.long"),
            "a dotted subsequence query reaches the dotted path"
        );
        let doubled = catalog.search("arrow..r.long", 1000);
        assert!(
            doubled.iter().any(|entry| entry.path == "arrow.r.long"),
            "extra dots in the needle are ignored like dots in the path"
        );
        // A needle of only dots filters down to nothing and must not match
        // every entry; matches may only come from the substring tiers.
        assert!(
            catalog
                .search("...", 1000)
                .iter()
                .all(|entry| entry.path.contains("..."))
        );
    }

    #[test]
    fn duplicate_paths_are_defensively_dropped_at_build() {
        let catalog = catalog();
        let original = catalog.entries().to_vec();
        let mut injected = original.clone();
        let mut duplicate = original[0].clone();
        duplicate.char = 'X';
        injected.push(duplicate);
        let rebuilt = SymbolCatalog::from_entries(injected);
        assert_eq!(rebuilt.len(), original.len());
        assert_eq!(
            rebuilt.get(&original[0].path).map(|entry| entry.char),
            Some(original[0].char),
            "the first sorted row wins over a later duplicate path"
        );
        assert_eq!(
            rebuilt
                .entries()
                .iter()
                .filter(|entry| entry.path == original[0].path)
                .count(),
            1
        );
        // The lookup table has exactly one row per entry, so `get` and
        // `entries` cannot disagree.
        for (position, entry) in rebuilt.entries().iter().enumerate() {
            assert_eq!(
                rebuilt.get(&entry.path).map(|found| found as *const _),
                Some(entry as *const _)
            );
            assert!(position < rebuilt.len());
        }
    }

    #[test]
    fn insertion_forms() {
        let catalog = catalog();
        let alpha = catalog.get("alpha").unwrap();
        assert_eq!(unicode_form(alpha), "α");
        assert_eq!(name_form(alpha), "alpha");
        let long = catalog.get("arrow.r.long").unwrap();
        assert_eq!(unicode_form(long), "⟶");
        assert_eq!(name_form(long), "arrow.r.long");
    }

    #[test]
    fn get_misses() {
        let catalog = catalog();
        assert!(catalog.get("").is_none());
        assert!(catalog.get("nope").is_none());
        assert!(catalog.get("alpha.nope").is_none());
    }

    #[test]
    fn deprecated_symbols_expose_reason() {
        let catalog = catalog();
        // gt.tri is deprecated in codex 0.3.0 in favour of gt.closed.
        let tri = catalog.get("gt.tri").expect("gt.tri exists");
        assert!(tri.doc.contains("deprecated"));
        assert!(tri.doc.contains("gt.closed"));
        assert!(!tri.doc.contains('\n'));
        assert_eq!(catalog.get("gt.closed").unwrap().doc, "");
    }
}
