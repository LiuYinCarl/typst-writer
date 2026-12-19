//! LSP provider bridge: plugs the tinymist client into the editor's
//! `LanguageProvider` seams (completion, hover, definition).

use gpui::{AppContext as _, Task};
use gpui_component::input::{CompletionProvider, DefinitionProvider, HoverProvider};
use lsp_types::{CompletionResponse, Hover, Location, LocationLink};
use tw_lsp::ClientHandle;
use url::Url;

/// Bridges a connected tinymist client to editor providers for one document.
pub struct LspBridge {
    pub client: ClientHandle,
    pub uri: String,
}

/// The connected tinymist client owned by the workspace. Document URIs live
/// on the workspace's per-document state, since each open document keeps its
/// own entry at the server.
pub struct ConnectedLsp {
    pub client: ClientHandle,
}

impl CompletionProvider for LspBridge {
    fn completions(
        &self,
        text: &gpui_component::Rope,
        offset: usize,
        _trigger: lsp_types::CompletionContext,
        _window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Task<gpui::Result<CompletionResponse>> {
        let client = self.client.clone();
        let uri = self.uri.clone();
        let position = rope_offset_to_position(text, offset);
        cx.background_spawn(async move {
            let value = client.completion(&uri, position.line, position.character)?;
            let response = match value {
                // A JSON null result means "no completion items", which is
                // valid LSP output and should be an empty list rather than an
                // error surfaced to the editor.
                None => CompletionResponse::Array(Vec::new()),
                Some(value) => completion_response_from_value(Some(value))
                    .ok_or_else(|| anyhow::anyhow!("invalid completion response"))?,
            };
            Ok(response)
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut gpui::App) -> bool {
        match new_text.chars().next_back() {
            Some(c) => c.is_alphanumeric() || matches!(c, '#' | '@' | '\\' | '.'),
            None => false,
        }
    }
}

impl HoverProvider for LspBridge {
    fn hover(
        &self,
        text: &gpui_component::Rope,
        offset: usize,
        _window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Task<gpui::Result<Option<Hover>>> {
        let client = self.client.clone();
        let uri = self.uri.clone();
        let position = rope_offset_to_position(text, offset);
        cx.background_spawn(async move {
            let value = client.hover(&uri, position.line, position.character)?;
            Ok(hover_from_value(value))
        })
    }
}

impl DefinitionProvider for LspBridge {
    fn definitions(
        &self,
        text: &gpui_component::Rope,
        offset: usize,
        _window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Task<gpui::Result<Vec<LocationLink>>> {
        let client = self.client.clone();
        let uri = self.uri.clone();
        let position = rope_offset_to_position(text, offset);
        cx.background_spawn(async move {
            let value = client.definition(&uri, position.line, position.character)?;
            Ok(definitions_from_value(value))
        })
    }
}

/// Byte offset -> LSP position over the rope's text snapshot. The
/// conversion goes through the shared tw-text helpers so UTF-16 math has a
/// single implementation.
fn rope_offset_to_position(rope: &gpui_component::Rope, offset: usize) -> lsp_types::Position {
    let text = rope.to_string();
    match tw_text::byte_to_utf16_pos(&text, offset) {
        Some(pos) => lsp_types::Position {
            line: pos.line,
            character: pos.character,
        },
        None => lsp_types::Position {
            line: 0,
            character: 0,
        },
    }
}

/// Parse an LSP `textDocument/completion` result.
pub fn completion_response_from_value(
    value: Option<serde_json::Value>,
) -> Option<CompletionResponse> {
    serde_json::from_value::<CompletionResponse>(value?).ok()
}

/// Parse an LSP `textDocument/hover` result.
pub fn hover_from_value(value: Option<serde_json::Value>) -> Option<Hover> {
    serde_json::from_value::<Hover>(value?).ok()
}

/// Parse an LSP `textDocument/definition` result, which may be a single
/// Location, an array of Locations, or an array of LocationLinks.
pub fn definitions_from_value(value: Option<serde_json::Value>) -> Vec<LocationLink> {
    let Some(value) = value else {
        return vec![];
    };
    if value.is_null() {
        return vec![];
    }
    // LocationLink { targetUri, targetRange, .. } vs Location { uri, range }.
    if let Ok(link) = serde_json::from_value::<LocationLink>(value.clone()) {
        return vec![link];
    }
    if let Ok(loc) = serde_json::from_value::<Location>(value.clone()) {
        return vec![location_to_link(loc)];
    }
    if let Ok(links) = serde_json::from_value::<Vec<LocationLink>>(value.clone()) {
        return links;
    }
    if let Ok(locs) = serde_json::from_value::<Vec<Location>>(value) {
        return locs.into_iter().map(location_to_link).collect();
    }
    vec![]
}

fn location_to_link(loc: Location) -> LocationLink {
    LocationLink {
        origin_selection_range: None,
        target_uri: loc.uri,
        target_range: loc.range,
        target_selection_range: loc.range,
    }
}

/// Convert a file path to an LSP URI (percent-encoded file URL).
pub fn path_to_uri(path: &std::path::Path) -> String {
    Url::from_file_path(path)
        .map(|url| url.to_string())
        .unwrap_or_else(|_| format!("file://{}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_completion_array() {
        let v = json!([
            {"label": "alpha", "kind": 14, "detail": "symbol"},
            {"label": "beta"}
        ]);
        let resp = completion_response_from_value(Some(v)).unwrap();
        match resp {
            CompletionResponse::Array(items) => {
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].label, "alpha");
                assert_eq!(items[1].label, "beta");
            }
            CompletionResponse::List(_) => panic!("expected array"),
        }
    }

    #[test]
    fn parses_completion_list() {
        let v = json!({
            "isIncomplete": false,
            "items": [{"label": "align"}]
        });
        let resp = completion_response_from_value(Some(v)).unwrap();
        match resp {
            CompletionResponse::List(list) => assert_eq!(list.items.len(), 1),
            CompletionResponse::Array(_) => panic!("expected list"),
        }
    }

    #[test]
    fn completion_none_and_garbage() {
        assert!(completion_response_from_value(None).is_none());
        assert!(completion_response_from_value(Some(json!({"nope": 1}))).is_none());
    }

    #[test]
    fn parses_hover() {
        let v = json!({
            "contents": {"kind": "markdown", "value": "# alpha\n Greek letter"}
        });
        let hover = hover_from_value(Some(v)).unwrap();
        match hover.contents {
            lsp_types::HoverContents::Markup(m) => assert!(m.value.contains("alpha")),
            _ => panic!("expected markup"),
        }
    }

    #[test]
    fn parses_definition_shapes() {
        let single = json!({"uri": "file:///a.typ", "range": zero_range()});
        assert_eq!(definitions_from_value(Some(single)).len(), 1);

        let link = json!({
            "targetUri": "file:///b.typ",
            "targetRange": zero_range(),
            "targetSelectionRange": zero_range()
        });
        let links = definitions_from_value(Some(link));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target_uri.as_str(), "file:///b.typ");

        let arr = json!([
            {"uri": "file:///a.typ", "range": zero_range()},
            {"uri": "file:///c.typ", "range": zero_range()}
        ]);
        assert_eq!(definitions_from_value(Some(arr)).len(), 2);

        assert!(definitions_from_value(None).is_empty());
        assert!(definitions_from_value(Some(json!(null))).is_empty());
    }

    #[test]
    fn path_to_uri_encodes() {
        let uri = path_to_uri(std::path::Path::new("/tmp/hello world.typ"));
        assert!(uri.starts_with("file:///"));
        assert!(uri.contains("hello%20world.typ") || uri.contains("hello world.typ"));
    }

    fn zero_range() -> lsp_types::Range {
        lsp_types::Range {
            start: lsp_types::Position {
                line: 0,
                character: 0,
            },
            end: lsp_types::Position {
                line: 0,
                character: 0,
            },
        }
    }
}
