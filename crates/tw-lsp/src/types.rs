//! Minimal typed LSP structures exchanged with tinymist.
//!
//! These are intentionally small: tw-app does all position conversion
//! (UTF-16 code units vs. editor byte offsets) through tw-text; this crate
//! only transports the typed data.

use serde::{Deserialize, Serialize};

/// A position inside a text document, in UTF-16 code units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspPosition {
    /// Zero-based line.
    pub line: u32,
    /// Zero-based offset within the line, counted in UTF-16 code units.
    pub character: u32,
}

/// A half-open range inside a text document, in UTF-16 positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspRange {
    /// Inclusive start of the range.
    pub start: LspPosition,
    /// Exclusive end of the range.
    pub end: LspPosition,
}

/// A `textDocument/publishDiagnostics` diagnostic, in the subset tw-app needs.
///
/// Unknown server fields are ignored on deserialization; `code` keeps the raw
/// JSON value because LSP allows both numbers and strings there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LspDiagnostic {
    /// Range the diagnostic applies to.
    pub range: LspRange,
    /// 1 = error, 2 = warning, 3 = information, 4 = hint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<u8>,
    /// Diagnostic code; LSP allows a number or a string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<serde_json::Value>,
    /// Human-readable message.
    #[serde(default)]
    pub message: String,
    /// Identifies the producer, e.g. `tinymist`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// A single replacement produced by `textDocument/formatting`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspTextEdit {
    /// Range of text to replace.
    pub range: LspRange,
    /// Replacement text; an empty string deletes the range.
    pub new_text: String,
}

/// One decoded semantic token with absolute document positions.
///
/// The wire form is delta-encoded quintuples
/// `[deltaLine, deltaStartChar, length, tokenType, tokenModifiers]`; this is
/// the decoded counterpart where `line`/`start_char` are absolute.
/// `token_type` indexes the server's
/// `capabilities.semanticTokensProvider.legend.tokenTypes` array, which
/// [`semantic_token_legend`] extracts from an `initialize` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticToken {
    /// Zero-based line of the token start.
    pub line: u32,
    /// Zero-based offset of the token start within its line, in UTF-16 code
    /// units (LSP positions are UTF-16 throughout tw-lsp).
    pub start_char: u32,
    /// Token length in UTF-16 code units.
    pub length: u32,
    /// Index into the server legend's `tokenTypes` array.
    pub token_type: u32,
    /// Modifier bitmask: bit i is set when the token carries the modifier
    /// named at index i of the server legend's `tokenModifiers` array
    /// (tinymist 0.15: `strong, emph, math, readonly, static,
    /// defaultLibrary`). Bit meaning is server-defined; this crate only
    /// decodes and carries the bits, it never interprets them.
    pub token_modifiers: u32,
}

/// Number of integers per token in the LSP semantic token wire encoding.
const SEMANTIC_TOKEN_STRIDE: usize = 5;

/// Decode the LSP delta encoding of semantic tokens into absolute positions.
///
/// `data` is the flat `result.data` integer array. Each quintuple advances a
/// running (line, character) cursor: a positive `deltaLine` moves to a new
/// line and resets the character to `deltaStartChar`; a zero `deltaLine` adds
/// `deltaStartChar` to the current line's cursor (the "wrap back to an
/// earlier column" case). The input is consumed 5 integers at a time; a
/// trailing remainder shorter than a quintuple is ignored, and the cursor
/// uses saturating arithmetic, so malformed server output degrades to fewer
/// tokens instead of failing the request.
pub fn decode_semantic_tokens(data: &[u32]) -> Vec<SemanticToken> {
    let mut out = Vec::with_capacity(data.len() / SEMANTIC_TOKEN_STRIDE);
    let mut line: u32 = 0;
    let mut character: u32 = 0;
    for chunk in data.as_chunks::<SEMANTIC_TOKEN_STRIDE>().0 {
        let delta_line = chunk[0];
        let delta_start = chunk[1];
        if delta_line > 0 {
            line = line.saturating_add(delta_line);
            character = delta_start;
        } else {
            character = character.saturating_add(delta_start);
        }
        out.push(SemanticToken {
            line,
            start_char: character,
            length: chunk[2],
            token_type: chunk[3],
            token_modifiers: chunk[4],
        });
    }
    out
}

/// Parse a `textDocument/semanticTokens/full` result.
///
/// `null` (capability declined or empty document), a delta-shaped result
/// (`{"edits": ...}`, which cannot be reconstructed without the previous
/// result), and unrecognized shapes all yield `None`; the caller falls back
/// to the built-in tree-sitter highlighting. The supported shape is the
/// standard `{"resultId": ..., "data": [...]}` object; `data` is decoded with
/// [`decode_semantic_tokens`].
pub fn semantic_tokens_from_result(result: &serde_json::Value) -> Option<Vec<SemanticToken>> {
    let object = result.as_object()?;
    let data = object.get("data")?.as_array()?;
    let mut flat = Vec::with_capacity(data.len());
    for value in data {
        let number = value.as_u64().and_then(|v| u32::try_from(v).ok())?;
        flat.push(number);
    }
    Some(decode_semantic_tokens(&flat))
}

/// Semantic token legend advertised by the server in its `initialize` result.
///
/// `token_types[i]` names the token type encoded as integer `i`, and
/// `token_modifiers[j]` names bit `1 << j` in each token's modifier bitmask.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SemanticTokenLegend {
    /// Token type names in server index order.
    pub token_types: Vec<String>,
    /// Token modifier names in server bit-position order.
    pub token_modifiers: Vec<String>,
}

/// Extract the full semantic token legend (`tokenTypes` and `tokenModifiers`)
/// from an `initialize` result.
///
/// Reads `result.capabilities.semanticTokensProvider.legend`. Returns `None`
/// when the server does not advertise semantic tokens, advertises an empty
/// `tokenTypes` list, or sends a non-string entry in `tokenTypes` (silently
/// dropping a malformed entry would shift every subsequent token type index).
/// Missing or malformed `tokenModifiers` degrades to an empty list without
/// discarding valid token types.
pub fn semantic_tokens_legend(
    initialize_result: &serde_json::Value,
) -> Option<SemanticTokenLegend> {
    let legend = initialize_result
        .get("capabilities")?
        .get("semanticTokensProvider")?
        .get("legend")?;
    let raw_types = legend.get("tokenTypes")?.as_array()?;
    if raw_types.is_empty() {
        return None;
    }
    let mut token_types = Vec::with_capacity(raw_types.len());
    for value in raw_types {
        token_types.push(value.as_str()?.to_owned());
    }
    let token_modifiers = legend
        .get("tokenModifiers")
        .and_then(|value| value.as_array())
        .and_then(|entries| {
            entries
                .iter()
                .map(|value| value.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        })
        .unwrap_or_default();
    Some(SemanticTokenLegend {
        token_types,
        token_modifiers,
    })
}

/// Extract the semantic token type legend from an `initialize` result.
///
/// Reads `result.capabilities.semanticTokensProvider.legend.tokenTypes` via
/// [`semantic_tokens_legend`]. Returns an empty vec when the server does not
/// advertise a valid semantic token legend.
pub fn semantic_token_legend(initialize_result: &serde_json::Value) -> Vec<String> {
    semantic_tokens_legend(initialize_result)
        .map(|legend| legend.token_types)
        .unwrap_or_default()
}

/// Encode set for path segments of `file://` URIs: RFC 3986 controls plus the
/// characters that are illegal or ambiguous inside a URI path.
const PATH_ENCODE_SET: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}')
    .add(b'%');

/// Convert an absolute filesystem path into a `file://` URI.
///
/// Non-ASCII and reserved characters are percent-encoded, so
/// `/tmp/my notes/文档.typ` becomes `file:///tmp/my%20notes/%E6%96%87%E6%A1%A3.typ`.
pub fn file_uri_from_path(path: &str) -> String {
    let encoded = percent_encoding::utf8_percent_encode(path, PATH_ENCODE_SET);
    if path.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_edit_serializes_with_camel_case_new_text() {
        let edit = LspTextEdit {
            range: LspRange {
                start: LspPosition {
                    line: 0,
                    character: 0,
                },
                end: LspPosition {
                    line: 0,
                    character: 3,
                },
            },
            new_text: "abc".to_owned(),
        };
        let value = serde_json::to_value(&edit).unwrap();
        assert_eq!(value["newText"], "abc");
        assert!(value.get("new_text").is_none());
        let back: LspTextEdit = serde_json::from_value(value).unwrap();
        assert_eq!(back, edit);
    }

    #[test]
    fn diagnostic_deserializes_known_fields_and_ignores_unknown_ones() {
        let raw = json!({
            "range": { "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 7 } },
            "severity": 2,
            "code": "unresolved-import",
            "message": "unknown import",
            "source": "tinymist",
            "tags": [1],
            "relatedInformation": []
        });
        let diagnostic: LspDiagnostic = serde_json::from_value(raw).unwrap();
        assert_eq!(
            diagnostic.range.start,
            LspPosition {
                line: 1,
                character: 2
            }
        );
        assert_eq!(diagnostic.severity, Some(2));
        assert_eq!(diagnostic.code, Some(json!("unresolved-import")));
        assert_eq!(diagnostic.source.as_deref(), Some("tinymist"));
        // Round-trip only keeps the fields tw-lsp models.
        let serialized = serde_json::to_value(&diagnostic).unwrap();
        assert!(serialized.get("tags").is_none());
    }

    #[test]
    fn diagnostic_deserializes_numeric_code_and_minimal_payload() {
        let raw = json!({
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
            "code": 42,
            "message": "boom"
        });
        let diagnostic: LspDiagnostic = serde_json::from_value(raw).unwrap();
        assert_eq!(diagnostic.code, Some(json!(42)));
        assert_eq!(diagnostic.severity, None);
        assert_eq!(diagnostic.source, None);
    }

    #[test]
    fn file_uri_encodes_spaces_and_non_ascii() {
        assert_eq!(file_uri_from_path("/plain.typ"), "file:///plain.typ");
        assert_eq!(
            file_uri_from_path("/tmp/a b/文档.typ"),
            "file:///tmp/a%20b/%E6%96%87%E6%A1%A3.typ"
        );
        assert_eq!(
            file_uri_from_path("/weird#name%.typ"),
            "file:///weird%23name%25.typ"
        );
        assert_eq!(
            file_uri_from_path("/tmp/a[b]^|\\c.typ"),
            "file:///tmp/a%5Bb%5D%5E%7C%5Cc.typ"
        );
    }

    #[test]
    fn decode_semantic_tokens_resolves_absolute_positions() {
        // A keyword at (0, 2), a string at (2, 4) after a two-line jump, and
        // a comment that wraps back to column 0 on the same line as the
        // string: covers multi-line deltas, same-line advance, and the
        // delta_line == 0 reset, across multiple token types.
        let data = [
            0, 2, 7, 2, 0, // keyword  (2..9 on line 0)
            2, 4, 5, 1, 0, // string   (4..9 on line 2)
            0, 6, 3, 0, 0, // comment  (10..13 on line 2)
        ];
        assert_eq!(
            decode_semantic_tokens(&data),
            vec![
                SemanticToken {
                    line: 0,
                    start_char: 2,
                    length: 7,
                    token_type: 2,
                    token_modifiers: 0
                },
                SemanticToken {
                    line: 2,
                    start_char: 4,
                    length: 5,
                    token_type: 1,
                    token_modifiers: 0
                },
                SemanticToken {
                    line: 2,
                    start_char: 10,
                    length: 3,
                    token_type: 0,
                    token_modifiers: 0
                },
            ]
        );
    }

    #[test]
    fn decode_semantic_tokens_preserves_the_modifier_bitmask() {
        // tinymist 0.15 legend order: bit 0 strong, bit 1 emph, bit 2 math,
        // bit 3 readonly, bit 4 static, bit 5 defaultLibrary. The first
        // token carries strong+emph (nested emphasis), the second only the
        // high defaultLibrary bit, the third none.
        let data = [
            0, 0, 4, 21, 3, // strong + emph
            0, 6, 5, 6, 32, // defaultLibrary alone
            1, 0, 2, 12, 0, // no modifiers
        ];
        let decoded = decode_semantic_tokens(&data);
        assert_eq!(decoded[0].token_modifiers, 0b000011);
        assert_eq!(decoded[1].token_modifiers, 1 << 5);
        assert_eq!(decoded[2].token_modifiers, 0);
    }

    #[test]
    fn decode_semantic_tokens_carries_a_full_bitmask() {
        // Every bit set must survive untouched; the modifier field is
        // opaque pass-through, so even bits past tinymist's current legend
        // (a forward-compatible server) round-trip verbatim.
        let data = [0, 0, 1, 0, u32::MAX];
        assert_eq!(decode_semantic_tokens(&data)[0].token_modifiers, u32::MAX);
    }

    #[test]
    fn decode_semantic_tokens_empty_data_yields_empty() {
        assert!(decode_semantic_tokens(&[]).is_empty());
    }

    #[test]
    fn decode_semantic_tokens_ignores_trailing_remainder() {
        // Four integers: one element short of a full quintuple.
        let decoded = decode_semantic_tokens(&[0, 0, 3, 4]);
        assert!(decoded.is_empty());
        // One full token plus two trailing garbage integers.
        let decoded = decode_semantic_tokens(&[0, 1, 2, 3, 0, 7, 7]);
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].start_char, 1);
    }

    #[test]
    fn decode_semantic_tokens_saturates_on_absurd_deltas() {
        // A hostile server must not overflow the u32 cursor into a panic.
        let decoded = decode_semantic_tokens(&[u32::MAX, u32::MAX, 1, 0, 0, 1, 0, 1, 0, 0]);
        assert_eq!(decoded[0].line, u32::MAX);
        assert_eq!(decoded[0].start_char, u32::MAX);
        assert_eq!(decoded[1].line, u32::MAX);
        assert_eq!(decoded[1].start_char, 0);
    }

    #[test]
    fn semantic_tokens_result_parses_data_shape() {
        let result = serde_json::json!({
            "resultId": "1",
            "data": [0, 0, 1, 16, 0, 1, 0, 3, 2, 0]
        });
        let tokens = semantic_tokens_from_result(&result).expect("data shape");
        assert_eq!(tokens.len(), 2);
        assert_eq!(
            tokens[1],
            SemanticToken {
                line: 1,
                start_char: 0,
                length: 3,
                token_type: 2,
                token_modifiers: 0
            }
        );
    }

    #[test]
    fn semantic_tokens_result_maps_unsupported_shapes_to_none() {
        // null: capability declined or nothing to report.
        assert_eq!(semantic_tokens_from_result(&serde_json::json!(null)), None);
        // Delta response: unreconstructable without the previous result.
        assert_eq!(
            semantic_tokens_from_result(&serde_json::json!({ "edits": [] })),
            None
        );
        // data of the wrong type.
        assert_eq!(
            semantic_tokens_from_result(&serde_json::json!({ "data": "nope" })),
            None
        );
        // Non-numeric entries.
        assert_eq!(
            semantic_tokens_from_result(&serde_json::json!({ "data": [0, 0, -1, 0, 0] })),
            None
        );
        // Garbage.
        assert_eq!(semantic_tokens_from_result(&serde_json::json!(42)), None);
    }

    #[test]
    fn semantic_tokens_result_empty_data_yields_empty_vec() {
        let tokens = semantic_tokens_from_result(&serde_json::json!({ "data": [] }))
            .expect("empty data is a valid result");
        assert!(tokens.is_empty());
    }

    #[test]
    fn semantic_token_legend_reads_the_capability_table() {
        let initialize_result = serde_json::json!({
            "capabilities": {
                "semanticTokensProvider": {
                    "legend": {
                        "tokenTypes": ["comment", "string", "keyword"],
                        "tokenModifiers": ["strong"]
                    },
                    "full": { "delta": true }
                }
            }
        });
        assert_eq!(
            semantic_token_legend(&initialize_result),
            vec![
                "comment".to_owned(),
                "string".to_owned(),
                "keyword".to_owned()
            ]
        );
    }

    #[test]
    fn semantic_token_legend_is_empty_without_the_capability() {
        assert!(semantic_token_legend(&serde_json::json!({})).is_empty());
        assert!(semantic_token_legend(&serde_json::json!(null)).is_empty());
        // A malformed legend with a non-string entry is rejected rather than
        // shifting later indexes.
        let partial = serde_json::json!({
            "capabilities": { "semanticTokensProvider": {
                "legend": { "tokenTypes": ["comment", 42] }
            } }
        });
        assert!(semantic_token_legend(&partial).is_empty());
    }

    #[test]
    fn semantic_tokens_legend_reads_types_and_modifiers() {
        let initialize_result = serde_json::json!({
            "capabilities": {
                "semanticTokensProvider": {
                    "legend": {
                        "tokenTypes": ["heading", "decorator", "keyword"],
                        "tokenModifiers": ["math", "emph", "readonly", "strong"]
                    }
                }
            }
        });
        assert_eq!(
            semantic_tokens_legend(&initialize_result),
            Some(SemanticTokenLegend {
                token_types: vec![
                    "heading".to_owned(),
                    "decorator".to_owned(),
                    "keyword".to_owned(),
                ],
                token_modifiers: vec![
                    "math".to_owned(),
                    "emph".to_owned(),
                    "readonly".to_owned(),
                    "strong".to_owned(),
                ],
            })
        );
    }

    #[test]
    fn semantic_tokens_legend_handles_missing_empty_and_malformed_entries() {
        assert_eq!(semantic_tokens_legend(&serde_json::json!({})), None);
        assert_eq!(semantic_tokens_legend(&serde_json::json!(null)), None);

        // Empty tokenTypes means no usable legend.
        let empty = serde_json::json!({
            "capabilities": { "semanticTokensProvider": {
                "legend": { "tokenTypes": [], "tokenModifiers": ["strong"] }
            } }
        });
        assert_eq!(semantic_tokens_legend(&empty), None);

        // Non-string entry in tokenTypes rejects the legend to prevent index shifts.
        let bad_type = serde_json::json!({
            "capabilities": { "semanticTokensProvider": {
                "legend": { "tokenTypes": ["keyword", 99, "string"] }
            } }
        });
        assert_eq!(semantic_tokens_legend(&bad_type), None);

        // Omitted or malformed tokenModifiers degrades to an empty modifier list
        // without discarding valid tokenTypes.
        let no_mods = serde_json::json!({
            "capabilities": { "semanticTokensProvider": {
                "legend": { "tokenTypes": ["keyword"] }
            } }
        });
        assert_eq!(
            semantic_tokens_legend(&no_mods),
            Some(SemanticTokenLegend {
                token_types: vec!["keyword".to_owned()],
                token_modifiers: vec![],
            })
        );
        let bad_mods = serde_json::json!({
            "capabilities": { "semanticTokensProvider": {
                "legend": { "tokenTypes": ["keyword"], "tokenModifiers": ["strong", 7] }
            } }
        });
        assert_eq!(
            semantic_tokens_legend(&bad_mods),
            Some(SemanticTokenLegend {
                token_types: vec!["keyword".to_owned()],
                token_modifiers: vec![],
            })
        );
    }
}
