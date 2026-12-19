//! Semantic highlighting bridge: tinymist's `textDocument/semanticTokens`
//! plugged into the editor's semantic token layer.
//!
//! The editor consumes the LSP `textDocument/semanticTokens/range` shape
//! through the `DocumentRangeSemanticTokensProvider` trait: the provider
//! returns delta-encoded tokens plus a legend naming each token type index.
//! The editor decodes the deltas itself and resolves every legend name
//! against the active highlight theme at paint time, layered on top of the
//! built-in tree-sitter highlighting.
//!
//! This module maps tinymist's token type indexes onto that vocabulary. The
//! legend order below mirrors the `semanticTokensProvider.legend.tokenTypes`
//! tinymist 0.15 advertises at `initialize` (extractable with
//! `tw_lsp::semantic_token_legend`); it is hard-coded here because the
//! current `LspBridge` carries no capability state. If tinymist changes its
//! legend in a later minor, this table is the one place to update.
//!
//! Name choices follow the shipped default themes: names those themes do
//! not define (`punctuation*`, `label`, `error`, `text`) resolve to no
//! style and stay unstyled, exactly like the tree-sitter path treats the
//! same captures. Operators map onto `keyword.operator`, which the theme
//! resolves through its dot-prefix fallback to the keyword style -- the
//! same capture the typst tree-sitter query uses -- so math operators stay
//! visible under the shipped themes.
//!
//! Token modifiers: the editor resolves exactly one legend name per token
//! and ignores the modifier bitmask entirely, so a modifier cannot style a
//! token on its own through this seam. Mapped modifiers are therefore
//! folded into the name at encode time: the legend gains extra entries
//! after the token type table, and a token carrying a mapped modifier bit
//! is re-indexed to that entry. Only modifiers with a real vocabulary
//! landing in the shipped themes are folded (`strong` to the bold entry,
//! `emph` to the italic entry); the rest (`math`, `readonly`, `static`,
//! `defaultLibrary`) have no distinct theme style and leave the
//! type-derived style untouched. When both bits are set the seam cannot
//! compose bold and italic, so `strong` wins deterministically.
//!
//! Fallback behavior: when tinymist is not connected the provider is not
//! installed and only tree-sitter highlighting runs. When the provider is
//! installed but a request fails, the editor keeps the previously cached
//! tokens (gpui-base swallows provider errors), and an empty result clears
//! the layer -- either way tree-sitter highlighting stays untouched and no
//! error reaches the user.

use std::ops::Range;

use gpui::{App, AppContext as _, Task, Window};
use gpui_component::Rope;
use gpui_component::input::DocumentRangeSemanticTokensProvider;
use lsp_types::{
    SemanticToken as LspSemanticToken, SemanticTokenType, SemanticTokens, SemanticTokensLegend,
};
use tw_lsp::SemanticToken;

use crate::providers::LspBridge;

/// tinymist 0.15 token types mapped onto the editor theme vocabulary, in
/// tinymist's exact legend order (first element is the tinymist name, kept
/// for documentation and the alignment test; second is the name the editor
/// resolves against `HighlightTheme` at paint time).
const TINYMIST_LEGEND: [(&str, &str); 23] = [
    ("comment", "comment"),
    ("string", "string"),
    ("keyword", "keyword"),
    // Math and code operators (`_`, `^`, `=`, `.`); the dot prefix falls
    // back to the keyword style under the shipped themes.
    ("operator", "keyword.operator"),
    ("number", "number"),
    ("function", "function"),
    // `#`-prefixed rules (`#set`, `#show`, `#let`): styled like attributes.
    ("decorator", "attribute"),
    ("type", "type"),
    // Module names in field access (`calc` in `calc.max`).
    ("namespace", "type"),
    ("bool", "boolean"),
    // The shipped themes define no punctuation style; brackets and commas
    // stay default-colored, as with the tree-sitter captures.
    ("punct", "punctuation"),
    ("escape", "string.escape"),
    ("link", "link_uri"),
    // Raw blocks (```...```): styled like literal text spans.
    ("raw", "text.literal"),
    ("label", "label"),
    // `@label` references: same vocabulary as the labels they point to.
    ("ref", "label"),
    // Section headings; the editor theme styles `title`.
    ("heading", "title"),
    // List markers (`-`, `+`, `1.`).
    ("marker", "punctuation.list_marker"),
    // Definition-list terms: styled like emphasis.
    ("term", "emphasis"),
    // Trailing delimiters of math expressions.
    ("delim", "punctuation.delimiter"),
    // Math operator names (`sum`) and operator-like identifiers.
    ("pol", "keyword.operator"),
    // The syntax palette has no error entry; error tokens stay unstyled.
    ("error", "error"),
    // Plain prose and modifier-only math content: intentionally unstyled.
    ("text", "text"),
];

/// tinymist 0.15 token modifier legend bit positions, in its advertised
/// `tokenModifiers` order (`strong, emph, math, readonly, static,
/// defaultLibrary`, probe-verified against tinymist 0.15.14). Only the two
/// bits with a real theme vocabulary landing are named; the other bits are
/// opaque and never alter the type-derived style.
const MODIFIER_STRONG: u32 = 1 << 0;
const MODIFIER_EMPH: u32 = 1 << 1;

/// Legend indexes of the modifier-derived entries appended after the
/// tinymist token type table.
const STRONG_LEGEND_INDEX: u32 = TINYMIST_LEGEND.len() as u32;
const EMPH_LEGEND_INDEX: u32 = STRONG_LEGEND_INDEX + 1;

/// The legend advertised to the editor: the theme vocabulary names in
/// tinymist's token type order, followed by the modifier-derived entries
/// (`emphasis.strong` for bold strong spans, `emphasis` for italic emph
/// spans) that [`encode_relative`] folds mapped modifier bits into.
///
/// `token_modifiers` stays empty: the editor ignores that dimension, so
/// modifier styling is delivered exclusively through the folded entries.
pub fn tinymist_legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: TINYMIST_LEGEND
            .iter()
            .map(|&(_, theme_name)| SemanticTokenType::new(theme_name))
            .chain([
                // `*strong*` spans: the shipped themes render this bold.
                SemanticTokenType::new("emphasis.strong"),
                // `_emph_` spans: the shipped themes render this italic.
                SemanticTokenType::new("emphasis"),
            ])
            .collect(),
        token_modifiers: vec![],
    }
}

/// Resolve the legend index a token is encoded under: its tinymist token
/// type, remapped to a modifier-derived entry when the token carries a
/// mapped modifier bit.
///
/// Only known tinymist type indexes are remapped. An out-of-range index
/// (legend drift between tinymist versions) passes through unchanged so it
/// stays skippable at decode time, exactly as with unmapped tokens.
fn legend_index_for(token: &SemanticToken) -> u32 {
    if token.token_type >= TINYMIST_LEGEND.len() as u32 {
        return token.token_type;
    }
    // Both bits set: `strong` wins; the seam resolves one name per token
    // and cannot compose bold with italic.
    if token.token_modifiers & MODIFIER_STRONG != 0 {
        STRONG_LEGEND_INDEX
    } else if token.token_modifiers & MODIFIER_EMPH != 0 {
        EMPH_LEGEND_INDEX
    } else {
        token.token_type
    }
}

impl DocumentRangeSemanticTokensProvider for LspBridge {
    fn legend(&self) -> SemanticTokensLegend {
        tinymist_legend()
    }

    fn semantic_tokens(
        &self,
        _text: &Rope,
        _range: Range<usize>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<SemanticTokens>> {
        let client = self.client.clone();
        let uri = self.uri.clone();
        cx.background_spawn(async move {
            match client.semantic_tokens_full(&uri) {
                // Nothing to apply (server declined, delta-shaped result, or
                // no tokens): an empty token set clears the semantic layer
                // and leaves tree-sitter highlighting as the only source.
                Ok(None) => Ok(SemanticTokens::default()),
                Ok(Some(tokens)) => Ok(SemanticTokens {
                    result_id: None,
                    data: encode_relative(&tokens),
                }),
                Err(error) => Err(anyhow::anyhow!("semantic tokens request failed: {error}")),
            }
        })
    }
}

/// Re-encode decoded absolute tokens into the editor's delta form.
///
/// The server protocol guarantees tokens arrive sorted by position; the
/// input is sorted defensively anyway because a delta encoding of unsorted
/// positions would produce bogus tokens (negative deltas clamp to zero).
/// Modifier bits are folded into the token type index here
/// ([`legend_index_for`]); the editor's decoder ignores modifiers, so the
/// outgoing bitset is always zero.
fn encode_relative(tokens: &[SemanticToken]) -> Vec<LspSemanticToken> {
    let mut sorted = tokens.to_vec();
    sorted.sort_by_key(|token| (token.line, token.start_char));
    let mut line: u32 = 0;
    let mut character: u32 = 0;
    sorted
        .iter()
        .map(|token| {
            let delta_line = token.line.saturating_sub(line);
            let delta_start = if delta_line > 0 {
                token.start_char
            } else {
                token.start_char.saturating_sub(character)
            };
            line = token.line;
            character = token.start_char;
            LspSemanticToken {
                delta_line,
                delta_start,
                length: token.length,
                token_type: legend_index_for(token),
                token_modifiers_bitset: 0,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{FontStyle, FontWeight};
    use gpui_component::highlighter::HighlightTheme;

    /// tinymist token types whose mapped names resolve under the shipped
    /// default themes. The complement (`punct`, `label`, `ref`, `marker`,
    /// `delim`, `error`, `text`) intentionally stays unstyled there, matching
    /// how the tree-sitter path treats the same vocabulary.
    const DEFAULT_STYLED_ENTRIES: [&str; 16] = [
        "comment",
        "string",
        "keyword",
        "operator",
        "number",
        "function",
        "decorator",
        "type",
        "namespace",
        "bool",
        "escape",
        "link",
        "raw",
        "heading",
        "term",
        "pol",
    ];

    /// Every legend entry stays aligned with tinymist's advertised order:
    /// position i carries the theme name for tinymist token type i, and the
    /// modifier-derived entries follow after the type table.
    #[test]
    fn legend_covers_the_full_tinymist_table_in_order() {
        let legend = tinymist_legend();
        assert_eq!(
            legend.token_types.len(),
            TINYMIST_LEGEND.len() + 2,
            "the 23 tinymist types plus the strong/emph entries"
        );
        assert_eq!(legend.token_modifiers, vec![]);
        for (entry, token_type) in TINYMIST_LEGEND.iter().zip(&legend.token_types) {
            assert_eq!(entry.1, token_type.as_str());
        }
        assert_eq!(
            legend
                .token_types
                .iter()
                .map(|token_type| token_type.as_str())
                .collect::<Vec<_>>(),
            vec![
                "comment",
                "string",
                "keyword",
                "keyword.operator",
                "number",
                "function",
                "attribute",
                "type",
                "type",
                "boolean",
                "punctuation",
                "string.escape",
                "link_uri",
                "text.literal",
                "label",
                "label",
                "title",
                "punctuation.list_marker",
                "emphasis",
                "punctuation.delimiter",
                "keyword.operator",
                "error",
                "text",
                "emphasis.strong",
                "emphasis",
            ]
        );
    }

    /// Each mapping entry must behave as documented: the styled subset has to
    /// resolve under the shipped default theme (a theme rename would silently
    /// drop those tokens at paint time), and the rest must stay unstyled.
    #[test]
    fn every_legend_entry_maps_as_documented() {
        let theme = HighlightTheme::default_dark();
        for (tinymist_name, theme_name) in TINYMIST_LEGEND {
            let style = theme.style(theme_name);
            if DEFAULT_STYLED_ENTRIES.contains(&tinymist_name) {
                assert!(
                    style.is_some(),
                    "theme has no style for {theme_name} (tinymist {tinymist_name}); \
                     the table says it must paint under the shipped themes"
                );
            } else {
                assert!(
                    style.is_none(),
                    "{theme_name} unexpectedly resolved under the default theme; \
                     move {tinymist_name} into DEFAULT_STYLED_ENTRIES"
                );
            }
        }
    }

    /// The styled subset also has to survive a theme switch: assert the same
    /// resolution on the light theme so dark-only palette changes surface here.
    #[test]
    fn styled_entries_resolve_under_the_light_theme_too() {
        let theme = HighlightTheme::default_light();
        for (tinymist_name, theme_name) in TINYMIST_LEGEND {
            if DEFAULT_STYLED_ENTRIES.contains(&tinymist_name) {
                assert!(
                    theme.style(theme_name).is_some(),
                    "light theme has no style for {theme_name} (tinymist {tinymist_name})"
                );
            }
        }
    }

    #[test]
    fn encode_relative_passes_single_tokens_through() {
        let tokens = [SemanticToken {
            line: 0,
            start_char: 2,
            length: 7,
            token_type: 2,
            token_modifiers: 0,
        }];
        assert_eq!(
            encode_relative(&tokens),
            vec![LspSemanticToken {
                delta_line: 0,
                delta_start: 2,
                length: 7,
                token_type: 2,
                token_modifiers_bitset: 0,
            }]
        );
    }

    #[test]
    fn encode_relative_encodes_line_jumps_and_same_line_wraps() {
        let tokens = [
            SemanticToken {
                line: 0,
                start_char: 2,
                length: 7,
                token_type: 2,
                token_modifiers: 0,
            },
            SemanticToken {
                line: 2,
                start_char: 4,
                length: 5,
                token_type: 1,
                token_modifiers: 0,
            },
            SemanticToken {
                line: 2,
                start_char: 10,
                length: 3,
                token_type: 0,
                token_modifiers: 0,
            },
        ];
        let encoded = encode_relative(&tokens);
        assert_eq!(encoded[1].delta_line, 2);
        assert_eq!(encoded[1].delta_start, 4, "character resets on a new line");
        assert_eq!(encoded[2].delta_line, 0, "same line keeps the line cursor");
        assert_eq!(
            encoded[2].delta_start, 6,
            "same line deltas from the last end"
        );
    }

    #[test]
    fn encode_relative_sorts_unsorted_input() {
        let tokens = [
            SemanticToken {
                line: 3,
                start_char: 0,
                length: 2,
                token_type: 1,
                token_modifiers: 0,
            },
            SemanticToken {
                line: 1,
                start_char: 4,
                length: 2,
                token_type: 0,
                token_modifiers: 0,
            },
        ];
        let encoded = encode_relative(&tokens);
        assert_eq!(encoded[0].delta_line, 1);
        assert_eq!(encoded[0].delta_start, 4);
        assert_eq!(encoded[1].delta_line, 2);
        assert_eq!(encoded[1].delta_start, 0);
    }

    #[test]
    fn encode_relative_empty_input_yields_empty() {
        assert!(encode_relative(&[]).is_empty());
    }

    #[test]
    fn encode_relative_folds_mapped_modifier_bits_into_extra_entries() {
        let strong = SemanticToken {
            line: 0,
            start_char: 0,
            length: 9,
            token_type: 22, // tinymist `text`
            token_modifiers: MODIFIER_STRONG,
        };
        let emph = SemanticToken {
            line: 1,
            start_char: 0,
            length: 11,
            token_type: 22,
            token_modifiers: MODIFIER_EMPH,
        };
        // Nested `_*both*_`: tinymist sets both bits; strong wins.
        let both = SemanticToken {
            line: 2,
            start_char: 0,
            length: 4,
            token_type: 22,
            token_modifiers: MODIFIER_STRONG | MODIFIER_EMPH,
        };
        let encoded = encode_relative(&[strong, emph, both]);
        assert_eq!(encoded[0].token_type, STRONG_LEGEND_INDEX);
        assert_eq!(encoded[1].token_type, EMPH_LEGEND_INDEX);
        assert_eq!(
            encoded[2].token_type, STRONG_LEGEND_INDEX,
            "strong takes precedence when both bits are set"
        );
    }

    #[test]
    fn encode_relative_leaves_unmapped_modifiers_and_types_untouched() {
        // tinymist legend: bits 2-5 are math, readonly, static,
        // defaultLibrary; none has a distinct theme vocabulary landing, so
        // only the type-derived style must remain.
        let unmapped_bits = [1 << 2, 1 << 3, 1 << 4, 1 << 5];
        let tokens: Vec<SemanticToken> = unmapped_bits
            .iter()
            .enumerate()
            .map(|(i, &modifiers)| SemanticToken {
                line: i as u32,
                start_char: 0,
                length: 3,
                token_type: 5, // tinymist `function`
                token_modifiers: modifiers,
            })
            .collect();
        let encoded = encode_relative(&tokens);
        assert!(
            encoded
                .iter()
                .all(|token| token.token_type == 5 && token.token_modifiers_bitset == 0)
        );

        // Out-of-range type indexes must not be remapped by a mapped bit:
        // legend drift stays skippable at the editor's decode.
        let drifted = SemanticToken {
            line: 0,
            start_char: 0,
            length: 3,
            token_type: TINYMIST_LEGEND.len() as u32 + 10,
            token_modifiers: MODIFIER_STRONG,
        };
        assert_eq!(
            encode_relative(&[drifted])[0].token_type,
            drifted.token_type
        );
    }

    /// The modifier-derived entries must resolve to the emphasis styles the
    /// shipped themes promise: bold for strong, italic for emph, with no
    /// accidental color or cross-applied glyph property.
    #[test]
    fn modifier_entries_resolve_to_bold_and_italic_on_the_dark_theme() {
        let theme = HighlightTheme::default_dark();

        let strong = theme.style("emphasis.strong").expect("strong entry styled");
        assert_eq!(strong.font_weight, Some(FontWeight::BOLD));
        assert_eq!(strong.font_style, None);
        assert_eq!(strong.color, None);

        let emph = theme.style("emphasis").expect("emph entry styled");
        assert_eq!(emph.font_style, Some(FontStyle::Italic));
        assert_eq!(emph.font_weight, None);
        assert_eq!(emph.color, None);
    }

    #[test]
    fn modifier_entries_resolve_to_bold_and_italic_on_the_light_theme() {
        let theme = HighlightTheme::default_light();

        let strong = theme
            .style("emphasis.strong")
            .expect("light theme styles the strong entry");
        assert_eq!(strong.font_weight, Some(FontWeight::BOLD));
        assert_eq!(strong.font_style, None);
        assert_eq!(strong.color, None);

        let emph = theme
            .style("emphasis")
            .expect("light theme styles the emph entry");
        assert_eq!(emph.font_style, Some(FontStyle::Italic));
        assert_eq!(emph.font_weight, None);
        assert_eq!(emph.color, None);
    }
}
