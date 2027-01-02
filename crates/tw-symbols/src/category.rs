//! Category assignment for catalog entries.
//!
//! The category of an entry is derived from its *base name* (the path with
//! modifier suffixes removed), with Unicode range fallbacks for names that are
//! not listed in any table. Rules, in evaluation order:
//!
//! 1. Explicit name tables (the constants below). The Greek table is matched
//!    case-insensitively so both `alpha` and `Alpha` hit it; every other table
//!    is matched exactly.
//! 2. Greek fallback: any base whose rendered char falls in the Greek and
//!    Coptic block `U+0370..=U+03FF` is Greek. This covers names that are not
//!    in the fixed table (for example future numbered variants).
//! 3. Arrow fallback: chars in the Arrows block `U+2190..=U+21FF`,
//!    Supplemental Arrows-A `U+27F0..=U+27FF` or Supplemental Arrows-B
//!    `U+2900..=U+297F` are Arrow.
//! 4. Latin letter fallback: alphabetic chars from the Mathematical
//!    Alphanumeric Symbols block `U+1D400..=U+1D7FF` or from the Letterlike
//!    Symbols block `U+2100..=U+214F` are LatinLetter. The Letterlike range is
//!    safe as a fallback because every Letterlike char that codex 0.3.0 ships
//!    (number sign, trademark, sound recording copyright, inverted Omega, ...)
//!    belongs to a base name already resolved by an earlier rule.
//! 5. Everything else is Other.
//!
//! Name tables are plain code constants so that assignment is deterministic
//! and testable without consulting external data.

/// Panel categories, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// Greek letters (`alpha`, `Alpha`, `theta.alt`, ...).
    Greek,
    /// Latin letters, including double-struck and Letterlike forms (`AA`,
    /// `ell`, `angstrom`, ...).
    LatinLetter,
    /// Binary and n-ary math operators (`plus`, `times`, `integral`, `sum`, ...).
    MathOperator,
    /// Arrows, harpoons and tacks (`arrow.r.long`, `mapsto`, ...).
    Arrow,
    /// Binary relations (`eq`, `lt`, `gt`, `approx`, ...).
    Relation,
    /// Logical symbols (`forall`, `exists`, `and`, `or`, `not`, ...).
    Logic,
    /// Set theory (`in`, `subset`, `union`, `inter`, `emptyset`, ...).
    SetTheory,
    /// Geometric shapes (`circle`, `square`, `triangle`, `angle`, ...).
    Geometry,
    /// Musical notation (`note.up`, `flat`, `sharp`, ...).
    Music,
    /// Currency signs (`dollar`, `euro`, `yen`, ...).
    Currency,
    /// Punctuation, delimiters and accents (`comma`, `quote.double`, `paren.l`, ...).
    Punctuation,
    /// Everything that does not fit a table above.
    Other,
}

impl Category {
    /// All categories in display order.
    pub const ALL: &'static [Category] = &[
        Self::Greek,
        Self::LatinLetter,
        Self::MathOperator,
        Self::Arrow,
        Self::Relation,
        Self::Logic,
        Self::SetTheory,
        Self::Geometry,
        Self::Music,
        Self::Currency,
        Self::Punctuation,
        Self::Other,
    ];

    /// Chinese label used by the symbol panel sidebar.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Greek => "希腊字母",
            Self::LatinLetter => "拉丁字母",
            Self::MathOperator => "数学运算",
            Self::Arrow => "箭头",
            Self::Relation => "关系符",
            Self::Logic => "逻辑",
            Self::SetTheory => "集合论",
            Self::Geometry => "几何",
            Self::Music => "音乐",
            Self::Currency => "货币",
            Self::Punctuation => "标点",
            Self::Other => "其他",
        }
    }
}

/// Greek letter base names; matched case-insensitively (`alpha` and `Alpha`).
const GREEK_BASES: &[&str] = &[
    "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa",
    "lambda", "mu", "nu", "xi", "omicron", "pi", "rho", "sigma", "tau", "upsilon", "phi", "chi",
    "psi", "omega", "digamma",
];

/// Currency base names (the codex currency section).
const CURRENCY_BASES: &[&str] = &[
    "afghani", "baht", "bitcoin", "cedi", "cent", "currency", "dollar", "dong", "dorome", "dram",
    "euro", "guarani", "hryvnia", "kip", "lari", "lira", "manat", "naira", "pataca", "peso",
    "pound", "riel", "riyal", "ruble", "rupee", "shekel", "som", "taka", "taman", "tenge",
    "togrog", "won", "yen", "yuan",
];

/// Music notation base names.
const MUSIC_BASES: &[&str] = &["note", "rest", "natural", "flat", "sharp"];

/// Set theory base names.
const SET_BASES: &[&str] = &[
    "emptyset",
    "nothing",
    "without",
    "complement",
    "in",
    "subset",
    "supset",
    "union",
    "inter",
];

/// Logic base names.
const LOGIC_BASES: &[&str] = &[
    "forall",
    "exists",
    "top",
    "bot",
    "not",
    "and",
    "or",
    "xor",
    "models",
    "forces",
    "therefore",
    "because",
    "qed",
];

/// Binary relation base names.
const RELATION_BASES: &[&str] = &[
    "eq", "gt", "lt", "approx", "asymp", "prec", "succ", "equiv", "smt", "lat", "prop", "original",
    "image", "divides",
];

/// Arrow, harpoon and tack base names.
const ARROW_BASES: &[&str] = &[
    "arrow",
    "arrows",
    "arrowhead",
    "harpoon",
    "harpoons",
    "tack",
    "mapsto",
    "mapsfrom",
];

/// Math operator base names. `dot` is listed here because its variants are
/// overwhelmingly math dots (`dot.op` is the operator typst math uses).
const OPERATOR_BASES: &[&str] = &[
    "ast",
    "compose",
    "convolve",
    "div",
    "dot",
    "gradient",
    "integral",
    "interleave",
    "join",
    "bowtie",
    "laplace",
    "minus",
    "multimap",
    "nabla",
    "partial",
    "plus",
    "product",
    "ratio",
    "smash",
    "sum",
    "times",
    "wreath",
];

/// Geometry and shape base names.
const GEOMETRY_BASES: &[&str] = &[
    "angle",
    "angzarr",
    "circle",
    "diamond",
    "diameter",
    "ellipse",
    "hexa",
    "lozenge",
    "penta",
    "parallel",
    "parallelogram",
    "perp",
    "rect",
    "square",
    "star",
    "triangle",
];

/// Letterlike base names that are Latin letters but fall outside the
/// Unicode fallback ranges.
const LATIN_LETTER_BASES: &[&str] = &["angstrom", "ell", "pee", "planck", "Re", "Im", "dotless"];

/// Punctuation, delimiter and accent base names.
const PUNCTUATION_BASES: &[&str] = &[
    "acute",
    "amp",
    "at",
    "backslash",
    "bar",
    "brace",
    "bracket",
    "breve",
    "bullet",
    "caret",
    "caron",
    "ceil",
    "chevron",
    "co",
    "colon",
    "comma",
    "corner",
    "dagger",
    "dash",
    "diaer",
    "excl",
    "fence",
    "floor",
    "grave",
    "hat",
    "hash",
    "hyph",
    "interrobang",
    "macron",
    "mustache",
    "numero",
    "paren",
    "percent",
    "permille",
    "permyriad",
    "pilcrow",
    "prime",
    "quest",
    "quote",
    "section",
    "semi",
    "shell",
    "slash",
    "dots",
    "tilde",
    "underscore",
];

/// Assign a category to an entry, given its base name and rendered char.
pub(crate) fn categorize(base: &str, rendered: char) -> Category {
    if GREEK_BASES
        .iter()
        .any(|name| name.eq_ignore_ascii_case(base))
    {
        return Category::Greek;
    }
    let tables = [
        (CURRENCY_BASES, Category::Currency),
        (MUSIC_BASES, Category::Music),
        (SET_BASES, Category::SetTheory),
        (LOGIC_BASES, Category::Logic),
        (RELATION_BASES, Category::Relation),
        (ARROW_BASES, Category::Arrow),
        (OPERATOR_BASES, Category::MathOperator),
        (GEOMETRY_BASES, Category::Geometry),
        (LATIN_LETTER_BASES, Category::LatinLetter),
        (PUNCTUATION_BASES, Category::Punctuation),
    ];
    for (table, category) in tables {
        if table.contains(&base) {
            return category;
        }
    }
    // Unicode range fallbacks for names absent from the tables above.
    if ('\u{0370}'..='\u{03FF}').contains(&rendered) {
        return Category::Greek;
    }
    if matches!(
        rendered,
        '\u{2190}'..='\u{21FF}' | '\u{27F0}'..='\u{27FF}' | '\u{2900}'..='\u{297F}'
    ) {
        return Category::Arrow;
    }
    if rendered.is_alphabetic()
        && matches!(rendered, '\u{1D400}'..='\u{1D7FF}' | '\u{2100}'..='\u{214F}')
    {
        return Category::LatinLetter;
    }
    Category::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_chinese() {
        let expected = [
            (Category::Greek, "希腊字母"),
            (Category::LatinLetter, "拉丁字母"),
            (Category::MathOperator, "数学运算"),
            (Category::Arrow, "箭头"),
            (Category::Relation, "关系符"),
            (Category::Logic, "逻辑"),
            (Category::SetTheory, "集合论"),
            (Category::Geometry, "几何"),
            (Category::Music, "音乐"),
            (Category::Currency, "货币"),
            (Category::Punctuation, "标点"),
            (Category::Other, "其他"),
        ];
        for (category, label) in expected {
            assert_eq!(category.label(), label);
        }
    }

    #[test]
    fn all_matches_declaration_order() {
        let declared = [
            Category::Greek,
            Category::LatinLetter,
            Category::MathOperator,
            Category::Arrow,
            Category::Relation,
            Category::Logic,
            Category::SetTheory,
            Category::Geometry,
            Category::Music,
            Category::Currency,
            Category::Punctuation,
            Category::Other,
        ];
        assert_eq!(Category::ALL, &declared);
    }

    #[test]
    fn name_tables() {
        assert_eq!(categorize("alpha", 'α'), Category::Greek);
        assert_eq!(categorize("Alpha", 'Α'), Category::Greek);
        assert_eq!(categorize("theta", 'ϑ'), Category::Greek);
        assert_eq!(categorize("euro", '€'), Category::Currency);
        assert_eq!(categorize("note", '♪'), Category::Music);
        assert_eq!(categorize("union", '∪'), Category::SetTheory);
        assert_eq!(categorize("forall", '∀'), Category::Logic);
        assert_eq!(categorize("lt", '<'), Category::Relation);
        assert_eq!(categorize("arrow", '→'), Category::Arrow);
        assert_eq!(categorize("plus", '+'), Category::MathOperator);
        assert_eq!(categorize("square", '□'), Category::Geometry);
        assert_eq!(categorize("ell", 'ℓ'), Category::LatinLetter);
        assert_eq!(categorize("quote", '"'), Category::Punctuation);
    }

    #[test]
    fn unicode_fallbacks() {
        // Unknown names resolved by char range.
        assert_eq!(categorize("mystery-name", 'α'), Category::Greek);
        assert_eq!(categorize("mystery-name", '→'), Category::Arrow);
        assert_eq!(categorize("mystery-name", '⟶'), Category::Arrow);
        assert_eq!(categorize("mystery-name", '𝔸'), Category::LatinLetter);
        assert_eq!(categorize("mystery-name", 'ℓ'), Category::LatinLetter);
        assert_eq!(categorize("mystery-name", '%'), Category::Other);
        assert_eq!(categorize("mystery-name", '␣'), Category::Other);
    }

    #[test]
    fn name_tables_beat_char_ranges() {
        // omega.inv renders as U+2127 (Letterlike) but its base name wins.
        assert_eq!(categorize("omega", '℧'), Category::Greek);
    }

    #[test]
    fn every_table_member_maps_to_its_table_category() {
        for name in GREEK_BASES {
            assert_eq!(categorize(name, '\u{10FFFF}'), Category::Greek, "{name}");
            assert_eq!(
                categorize(&name.to_ascii_uppercase(), '\u{10FFFF}'),
                Category::Greek,
                "{name} (uppercase)"
            );
        }
        let tables: [(&[&str], Category); 10] = [
            (CURRENCY_BASES, Category::Currency),
            (MUSIC_BASES, Category::Music),
            (SET_BASES, Category::SetTheory),
            (LOGIC_BASES, Category::Logic),
            (RELATION_BASES, Category::Relation),
            (ARROW_BASES, Category::Arrow),
            (OPERATOR_BASES, Category::MathOperator),
            (GEOMETRY_BASES, Category::Geometry),
            (LATIN_LETTER_BASES, Category::LatinLetter),
            (PUNCTUATION_BASES, Category::Punctuation),
        ];
        for (table, category) in tables {
            for &name in table {
                assert_eq!(
                    categorize(name, '\u{10FFFF}'),
                    category,
                    "{name} should be {category:?}"
                );
            }
        }
    }

    #[test]
    fn unicode_fallback_endpoints() {
        // Greek and Coptic block.
        for ch in ['\u{0370}', '\u{03FF}'] {
            assert_eq!(categorize("mystery", ch), Category::Greek, "{ch:?}");
        }
        for ch in ['\u{036F}', '\u{0400}'] {
            assert_eq!(categorize("mystery", ch), Category::Other, "{ch:?}");
        }
        // Arrows, Supplemental Arrows-A and Supplemental Arrows-B.
        for ch in [
            '\u{2190}', '\u{21FF}', '\u{27F0}', '\u{27FF}', '\u{2900}', '\u{297F}',
        ] {
            assert_eq!(categorize("mystery", ch), Category::Arrow, "{ch:?}");
        }
        for ch in [
            '\u{218F}', '\u{2200}', '\u{27EF}', '\u{2800}', '\u{28FF}', '\u{2980}',
        ] {
            assert_eq!(categorize("mystery", ch), Category::Other, "{ch:?}");
        }
        // Mathematical Alphanumeric Symbols and Letterlike Symbols only fall
        // back for alphabetic characters.
        for ch in ['\u{1D400}', '\u{1D7CB}', '\u{2102}'] {
            assert_eq!(categorize("mystery", ch), Category::LatinLetter, "{ch:?}");
        }
        for ch in [
            '\u{1D7CE}',
            '\u{1D7FF}',
            '\u{2100}',
            '\u{214F}',
            '\u{1D3FF}',
        ] {
            assert_eq!(categorize("mystery", ch), Category::Other, "{ch:?}");
        }
    }
}
