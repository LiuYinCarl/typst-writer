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

/// The legend advertised to the editor: the theme vocabulary names in
/// tinymist's token type order.
///
/// Token modifiers are omitted: the editor's semantic token layer currently
/// ignores modifiers, so tinymist's `math`/`strong`/`emph` bits cannot
/// influence styling through this seam.
pub fn tinymist_legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: TINYMIST_LEGEND
            .iter()
            .map(|&(_, theme_name)| SemanticTokenType::new(theme_name))
            .collect(),
        token_modifiers: vec![],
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
                token_type: token.token_type,
                token_modifiers_bitset: 0,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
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
    /// position i carries the theme name for tinymist token type i.
    #[test]
    fn legend_covers_the_full_tinymist_table_in_order() {
        let legend = tinymist_legend();
        assert_eq!(legend.token_types.len(), TINYMIST_LEGEND.len());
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
            },
            SemanticToken {
                line: 2,
                start_char: 4,
                length: 5,
                token_type: 1,
            },
            SemanticToken {
                line: 2,
                start_char: 10,
                length: 3,
                token_type: 0,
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
            },
            SemanticToken {
                line: 1,
                start_char: 4,
                length: 2,
                token_type: 0,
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
}
