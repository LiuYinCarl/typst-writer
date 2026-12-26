//! LSP provider bridge: plugs the tinymist client into the editor's
//! `LanguageProvider` seams (completion, hover, definition).

use std::rc::Rc;
use std::sync::Arc;

use gpui::{AppContext as _, Task};
use gpui_component::input::{
    CompletionProvider, DefinitionProvider, DocumentRangeSemanticTokensProvider, EditorState,
    HoverProvider,
};
use lsp_types::{CompletionResponse, Hover, Location, LocationLink};
use tw_lsp::ClientHandle;
use url::Url;

/// Bridges a connected tinymist client to editor providers for one document.
pub struct LspBridge {
    pub client: ClientHandle,
    pub uri: String,
    /// Name-resolved semantic token legend advertised by the server during
    /// `initialize`, shared across every open document's bridge. `None` when
    /// the server did not advertise a semantic token legend.
    pub semantic_tokens: Option<Arc<crate::semantic_tokens::SemanticTokenMap>>,
}

/// The connected tinymist client owned by the workspace. Document URIs live
/// on the workspace's per-document state, since each open document keeps its
/// own entry at the server.
pub struct ConnectedLsp {
    pub client: ClientHandle,
    pub semantic_tokens: Option<Arc<crate::semantic_tokens::SemanticTokenMap>>,
}

impl ConnectedLsp {
    /// Build a connected server handle from a live client and its raw
    /// `initialize` result, resolving the advertised semantic token legend
    /// (when present) once for every document editor to share.
    pub fn from_initialize(client: ClientHandle, initialize_result: &serde_json::Value) -> Self {
        let semantic_tokens =
            crate::semantic_tokens::SemanticTokenMap::from_initialize_result(initialize_result)
                .map(Arc::new);
        Self {
            client,
            semantic_tokens,
        }
    }
}

/// User-visible language-server availability, reported by the status bar.
/// `lsp_bridge_ready` answers "can requests go out"; this answers "what is
/// the server doing" for the three states the user can tell apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LspStatus {
    /// A start attempt is in flight; `attempt` counts tries including the
    /// initial one, so a reconnect shows as 2 and up.
    Connecting { attempt: u32 },
    /// `initialize` finished and the providers are wired.
    Ready,
    /// No usable server and automatic retries are over; the reason names
    /// what happened.
    Unavailable { reason: &'static str },
}

/// Install the tinymist-backed providers onto one document editor.
///
/// When the server did not advertise a semantic token legend
/// (`bridge.semantic_tokens` is `None`), the semantic token provider is left
/// uninstalled rather than falling back to a hard-coded legend; tree-sitter
/// highlighting remains the sole highlight layer for that document.
pub(crate) fn install_providers_on_editor(
    editor: &mut EditorState,
    bridge: Rc<LspBridge>,
    cx: &mut gpui::Context<EditorState>,
) {
    let semantic_tokens_provider = bridge
        .semantic_tokens
        .as_ref()
        .map(|_| bridge.clone() as Rc<dyn DocumentRangeSemanticTokensProvider>);
    let lsp = editor.lsp_mut();
    lsp.completion_provider = Some(bridge.clone());
    lsp.hover_provider = Some(bridge.clone());
    lsp.definition_provider = Some(bridge.clone());
    lsp.semantic_tokens_provider = semantic_tokens_provider;
    editor.refresh(cx);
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
            let mut response = match value {
                // A JSON null result means "no completion items", which is
                // valid LSP output and should be an empty list rather than an
                // error surfaced to the editor.
                None => CompletionResponse::Array(Vec::new()),
                Some(value) => completion_response_from_value(Some(value))
                    .ok_or_else(|| anyhow::anyhow!("invalid completion response"))?,
            };
            expand_completion_snippets(&mut response);
            log::info!(
                "tw-app: completions for {uri}: {} items at {}:{}",
                completion_item_count(&response),
                position.line,
                position.character
            );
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

/// Flatten snippet-formatted items in a completion response to plain text.
/// tinymist answers every request in snippet format (`figure[${1:}]`), and
/// the editor's insertion only understands literal text, so the placeholder
/// markers must be resolved here or they land in the buffer as written.
pub fn expand_completion_snippets(response: &mut CompletionResponse) {
    match response {
        CompletionResponse::Array(items) => items.iter_mut().for_each(expand_completion_item),
        CompletionResponse::List(list) => list.items.iter_mut().for_each(expand_completion_item),
    }
}

fn expand_completion_item(item: &mut lsp_types::CompletionItem) {
    if item.insert_text_format != Some(lsp_types::InsertTextFormat::SNIPPET) {
        return;
    }
    if let Some(edit) = item.text_edit.as_mut() {
        let new_text = match edit {
            lsp_types::CompletionTextEdit::Edit(edit) => &mut edit.new_text,
            lsp_types::CompletionTextEdit::InsertAndReplace(edit) => &mut edit.new_text,
        };
        *new_text = tw_lsp::expand_snippet(new_text);
    }
    if let Some(insert_text) = item.insert_text.as_mut() {
        *insert_text = tw_lsp::expand_snippet(insert_text);
    }
    // The inserted text is plain now; keep the format honest for any
    // consumer downstream of the bridge.
    item.insert_text_format = Some(lsp_types::InsertTextFormat::PLAIN_TEXT);
}

fn completion_item_count(response: &CompletionResponse) -> usize {
    match response {
        CompletionResponse::Array(items) => items.len(),
        CompletionResponse::List(list) => list.items.len(),
    }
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
    use lsp_types::CompletionItem;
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
    fn snippet_items_flatten_to_plain_text_and_plain_items_stay() {
        use lsp_types::{CompletionTextEdit, InsertTextFormat, TextEdit};
        let snippet = CompletionItem {
            label: "figure.bracket".into(),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: zero_range(),
                new_text: "figure[${1:}]".into(),
            })),
            ..CompletionItem::default()
        };
        let plain = CompletionItem {
            label: "bold".into(),
            insert_text_format: Some(InsertTextFormat::PLAIN_TEXT),
            insert_text: Some("strong[".into()),
            ..CompletionItem::default()
        };
        let mut response = CompletionResponse::Array(vec![snippet, plain]);
        expand_completion_snippets(&mut response);
        let CompletionResponse::Array(items) = &response else {
            panic!("expected array");
        };
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].insert_text_format,
            Some(InsertTextFormat::PLAIN_TEXT),
            "the flattened item must not advertise snippet format anymore"
        );
        let new_text = match items[0].text_edit.as_ref().unwrap() {
            CompletionTextEdit::Edit(edit) => &edit.new_text,
            CompletionTextEdit::InsertAndReplace(edit) => &edit.new_text,
        };
        assert_eq!(new_text, "figure[]", "snippet markers must resolve away");
        assert_eq!(
            items[1].insert_text.as_deref(),
            Some("strong["),
            "plain-text items must pass through untouched"
        );
    }

    #[test]
    fn list_responses_expand_their_items() {
        use lsp_types::{CompletionList, InsertTextFormat};
        let mut response = CompletionResponse::List(CompletionList {
            is_incomplete: false,
            items: vec![CompletionItem {
                label: "link".into(),
                insert_text_format: Some(InsertTextFormat::SNIPPET),
                insert_text: Some("link(${1:url})[${2:body}]".into()),
                ..CompletionItem::default()
            }],
        });
        expand_completion_snippets(&mut response);
        let CompletionResponse::List(list) = &response else {
            panic!("expected list");
        };
        // Placeholder defaults stay: the skeleton remains valid Typst code.
        assert_eq!(
            list.items[0].insert_text.as_deref(),
            Some("link(url)[body]")
        );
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

    /// The URI is a percent-encoded file URL, exactly as LSP requires:
    /// tinymist resolves it back to the path, so an unencoded space or CJK
    /// character in it would not name the file.
    #[test]
    fn path_to_uri_encodes() {
        assert_eq!(
            path_to_uri(std::path::Path::new("/tmp/hello world.typ")),
            "file:///tmp/hello%20world.typ"
        );
        assert_eq!(
            path_to_uri(std::path::Path::new("/tmp/你好.typ")),
            "file:///tmp/%E4%BD%A0%E5%A5%BD.typ"
        );
    }

    #[cfg(unix)]
    fn dummy_client() -> ClientHandle {
        let config = tw_lsp::ClientConfig {
            server_command: tw_lsp::ServerCommand {
                program: "cat".to_owned(),
                args: Vec::new(),
            },
            stderr: tw_lsp::LspStderr::Null,
            ..tw_lsp::ClientConfig::default()
        };
        tw_lsp::spawn(config)
            .expect("spawn cat for provider wiring test")
            .0
    }

    #[cfg(unix)]
    #[gpui::test]
    fn install_providers_skips_semantic_tokens_without_server_legend(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (editor, vcx) = cx.add_window_view(EditorState::new);

        // Server advertises no semanticTokensProvider: completion/hover/definition
        // still attach, while semantic_tokens_provider stays uninstalled.
        let connected_without_legend = ConnectedLsp::from_initialize(dummy_client(), &json!({}));
        assert!(connected_without_legend.semantic_tokens.is_none());
        let bridge = Rc::new(LspBridge {
            client: connected_without_legend.client,
            uri: "file:///test.typ".to_owned(),
            semantic_tokens: connected_without_legend.semantic_tokens,
        });
        vcx.update(|_, cx| {
            editor.update(cx, |ed, cx| install_providers_on_editor(ed, bridge, cx));
        });
        vcx.update(|_, cx| {
            let lsp = editor.read(cx).lsp();
            assert!(lsp.completion_provider.is_some());
            assert!(lsp.hover_provider.is_some());
            assert!(lsp.definition_provider.is_some());
            assert!(
                lsp.semantic_tokens_provider.is_none(),
                "no legend advertised means no semantic tokens provider installed"
            );
        });

        // Server advertises a shuffled legend: semantic_tokens_provider attaches
        // and exposes the name-mapped editor legend.
        let init_result = json!({
            "capabilities": {
                "semanticTokensProvider": {
                    "legend": {
                        "tokenTypes": ["heading", "keyword"],
                        "tokenModifiers": ["emph", "strong"]
                    }
                }
            }
        });
        let connected_with_legend = ConnectedLsp::from_initialize(dummy_client(), &init_result);
        assert!(connected_with_legend.semantic_tokens.is_some());
        let bridge = Rc::new(LspBridge {
            client: connected_with_legend.client,
            uri: "file:///test.typ".to_owned(),
            semantic_tokens: connected_with_legend.semantic_tokens,
        });
        vcx.update(|_, cx| {
            editor.update(cx, |ed, cx| install_providers_on_editor(ed, bridge, cx));
        });
        vcx.update(|_, cx| {
            let lsp = editor.read(cx).lsp();
            let provider = lsp
                .semantic_tokens_provider
                .as_ref()
                .expect("semantic tokens provider must be installed when legend is advertised");
            let legend = provider.legend();
            let names: Vec<&str> = legend.token_types.iter().map(|t| t.as_str()).collect();
            assert_eq!(
                names,
                vec!["title", "keyword", "emphasis.strong", "emphasis"]
            );
        });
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
