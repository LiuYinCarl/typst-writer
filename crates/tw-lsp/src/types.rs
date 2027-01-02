//! Typed LSP structures exchanged with tinymist.
//!
//! The wire types are lsp-types itself (`Diagnostic`, `TextEdit`,
//! `CompletionResponse`, `Hover`, `Location`/`LocationLink`), so the client
//! and the app share one vocabulary with no hand-written mirrors. tw-app
//! does all position conversion (UTF-16 code units vs. editor byte offsets)
//! through tw-text; this crate only transports the typed data.

use serde::{Deserialize, Serialize};

use crate::error::LspError;

/// One decoded semantic token with absolute document positions.
///
/// The wire form is delta-encoded quintuples
/// `[deltaLine, deltaStartChar, length, tokenType, tokenModifiers]`; this is
/// the decoded counterpart where `line`/`start_char` are absolute.
/// `token_type` indexes the server's
/// `capabilities.semanticTokensProvider.legend.tokenTypes` array, which
/// [`semantic_tokens_legend`] extracts from an `initialize` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticToken {
    /// Zero-based line of the token start.
    pub line: u32,
    /// Zero-based offset of the token start within its line, in UTF-16 code
    /// units (LSP positions are UTF-16 throughout tw-lsp).
    pub start_char: u32,
    /// Token length in UTF-16 code units.
    pub length: u32,
    /// Index into the server legend's `tokenTypes` array. A malicious or
    /// drifted server can send an index outside that array; consumers mapping
    /// it through a legend must bounds-check it (tw-app skips out-of-range
    /// indexes while keeping delta cursors accurate).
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
/// earlier column" case). The data length must be a multiple of five and the
/// accumulated cursor must fit `u32`; either violation is reported as
/// [`LspError::Protocol`] instead of silently dropping tokens or clamping
/// positions.
pub fn decode_semantic_tokens(data: &[u32]) -> Result<Vec<SemanticToken>, LspError> {
    if !data.len().is_multiple_of(SEMANTIC_TOKEN_STRIDE) {
        return Err(LspError::Protocol(format!(
            "semantic token data length {} is not a multiple of {SEMANTIC_TOKEN_STRIDE}",
            data.len()
        )));
    }
    let mut out = Vec::with_capacity(data.len() / SEMANTIC_TOKEN_STRIDE);
    let mut line: u32 = 0;
    let mut character: u32 = 0;
    for chunk in data.as_chunks::<SEMANTIC_TOKEN_STRIDE>().0 {
        let delta_line = chunk[0];
        let delta_start = chunk[1];
        if delta_line > 0 {
            line = line.checked_add(delta_line).ok_or_else(|| {
                LspError::Protocol(format!(
                    "semantic token line delta {delta_line} overflows the accumulated line"
                ))
            })?;
            character = delta_start;
        } else {
            character = character.checked_add(delta_start).ok_or_else(|| {
                LspError::Protocol(format!(
                    "semantic token character delta {delta_start} overflows the accumulated column"
                ))
            })?;
        }
        out.push(SemanticToken {
            line,
            start_char: character,
            length: chunk[2],
            token_type: chunk[3],
            token_modifiers: chunk[4],
        });
    }
    Ok(out)
}

/// Parse a `textDocument/semanticTokens/full` result.
///
/// `null` (capability declined or empty document) and a delta-shaped result
/// (`{"edits": ...}`, which cannot be reconstructed without the previous
/// result) yield `Ok(None)`; the caller falls back to the built-in
/// tree-sitter highlighting. The supported shape is the standard
/// `{"resultId": ..., "data": [...]}` object; `data` must be an array of
/// integers that fit `u32`, its length a multiple of five, and its delta
/// cursor must not overflow (see [`decode_semantic_tokens`]). Any other
/// non-null shape is [`LspError::Protocol`].
pub fn semantic_tokens_from_result(
    result: &serde_json::Value,
) -> Result<Option<Vec<SemanticToken>>, LspError> {
    if result.is_null() {
        return Ok(None);
    }
    let Some(object) = result.as_object() else {
        return Err(LspError::Protocol(format!(
            "semantic token result is not an object or null: {result}"
        )));
    };
    let Some(data) = object.get("data") else {
        // Delta results are valid LSP but cannot be reconstructed here.
        if object.contains_key("edits") {
            return Ok(None);
        }
        return Err(LspError::Protocol(
            "semantic token result has neither data nor edits".to_owned(),
        ));
    };
    let data = data.as_array().ok_or_else(|| {
        LspError::Protocol("semantic token result data is not an array".to_owned())
    })?;
    let mut flat = Vec::with_capacity(data.len());
    for value in data {
        let number = value
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| {
                LspError::Protocol(format!(
                    "semantic token data entry is not a u32 integer: {value}"
                ))
            })?;
        flat.push(number);
    }
    decode_semantic_tokens(&flat).map(Some)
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

/// Convert an absolute filesystem path into a `file://` URI.
///
/// Encoding is delegated to the `url` crate (RFC 3986), so non-ASCII and
/// reserved characters are percent-encoded uniformly:
/// `/tmp/my notes/文档.typ` becomes
/// `file:///tmp/my%20notes/%E6%96%87%E6%A1%A3.typ`. This is the one URI
/// constructor in the codebase: the server `rootUri` and the document URIs
/// both go through it.
///
/// Exported for the tinymist integration test, which builds document URIs
/// with it; the app layer goes through tw-text conversions instead.
pub fn file_uri_from_path(path: &str) -> String {
    match url::Url::from_file_path(path) {
        Ok(uri) => uri.to_string(),
        Err(()) => {
            // Relative or otherwise non-absolute paths cannot go through
            // `from_file_path`. Build a file URI through the URL parser's
            // path encoder instead of pasting unencoded bytes into the URI.
            let mut uri = url::Url::parse("file:///").expect("static file URL base is valid");
            uri.set_path(path);
            uri.to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn diagnostic_deserializes_tinymist_payloads() {
        // lsp_types::Diagnostic is the wire type now; pin the properties the
        // client relies on: severity carries the protocol numbers and both
        // string and numeric codes parse.
        let raw = json!({
            "range": { "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 7 } },
            "severity": 2,
            "code": "unresolved-import",
            "message": "unknown import",
            "source": "tinymist",
            "tags": [1],
            "relatedInformation": []
        });
        let diagnostic: lsp_types::Diagnostic = serde_json::from_value(raw).unwrap();
        assert_eq!(diagnostic.range.start.line, 1);
        assert_eq!(
            diagnostic.severity,
            Some(lsp_types::DiagnosticSeverity::WARNING)
        );
        assert_eq!(
            diagnostic.code,
            Some(lsp_types::NumberOrString::String(
                "unresolved-import".to_owned()
            ))
        );
        assert_eq!(diagnostic.source.as_deref(), Some("tinymist"));

        let raw = json!({
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
            "code": 42,
            "message": "boom"
        });
        let diagnostic: lsp_types::Diagnostic = serde_json::from_value(raw).unwrap();
        assert_eq!(diagnostic.code, Some(lsp_types::NumberOrString::Number(42)));
        assert_eq!(diagnostic.severity, None);
        assert_eq!(diagnostic.source, None);
    }

    #[cfg(unix)]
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
        // The url crate's WHATWG path encode set keeps the brackets and
        // the pipe raw while encoding the caret and the backslash; that is
        // the same encoding tinymist itself produces, so echoed URI strings
        // compare equal.
        assert_eq!(
            file_uri_from_path("/tmp/a[b]^|\\c.typ"),
            "file:///tmp/a[b]%5E|%5Cc.typ"
        );
    }

    #[cfg(windows)]
    #[test]
    fn file_uri_encodes_windows_absolute_paths() {
        assert_eq!(file_uri_from_path(r"C:\plain.typ"), "file:///C:/plain.typ");
        assert_eq!(
            file_uri_from_path(r"C:\tmp\a b\文档.typ"),
            "file:///C:/tmp/a%20b/%E6%96%87%E6%A1%A3.typ"
        );
        assert_eq!(
            file_uri_from_path(r"C:\weird#name%.typ"),
            "file:///C:/weird%23name%25.typ"
        );
    }

    #[test]
    fn file_uri_safely_encodes_relative_paths_instead_of_pasting_raw_bytes() {
        assert_eq!(
            file_uri_from_path("relative/my notes.typ"),
            "file:///relative/my%20notes.typ"
        );
        assert_eq!(
            file_uri_from_path("relative/a#b?.typ"),
            "file:///relative/a%23b%3F.typ"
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
            decode_semantic_tokens(&data).unwrap(),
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
        let decoded = decode_semantic_tokens(&data).unwrap();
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
        assert_eq!(
            decode_semantic_tokens(&data).unwrap()[0].token_modifiers,
            u32::MAX
        );
    }

    #[test]
    fn decode_semantic_tokens_empty_data_yields_empty() {
        assert!(decode_semantic_tokens(&[]).unwrap().is_empty());
    }

    #[test]
    fn decode_semantic_tokens_rejects_truncated_data() {
        // Four integers: one element short of a full quintuple.
        assert!(matches!(
            decode_semantic_tokens(&[0, 0, 3, 4]),
            Err(LspError::Protocol(_))
        ));
        // One full token plus two trailing garbage integers.
        assert!(matches!(
            decode_semantic_tokens(&[0, 1, 2, 3, 0, 7, 7]),
            Err(LspError::Protocol(_))
        ));
    }

    #[test]
    fn decode_semantic_tokens_rejects_overflowing_cursors() {
        // A hostile server must not overflow the u32 cursor into a panic or a
        // silently clamped position: overflow is a protocol error.
        assert!(matches!(
            decode_semantic_tokens(&[u32::MAX, u32::MAX, 1, 0, 0, 1, 0, 1, 0, 0]),
            Err(LspError::Protocol(_))
        ));
        assert!(matches!(
            decode_semantic_tokens(&[0, u32::MAX, 1, 0, 0, 0, 1, 1, 0, 0]),
            Err(LspError::Protocol(_))
        ));
    }

    #[test]
    fn semantic_tokens_result_parses_data_shape() {
        let result = serde_json::json!({
            "resultId": "1",
            "data": [0, 0, 1, 16, 0, 1, 0, 3, 2, 0]
        });
        let tokens = semantic_tokens_from_result(&result)
            .unwrap()
            .expect("data shape");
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
    fn semantic_tokens_result_null_and_delta_shapes_are_none() {
        // null: capability declined or nothing to report.
        assert_eq!(
            semantic_tokens_from_result(&serde_json::json!(null)).unwrap(),
            None
        );
        // Delta response: unreconstructable without the previous result.
        assert_eq!(
            semantic_tokens_from_result(&serde_json::json!({ "edits": [] })).unwrap(),
            None
        );
    }

    #[test]
    fn semantic_tokens_result_malformed_shapes_are_protocol_errors() {
        // data of the wrong type.
        assert!(matches!(
            semantic_tokens_from_result(&serde_json::json!({ "data": "nope" })),
            Err(LspError::Protocol(_))
        ));
        // Non-numeric entries.
        assert!(matches!(
            semantic_tokens_from_result(&serde_json::json!({ "data": [0, 0, -1, 0, 0] })),
            Err(LspError::Protocol(_))
        ));
        // data length must be a multiple of five.
        assert!(matches!(
            semantic_tokens_from_result(&serde_json::json!({ "data": [0, 0, 1, 0, 0, 7] })),
            Err(LspError::Protocol(_))
        ));
        // Garbage and missing data/edits.
        assert!(matches!(
            semantic_tokens_from_result(&serde_json::json!(42)),
            Err(LspError::Protocol(_))
        ));
        assert!(matches!(
            semantic_tokens_from_result(&serde_json::json!({})),
            Err(LspError::Protocol(_))
        ));
    }

    #[test]
    fn semantic_tokens_result_empty_data_yields_empty_vec() {
        let tokens = semantic_tokens_from_result(&serde_json::json!({ "data": [] }))
            .unwrap()
            .expect("empty data is a valid result");
        assert!(tokens.is_empty());
    }

    #[test]
    fn semantic_tokens_legend_reads_the_capability_table() {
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
        let legend = semantic_tokens_legend(&initialize_result).expect("a valid legend parses");
        assert_eq!(
            legend.token_types,
            vec![
                "comment".to_owned(),
                "string".to_owned(),
                "keyword".to_owned()
            ]
        );
        assert_eq!(legend.token_modifiers, vec!["strong".to_owned()]);
    }

    #[test]
    fn semantic_tokens_legend_is_none_without_the_capability() {
        assert!(semantic_tokens_legend(&serde_json::json!({})).is_none());
        assert!(semantic_tokens_legend(&serde_json::json!(null)).is_none());
        // A malformed legend with a non-string entry is rejected rather than
        // shifting later indexes.
        let partial = serde_json::json!({
            "capabilities": { "semanticTokensProvider": {
                "legend": { "tokenTypes": ["comment", 42] }
            } }
        });
        assert!(semantic_tokens_legend(&partial).is_none());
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
