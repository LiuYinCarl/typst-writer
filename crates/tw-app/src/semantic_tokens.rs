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
//! This module builds the token mapping dynamically from the
//! `SemanticTokenLegend` advertised by the server in its `initialize` result
//! (extracted with `tw_lsp::semantic_tokens_legend`). Each server token type
//! name is mapped by name onto the editor's theme vocabulary so reordering or
//! extending the server's legend never misaligns highlighting. Server token
//! type names outside the mapping table land on an empty-string legend entry
//! (`""`), which `HighlightTheme::style` resolves to no style rather than
//! shifting later token indexes.
//!
//! When the server does not advertise a semantic token legend (or advertises
//! an empty `tokenTypes` list), [`SemanticTokenMap::from_initialize_result`]
//! returns `None` and no semantic token provider is installed on the editor:
//! there is no hard-coded fallback legend, so tree-sitter highlighting remains
//! the sole highlight source.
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
//! folded into the legend at encode time: when the server advertises
//! `strong` or `emph` in `tokenModifiers` (at any bit position), the editor
//! legend appends `emphasis.strong` / `emphasis`, and a known token carrying
//! that modifier's bit is re-indexed to the appended entry. Modifiers without
//! a distinct theme style (`math`, `readonly`, `static`, `defaultLibrary`,
//! etc.) leave the type-derived style untouched. When both bits are set the
//! seam cannot compose bold and italic, so `strong` wins deterministically.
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
use tw_lsp::{SemanticToken, SemanticTokenLegend};

use crate::providers::LspBridge;

/// Map a server-advertised semantic token type name into the editor's
/// `HighlightTheme` vocabulary.
///
/// Names outside this table return `None` and stay unstyled (`""`) rather than
/// misaligning later legend entries.
fn theme_name_for(server_type: &str) -> Option<&'static str> {
    match server_type {
        "comment" => Some("comment"),
        "string" => Some("string"),
        "keyword" => Some("keyword"),
        // Math and code operators (`_`, `^`, `=`, `.`); the dot prefix falls
        // back to the keyword style under the shipped themes.
        "operator" => Some("keyword.operator"),
        "number" => Some("number"),
        "function" => Some("function"),
        // `#`-prefixed rules (`#set`, `#show`, `#let`): styled like attributes.
        "decorator" => Some("attribute"),
        "type" => Some("type"),
        // Module names in field access (`calc` in `calc.max`).
        "namespace" => Some("type"),
        "bool" => Some("boolean"),
        // The shipped themes define no punctuation style; brackets and commas
        // stay default-colored, as with the tree-sitter captures.
        "punct" => Some("punctuation"),
        "escape" => Some("string.escape"),
        "link" => Some("link_uri"),
        // Raw blocks (```...```): styled like literal text spans.
        "raw" => Some("text.literal"),
        "label" => Some("label"),
        // `@label` references: same vocabulary as the labels they point to.
        "ref" => Some("label"),
        // Section headings; the editor theme styles `title`.
        "heading" => Some("title"),
        // List markers (`-`, `+`, `1.`).
        "marker" => Some("punctuation.list_marker"),
        // Definition-list terms: styled like emphasis.
        "term" => Some("emphasis"),
        // Trailing delimiters of math expressions.
        "delim" => Some("punctuation.delimiter"),
        // Math operator names (`sum`) and operator-like identifiers.
        "pol" => Some("keyword.operator"),
        // The syntax palette has no error entry; error tokens stay unstyled.
        "error" => Some("error"),
        // Plain prose and modifier-only math content: intentionally unstyled.
        "text" => Some("text"),
        _ => None,
    }
}

/// Resolve the bitmask for a named modifier from the server's advertised
/// `tokenModifiers` list, or `None` if the server does not advertise it.
fn modifier_bit(modifiers: &[String], name: &str) -> Option<u32> {
    modifiers
        .iter()
        .position(|entry| entry == name)
        .and_then(|index| u32::try_from(index).ok())
        .filter(|&bit| bit < u32::BITS)
        .map(|bit| 1u32 << bit)
}

/// Name-resolved semantic token legend derived from one server's `initialize`
/// capabilities.
#[derive(Debug, Clone)]
pub struct SemanticTokenMap {
    editor_legend: SemanticTokensLegend,
    /// Parallel to the server's `tokenTypes`: `Some(editor_index)` when the
    /// server name mapped into the theme vocabulary, `None` when unknown (its
    /// slot in `editor_legend` is `""`, which always resolves to no style).
    type_map: Vec<Option<u32>>,
    strong_bit: Option<u32>,
    strong_legend_index: Option<u32>,
    emph_bit: Option<u32>,
    emph_legend_index: Option<u32>,
}

impl SemanticTokenMap {
    /// Build a semantic token map directly from a raw `initialize` result.
    ///
    /// Returns `None` when the server did not advertise a usable semantic
    /// token legend; callers should leave the semantic token provider
    /// uninstalled in that case.
    pub fn from_initialize_result(initialize_result: &serde_json::Value) -> Option<Self> {
        let legend = tw_lsp::semantic_tokens_legend(initialize_result)?;
        Self::from_server_legend(&legend)
    }

    /// Build a semantic token map from a parsed server legend.
    ///
    /// Returns `None` when `server_legend.token_types` is empty.
    pub fn from_server_legend(server_legend: &SemanticTokenLegend) -> Option<Self> {
        if server_legend.token_types.is_empty() {
            return None;
        }
        let mut token_types = Vec::with_capacity(server_legend.token_types.len() + 2);
        let mut type_map = Vec::with_capacity(server_legend.token_types.len());
        for server_type in &server_legend.token_types {
            match theme_name_for(server_type) {
                Some(theme_name) => {
                    let editor_index = token_types.len() as u32;
                    token_types.push(SemanticTokenType::new(theme_name));
                    type_map.push(Some(editor_index));
                }
                None => {
                    // Unknown server token types stay unstyled via `""`
                    // (which `HighlightTheme::style` always resolves to None)
                    // without shifting subsequent legend entries.
                    token_types.push(SemanticTokenType::new(""));
                    type_map.push(None);
                }
            }
        }

        // Only modifiers with a real theme vocabulary landing are folded into
        // the legend; bit positions come strictly from the server's advertised
        // `tokenModifiers` order.
        let strong_bit = modifier_bit(&server_legend.token_modifiers, "strong");
        let strong_legend_index = strong_bit.map(|_| {
            let index = token_types.len() as u32;
            token_types.push(SemanticTokenType::new("emphasis.strong"));
            index
        });
        let emph_bit = modifier_bit(&server_legend.token_modifiers, "emph");
        let emph_legend_index = emph_bit.map(|_| {
            let index = token_types.len() as u32;
            token_types.push(SemanticTokenType::new("emphasis"));
            index
        });

        Some(Self {
            editor_legend: SemanticTokensLegend {
                token_types,
                token_modifiers: Vec::new(),
            },
            type_map,
            strong_bit,
            strong_legend_index,
            emph_bit,
            emph_legend_index,
        })
    }

    /// The legend advertised to the editor (`DocumentRangeSemanticTokensProvider::legend`).
    pub fn editor_legend(&self) -> &SemanticTokensLegend {
        &self.editor_legend
    }

    /// Resolve the editor legend index for one decoded server token.
    ///
    /// Returns `None` when `token.token_type` is outside the server's
    /// advertised `tokenTypes` table. Unknown in-range server types resolve to
    /// their unstyled (`""`) slot and are never hijacked by modifier bits.
    pub fn legend_index_for(&self, token: &SemanticToken) -> Option<u32> {
        let &mapped = self.type_map.get(token.token_type as usize)?;
        let Some(base_index) = mapped else {
            return Some(token.token_type);
        };
        // Both bits set: `strong` wins; the seam resolves one name per token
        // and cannot compose bold with italic.
        if self
            .strong_bit
            .is_some_and(|bit| token.token_modifiers & bit != 0)
        {
            return self.strong_legend_index;
        }
        if self
            .emph_bit
            .is_some_and(|bit| token.token_modifiers & bit != 0)
        {
            return self.emph_legend_index;
        }
        Some(base_index)
    }

    /// Re-encode decoded absolute server tokens into the editor's delta form.
    ///
    /// The server protocol guarantees tokens arrive sorted by position; the
    /// input is sorted defensively anyway because a delta encoding of unsorted
    /// positions would produce bogus tokens (negative deltas clamp to zero).
    /// Mapped modifier bits are folded into the token type index here
    /// ([`Self::legend_index_for`]); the editor's decoder ignores modifiers, so
    /// the outgoing bitset is always zero. Tokens whose server type index is
    /// outside the advertised legend are skipped; the delta cursor only
    /// advances for tokens that are actually emitted. `delta_start` is
    /// relative to the previous emitted token's start (`delta_line == 0`),
    /// or the token's absolute start column on a new line, per the LSP
    /// semantic-token encoding.
    pub fn encode_relative(&self, tokens: &[SemanticToken]) -> Vec<LspSemanticToken> {
        let mut sorted = tokens.to_vec();
        sorted.sort_by_key(|token| (token.line, token.start_char));
        let mut line: u32 = 0;
        let mut character: u32 = 0;
        sorted
            .iter()
            .filter_map(|token| {
                // Validate before touching the cursor: a skipped token was
                // never emitted, so it must not become the base for the next
                // token's deltas.
                let token_type = self.legend_index_for(token)?;
                let delta_line = token.line.saturating_sub(line);
                let delta_start = if delta_line > 0 {
                    token.start_char
                } else {
                    token.start_char.saturating_sub(character)
                };
                line = token.line;
                character = token.start_char;
                Some(LspSemanticToken {
                    delta_line,
                    delta_start,
                    length: token.length,
                    token_type,
                    token_modifiers_bitset: 0,
                })
            })
            .collect()
    }
}

impl DocumentRangeSemanticTokensProvider for LspBridge {
    fn legend(&self) -> SemanticTokensLegend {
        match self.semantic_tokens.as_deref() {
            Some(map) => map.editor_legend().clone(),
            None => SemanticTokensLegend {
                token_types: Vec::new(),
                token_modifiers: Vec::new(),
            },
        }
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
        let map = self.semantic_tokens.clone();
        cx.background_spawn(async move {
            let Some(map) = map else {
                return Ok(SemanticTokens::default());
            };
            match client.semantic_tokens_full(&uri) {
                // Nothing to apply (server declined, delta-shaped result, or
                // no tokens): an empty token set clears the semantic layer
                // and leaves tree-sitter highlighting as the only source.
                Ok(None) => Ok(SemanticTokens::default()),
                Ok(Some(tokens)) => Ok(SemanticTokens {
                    result_id: None,
                    data: map.encode_relative(&tokens),
                }),
                Err(error) => Err(anyhow::anyhow!("semantic tokens request failed: {error}")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{FontStyle, FontWeight};
    use gpui_component::highlighter::HighlightTheme;
    use serde_json::json;

    /// The 23 semantic token type names tinymist advertises (listed here purely
    /// as a test fixture of known names; mapping does not depend on order).
    const KNOWN_SERVER_TYPES: [&str; 23] = [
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
        "punct",
        "escape",
        "link",
        "raw",
        "label",
        "ref",
        "heading",
        "marker",
        "term",
        "delim",
        "pol",
        "error",
        "text",
    ];

    /// Server token types whose mapped names resolve under the shipped default
    /// themes. The complement (`punct`, `label`, `ref`, `marker`, `delim`,
    /// `error`, `text`) intentionally stays unstyled there, matching how the
    /// tree-sitter path treats the same vocabulary.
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

    fn standard_server_legend() -> SemanticTokenLegend {
        SemanticTokenLegend {
            token_types: KNOWN_SERVER_TYPES
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            token_modifiers: [
                "strong",
                "emph",
                "math",
                "readonly",
                "static",
                "defaultLibrary",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        }
    }

    /// Each mapped server name must land on its documented theme vocabulary
    /// name, regardless of where the server places it in its legend.
    #[test]
    fn maps_known_server_names_to_theme_vocabulary() {
        let expected = [
            ("comment", "comment"),
            ("string", "string"),
            ("keyword", "keyword"),
            ("operator", "keyword.operator"),
            ("number", "number"),
            ("function", "function"),
            ("decorator", "attribute"),
            ("type", "type"),
            ("namespace", "type"),
            ("bool", "boolean"),
            ("punct", "punctuation"),
            ("escape", "string.escape"),
            ("link", "link_uri"),
            ("raw", "text.literal"),
            ("label", "label"),
            ("ref", "label"),
            ("heading", "title"),
            ("marker", "punctuation.list_marker"),
            ("term", "emphasis"),
            ("delim", "punctuation.delimiter"),
            ("pol", "keyword.operator"),
            ("error", "error"),
            ("text", "text"),
        ];
        let map = SemanticTokenMap::from_server_legend(&standard_server_legend())
            .expect("non-empty legend");
        for (server_name, theme_name) in expected {
            let server_idx = KNOWN_SERVER_TYPES
                .iter()
                .position(|name| *name == server_name)
                .unwrap();
            let editor_idx = map
                .legend_index_for(&SemanticToken {
                    line: 0,
                    start_char: 0,
                    length: 1,
                    token_type: server_idx as u32,
                    token_modifiers: 0,
                })
                .unwrap_or_else(|| panic!("missing mapping for {server_name}"));
            assert_eq!(
                map.editor_legend().token_types[editor_idx as usize].as_str(),
                theme_name,
                "{server_name} must resolve to {theme_name}"
            );
        }
    }

    /// Each mapping entry must behave as documented: the styled subset has to
    /// resolve under the shipped default theme (a theme rename would silently
    /// drop those tokens at paint time), and the rest must stay unstyled.
    #[test]
    fn every_legend_entry_maps_as_documented() {
        let theme = HighlightTheme::default_dark();
        // Deliberately reverse the server legend to confirm resolution does
        // not depend on tinymist's index ordering.
        let reversed = SemanticTokenLegend {
            token_types: KNOWN_SERVER_TYPES
                .iter()
                .rev()
                .map(|name| (*name).to_owned())
                .collect(),
            token_modifiers: vec!["emph".to_owned(), "strong".to_owned()],
        };
        let map = SemanticTokenMap::from_server_legend(&reversed).expect("non-empty legend");
        for (server_idx, server_name) in reversed.token_types.iter().enumerate() {
            let editor_idx = map
                .legend_index_for(&SemanticToken {
                    line: 0,
                    start_char: 0,
                    length: 1,
                    token_type: server_idx as u32,
                    token_modifiers: 0,
                })
                .expect("in-range server token");
            let theme_name = map.editor_legend().token_types[editor_idx as usize].as_str();
            let style = theme.style(theme_name);
            if DEFAULT_STYLED_ENTRIES.contains(&server_name.as_str()) {
                assert!(
                    style.is_some(),
                    "theme has no style for {theme_name} (server {server_name}); \
                     the mapping says it must paint under the shipped themes"
                );
            } else {
                assert!(
                    style.is_none(),
                    "{theme_name} unexpectedly resolved under the default theme; \
                     move {server_name} into DEFAULT_STYLED_ENTRIES"
                );
            }
        }
    }

    /// The styled subset also has to survive a theme switch: assert the same
    /// resolution on the light theme so dark-only palette changes surface here.
    #[test]
    fn styled_entries_resolve_under_the_light_theme_too() {
        let theme = HighlightTheme::default_light();
        let reversed = SemanticTokenLegend {
            token_types: KNOWN_SERVER_TYPES
                .iter()
                .rev()
                .map(|name| (*name).to_owned())
                .collect(),
            token_modifiers: vec![],
        };
        let map = SemanticTokenMap::from_server_legend(&reversed).expect("non-empty legend");
        for (server_idx, server_name) in reversed.token_types.iter().enumerate() {
            if DEFAULT_STYLED_ENTRIES.contains(&server_name.as_str()) {
                let editor_idx = map
                    .legend_index_for(&SemanticToken {
                        line: 0,
                        start_char: 0,
                        length: 1,
                        token_type: server_idx as u32,
                        token_modifiers: 0,
                    })
                    .expect("in-range server token");
                let theme_name = map.editor_legend().token_types[editor_idx as usize].as_str();
                assert!(
                    theme.style(theme_name).is_some(),
                    "light theme has no style for {theme_name} (server {server_name})"
                );
            }
        }
    }

    /// Core invariant: shuffling both `tokenTypes` and `tokenModifiers` (and
    /// injecting unknown future token types) must resolve every token to the
    /// exact same `HighlightStyle`, leave unknown names unstyled without
    /// shifting later entries, and resolve `strong` / `emph` from their
    /// advertised bit positions rather than assuming `1 << 0` / `1 << 1`.
    #[test]
    fn shuffled_server_legend_maps_by_name_and_modifier_position() {
        let theme = HighlightTheme::default_dark();

        let init_a = json!({
            "capabilities": {
                "semanticTokensProvider": {
                    "legend": {
                        "tokenTypes": [
                            "comment", "keyword", "heading", "decorator", "text"
                        ],
                        "tokenModifiers": ["strong", "emph", "math"]
                    }
                }
            }
        });
        let init_b = json!({
            "capabilities": {
                "semanticTokensProvider": {
                    "legend": {
                        "tokenTypes": [
                            "future_token", "text", "decorator", "unknown_two", "heading", "keyword", "comment"
                        ],
                        "tokenModifiers": ["math", "emph", "readonly", "strong"]
                    }
                }
            }
        });

        let map_a = SemanticTokenMap::from_initialize_result(&init_a).expect("legend A");
        let map_b = SemanticTokenMap::from_initialize_result(&init_b).expect("legend B");

        // Same logical tokens encoded under each server's advertised indices
        // and modifier bit positions.
        let tokens_a = [
            SemanticToken {
                line: 0,
                start_char: 0,
                length: 4,
                token_type: 2, // heading
                token_modifiers: 0,
            },
            SemanticToken {
                line: 0,
                start_char: 5,
                length: 3,
                token_type: 3,           // decorator
                token_modifiers: 1 << 2, // math (unmapped)
            },
            SemanticToken {
                line: 1,
                start_char: 0,
                length: 5,
                token_type: 4, // text + strong (1 << 0)
                token_modifiers: 1 << 0,
            },
            SemanticToken {
                line: 1,
                start_char: 6,
                length: 5,
                token_type: 4, // text + emph (1 << 1)
                token_modifiers: 1 << 1,
            },
            SemanticToken {
                line: 2,
                start_char: 0,
                length: 4,
                token_type: 1, // keyword + strong + emph (strong wins)
                token_modifiers: (1 << 0) | (1 << 1),
            },
        ];
        let tokens_b = [
            SemanticToken {
                line: 0,
                start_char: 0,
                length: 4,
                token_type: 4, // heading
                token_modifiers: 0,
            },
            SemanticToken {
                line: 0,
                start_char: 5,
                length: 3,
                token_type: 2,           // decorator
                token_modifiers: 1 << 0, // math (unmapped, now bit 0!)
            },
            SemanticToken {
                line: 1,
                start_char: 0,
                length: 5,
                token_type: 1, // text + strong (now bit 3!)
                token_modifiers: 1 << 3,
            },
            SemanticToken {
                line: 1,
                start_char: 6,
                length: 5,
                token_type: 1, // text + emph (now bit 1!)
                token_modifiers: 1 << 1,
            },
            SemanticToken {
                line: 2,
                start_char: 0,
                length: 4,
                token_type: 5, // keyword + strong + emph (strong wins)
                token_modifiers: (1 << 3) | (1 << 1),
            },
        ];

        let enc_a = map_a.encode_relative(&tokens_a);
        let enc_b = map_b.encode_relative(&tokens_b);
        assert_eq!(enc_a.len(), tokens_a.len());
        assert_eq!(enc_b.len(), tokens_b.len());

        for (tok_a, tok_b) in enc_a.iter().zip(&enc_b) {
            let name_a = map_a.editor_legend().token_types[tok_a.token_type as usize].as_str();
            let name_b = map_b.editor_legend().token_types[tok_b.token_type as usize].as_str();
            assert_eq!(
                theme.style(name_a),
                theme.style(name_b),
                "shuffled legend changed resolved style ({name_a} vs {name_b})"
            );
        }
        assert_eq!(
            map_b.editor_legend().token_types[enc_b[0].token_type as usize].as_str(),
            "title"
        );
        assert_eq!(
            map_b.editor_legend().token_types[enc_b[1].token_type as usize].as_str(),
            "attribute"
        );
        assert_eq!(
            map_b.editor_legend().token_types[enc_b[2].token_type as usize].as_str(),
            "emphasis.strong"
        );
        assert_eq!(
            map_b.editor_legend().token_types[enc_b[3].token_type as usize].as_str(),
            "emphasis"
        );
        assert_eq!(
            map_b.editor_legend().token_types[enc_b[4].token_type as usize].as_str(),
            "emphasis.strong"
        );

        // Unknown server token types land on the unstyled empty-string slot
        // rather than shifting later entries, and are not hijacked by `strong`.
        let unknown = SemanticToken {
            line: 0,
            start_char: 0,
            length: 3,
            token_type: 0,           // future_token
            token_modifiers: 1 << 3, // strong bit set
        };
        let encoded_unknown = map_b.encode_relative(&[unknown]);
        assert_eq!(encoded_unknown.len(), 1);
        let unknown_name =
            map_b.editor_legend().token_types[encoded_unknown[0].token_type as usize].as_str();
        assert_eq!(unknown_name, "");
        assert!(theme.style(unknown_name).is_none());
    }

    #[test]
    fn missing_or_empty_server_legend_returns_none() {
        assert!(SemanticTokenMap::from_initialize_result(&json!({})).is_none());
        assert!(SemanticTokenMap::from_initialize_result(&json!(null)).is_none());
        let empty = json!({
            "capabilities": {
                "semanticTokensProvider": {
                    "legend": { "tokenTypes": [], "tokenModifiers": ["strong"] }
                }
            }
        });
        assert!(SemanticTokenMap::from_initialize_result(&empty).is_none());
        let direct_empty = SemanticTokenLegend {
            token_types: Vec::new(),
            token_modifiers: vec!["strong".to_owned()],
        };
        assert!(SemanticTokenMap::from_server_legend(&direct_empty).is_none());
    }

    #[test]
    fn encode_relative_passes_single_tokens_through() {
        let map = SemanticTokenMap::from_server_legend(&standard_server_legend()).unwrap();
        let tokens = [SemanticToken {
            line: 0,
            start_char: 2,
            length: 7,
            token_type: 2, // keyword
            token_modifiers: 0,
        }];
        assert_eq!(
            map.encode_relative(&tokens),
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
        let map = SemanticTokenMap::from_server_legend(&standard_server_legend()).unwrap();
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
        let encoded = map.encode_relative(&tokens);
        assert_eq!(encoded[1].delta_line, 2);
        assert_eq!(encoded[1].delta_start, 4, "character resets on a new line");
        assert_eq!(encoded[2].delta_line, 0, "same line keeps the line cursor");
        assert_eq!(
            encoded[2].delta_start, 6,
            "same line deltas are relative to the previous emitted token's start"
        );
    }

    #[test]
    fn encode_relative_sorts_unsorted_input() {
        let map = SemanticTokenMap::from_server_legend(&standard_server_legend()).unwrap();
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
        let encoded = map.encode_relative(&tokens);
        assert_eq!(encoded[0].delta_line, 1);
        assert_eq!(encoded[0].delta_start, 4);
        assert_eq!(encoded[1].delta_line, 2);
        assert_eq!(encoded[1].delta_start, 0);
    }

    #[test]
    fn encode_relative_empty_input_yields_empty() {
        let map = SemanticTokenMap::from_server_legend(&standard_server_legend()).unwrap();
        assert!(map.encode_relative(&[]).is_empty());
    }

    #[test]
    fn encode_relative_folds_mapped_modifier_bits_into_extra_entries() {
        // Advertise modifiers in a non-default order (`strong` at bit 4,
        // `emph` at bit 1) to confirm bit positions come from the server legend.
        let legend = SemanticTokenLegend {
            token_types: vec!["text".to_owned()],
            token_modifiers: ["math", "emph", "readonly", "static", "strong"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        };
        let map = SemanticTokenMap::from_server_legend(&legend).unwrap();
        let strong_bit = 1 << 4;
        let emph_bit = 1 << 1;

        let strong = SemanticToken {
            line: 0,
            start_char: 0,
            length: 9,
            token_type: 0,
            token_modifiers: strong_bit,
        };
        let emph = SemanticToken {
            line: 1,
            start_char: 0,
            length: 11,
            token_type: 0,
            token_modifiers: emph_bit,
        };
        // Nested `_*both*_`: server sets both bits; strong wins.
        let both = SemanticToken {
            line: 2,
            start_char: 0,
            length: 4,
            token_type: 0,
            token_modifiers: strong_bit | emph_bit,
        };
        let encoded = map.encode_relative(&[strong, emph, both]);
        assert_eq!(
            map.editor_legend().token_types[encoded[0].token_type as usize].as_str(),
            "emphasis.strong"
        );
        assert_eq!(
            map.editor_legend().token_types[encoded[1].token_type as usize].as_str(),
            "emphasis"
        );
        assert_eq!(
            map.editor_legend().token_types[encoded[2].token_type as usize].as_str(),
            "emphasis.strong",
            "strong takes precedence when both bits are set"
        );
    }

    #[test]
    fn encode_relative_leaves_unmapped_modifiers_and_out_of_range_types_safe() {
        let legend = SemanticTokenLegend {
            token_types: vec!["future_type".to_owned(), "function".to_owned()],
            token_modifiers: [
                "strong",
                "emph",
                "math",
                "readonly",
                "static",
                "defaultLibrary",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        };
        let map = SemanticTokenMap::from_server_legend(&legend).unwrap();

        // Unmapped modifier bits leave `function` untouched.
        let unmapped_bits = [1 << 2, 1 << 3, 1 << 4, 1 << 5];
        let tokens: Vec<SemanticToken> = unmapped_bits
            .iter()
            .enumerate()
            .map(|(i, &modifiers)| SemanticToken {
                line: i as u32,
                start_char: 0,
                length: 3,
                token_type: 1, // function
                token_modifiers: modifiers,
            })
            .collect();
        let encoded = map.encode_relative(&tokens);
        assert!(encoded.iter().all(|token| {
            map.editor_legend().token_types[token.token_type as usize].as_str() == "function"
                && token.token_modifiers_bitset == 0
        }));

        // Unknown server type stays unstyled even with `strong` set.
        let unknown = SemanticToken {
            line: 0,
            start_char: 0,
            length: 3,
            token_type: 0, // future_type
            token_modifiers: 1 << 0,
        };
        let encoded_unknown = map.encode_relative(&[unknown]);
        assert_eq!(
            map.editor_legend().token_types[encoded_unknown[0].token_type as usize].as_str(),
            ""
        );

        // Out-of-range type indexes are skipped. The cursor stays at the last
        // emitted token (here the initial origin), not at the skipped start.
        let drifted = SemanticToken {
            line: 0,
            start_char: 1,
            length: 2,
            token_type: 99,
            token_modifiers: 1 << 0,
        };
        let valid = SemanticToken {
            line: 0,
            start_char: 5,
            length: 4,
            token_type: 1,
            token_modifiers: 0,
        };
        let encoded_mixed = map.encode_relative(&[drifted, valid]);
        assert_eq!(encoded_mixed.len(), 1);
        assert_eq!(encoded_mixed[0].delta_line, 0);
        assert_eq!(
            encoded_mixed[0].delta_start, 5,
            "delta is relative to the previous emitted token, not the skipped one"
        );
        assert_eq!(
            map.editor_legend().token_types[encoded_mixed[0].token_type as usize].as_str(),
            "function"
        );
    }

    #[test]
    fn encode_relative_only_advances_for_emitted_tokens_across_same_and_new_lines() {
        let map = SemanticTokenMap::from_server_legend(&standard_server_legend()).unwrap();
        let token = |line: u32, start_char: u32, token_type: u32| SemanticToken {
            line,
            start_char,
            length: 2,
            token_type,
            token_modifiers: 0,
        };
        let tokens = [
            token(0, 2, 2),  // keyword, emitted; cursor 0:2
            token(0, 4, 99), // unknown type, skipped
            token(0, 7, 1),  // function, emitted: 7 - 2 = 5 on the same line
            token(1, 3, 0),  // text, emitted: new line, absolute column 3
            token(2, 6, 99), // unknown type, skipped on a new line
            token(3, 2, 1),  // function, emitted: delta line 2 (3 - 1), column 2
            token(3, 8, 0),  // text, emitted: same line 8 - 2 = 6
        ];
        let encoded = map.encode_relative(&tokens);
        let deltas: Vec<(u32, u32)> = encoded
            .iter()
            .map(|token| (token.delta_line, token.delta_start))
            .collect();
        assert_eq!(
            deltas,
            vec![(0, 2), (0, 5), (1, 3), (2, 2), (0, 6)],
            "deltas are computed only from emitted tokens and span line changes"
        );
    }

    #[test]
    fn server_without_strong_or_emph_modifiers_omits_extra_entries() {
        let legend = SemanticTokenLegend {
            token_types: vec!["keyword".to_owned(), "text".to_owned()],
            token_modifiers: vec!["math".to_owned(), "readonly".to_owned()],
        };
        let map = SemanticTokenMap::from_server_legend(&legend).unwrap();
        let names: Vec<&str> = map
            .editor_legend()
            .token_types
            .iter()
            .map(|t| t.as_str())
            .collect();
        assert_eq!(names, vec!["keyword", "text"]);
    }

    /// The modifier-derived entries must resolve to the emphasis styles the
    /// shipped themes promise: bold for strong, italic for emph, with no
    /// accidental color or cross-applied glyph property.
    #[test]
    fn modifier_entries_resolve_to_bold_and_italic_on_the_dark_theme() {
        let theme = HighlightTheme::default_dark();
        let map = SemanticTokenMap::from_server_legend(&SemanticTokenLegend {
            token_types: vec!["text".to_owned()],
            token_modifiers: vec!["math".to_owned(), "emph".to_owned(), "strong".to_owned()],
        })
        .unwrap();

        let strong = theme.style("emphasis.strong").expect("strong entry styled");
        assert_eq!(strong.font_weight, Some(FontWeight::BOLD));
        assert_eq!(strong.font_style, None);
        assert_eq!(strong.color, None);

        let emph = theme.style("emphasis").expect("emph entry styled");
        assert_eq!(emph.font_style, Some(FontStyle::Italic));
        assert_eq!(emph.font_weight, None);
        assert_eq!(emph.color, None);

        let strong_encoded = map.encode_relative(&[SemanticToken {
            line: 0,
            start_char: 0,
            length: 4,
            token_type: 0,
            token_modifiers: 1 << 2,
        }]);
        assert_eq!(
            map.editor_legend().token_types[strong_encoded[0].token_type as usize].as_str(),
            "emphasis.strong"
        );
        let emph_encoded = map.encode_relative(&[SemanticToken {
            line: 0,
            start_char: 0,
            length: 4,
            token_type: 0,
            token_modifiers: 1 << 1,
        }]);
        assert_eq!(
            map.editor_legend().token_types[emph_encoded[0].token_type as usize].as_str(),
            "emphasis"
        );
    }

    #[test]
    fn modifier_entries_resolve_to_bold_and_italic_on_the_light_theme() {
        let theme = HighlightTheme::default_light();
        let _map = SemanticTokenMap::from_server_legend(&SemanticTokenLegend {
            token_types: vec!["text".to_owned()],
            token_modifiers: vec!["emph".to_owned(), "strong".to_owned()],
        })
        .unwrap();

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
