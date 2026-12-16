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
}
