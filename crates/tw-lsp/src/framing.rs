//! JSON-RPC `Content-Length` framing over byte streams.
//!
//! A frame is `Content-Length: N\r\n\r\n` followed by `N` bytes of UTF-8 JSON.
//! [`FrameDecoder`] handles chunk boundaries of any shape (glued frames,
//! half-frames, byte-by-byte delivery).
//!
//! Protocol-error policy:
//! - Framing errors (bad header, invalid/duplicate `Content-Length`, declared
//!   body over [`MAX_FRAME_SIZE`], or a header over `MAX_HEADER_SIZE` without a
//!   terminator) are fatal for the decoder: the buffer is cleared and the
//!   decoder stops consuming the current chunk.
//! - A complete frame whose body is not valid JSON is consumed (the length
//!   makes its boundary known), reported, and the decoder continues with the
//!   following frames. [`DecodedChunk::error`] reports the first error while
//!   [`DecodedChunk::messages`] still contains every valid message decoded
//!   before or after it in the same push.
//!
//! The client treats any protocol error as fatal for the connection after
//! dispatching all messages returned alongside it.

use serde_json::Value;

use crate::error::LspError;

/// Upper bound for a single frame body. A well-behaved server never gets close
/// to this; anything larger is treated as a protocol violation.
pub const MAX_FRAME_SIZE: usize = 64 * 1024 * 1024;

/// Upper bound for one frame's header block (without the terminating blank
/// line). This is separate from the body limit so a large but legitimate
/// header never counts against the body budget.
const MAX_HEADER_SIZE: usize = 64 * 1024;

const HEADER_TERMINATOR: &[u8; 4] = b"\r\n\r\n";

/// Serialize one JSON-RPC message into a framed byte vector.
pub fn frame_message(value: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(value).expect("serializing serde_json::Value cannot fail");
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(&body);
    out
}

/// Result of feeding one chunk to [`FrameDecoder::push`].
#[derive(Debug)]
pub struct DecodedChunk {
    /// Every JSON message whose frame was complete and whose body parsed.
    pub messages: Vec<Value>,
    /// The first protocol error encountered while processing this chunk, if
    /// any. Messages decoded before (and, for a bad JSON body, after) the
    /// failing frame are still in `messages`.
    pub error: Option<LspError>,
}

/// Incremental decoder turning raw byte chunks into complete JSON messages.
///
/// See the module documentation for the protocol-error policy. A decoder
/// remains usable after a malformed JSON body (that frame is consumed and the
/// next frame is parsed from its recorded boundary); a framing error clears
/// the buffer so the caller can drop the connection.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

enum FrameOutcome {
    Complete(Vec<u8>),
    Incomplete,
    Fatal(LspError),
}

impl FrameDecoder {
    /// Create an empty decoder.
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    /// Feed the next raw chunk. Always returns every message that could be
    /// decoded, even when a later frame in the same chunk is malformed.
    pub fn push(&mut self, chunk: &[u8]) -> DecodedChunk {
        self.buf.extend_from_slice(chunk);
        let mut messages = Vec::new();
        let mut error = None;
        loop {
            match self.try_take_frame() {
                FrameOutcome::Complete(body) => match serde_json::from_slice::<Value>(&body) {
                    Ok(value) => messages.push(value),
                    Err(parse_error) => {
                        if error.is_none() {
                            error = Some(LspError::Protocol(format!(
                                "frame body is not valid JSON: {parse_error}"
                            )));
                        }
                        // The bad frame was consumed using its declared
                        // length; keep scanning from the next frame boundary.
                    }
                },
                FrameOutcome::Incomplete => break,
                FrameOutcome::Fatal(fatal) => {
                    if error.is_none() {
                        error = Some(fatal);
                    }
                    // Framing is broken; drop the buffered bytes. Any messages
                    // already decoded stay in `messages`.
                    self.buf.clear();
                    break;
                }
            }
        }
        DecodedChunk { messages, error }
    }

    /// Try to cut one complete frame off the front of the buffer.
    fn try_take_frame(&mut self) -> FrameOutcome {
        let Some(header_end) = self
            .buf
            .windows(HEADER_TERMINATOR.len())
            .position(|window| window == HEADER_TERMINATOR)
        else {
            // A terminator may still be split across pushes: the earliest it
            // could start is `len - (TERMINATOR.len() - 1)`. Only reject once
            // even that earliest header end would exceed the header limit.
            if self.buf.len() > MAX_HEADER_SIZE + HEADER_TERMINATOR.len() - 1 {
                return FrameOutcome::Fatal(LspError::Protocol(format!(
                    "frame header grew past the {MAX_HEADER_SIZE} byte header limit without a terminator"
                )));
            }
            return FrameOutcome::Incomplete;
        };
        if header_end > MAX_HEADER_SIZE {
            return FrameOutcome::Fatal(LspError::Protocol(format!(
                "frame header of {header_end} bytes exceeds the {MAX_HEADER_SIZE} byte header limit"
            )));
        }
        let header = match std::str::from_utf8(&self.buf[..header_end]) {
            Ok(header) => header,
            Err(_) => {
                return FrameOutcome::Fatal(LspError::Protocol(
                    "frame headers are not valid ASCII".to_owned(),
                ));
            }
        };
        let content_length = match parse_content_length(header) {
            Ok(length) => length,
            Err(error) => return FrameOutcome::Fatal(error),
        };
        if content_length > MAX_FRAME_SIZE {
            return FrameOutcome::Fatal(LspError::Protocol(format!(
                "declared frame of {content_length} bytes exceeds the {MAX_FRAME_SIZE} byte limit"
            )));
        }
        let body_start = header_end + HEADER_TERMINATOR.len();
        if self.buf.len() < body_start + content_length {
            // Header and body boundary are valid; wait for the rest of the
            // body. No combined buffer cap is applied here: a legitimately
            // large header must not be charged against the body limit, and
            // glued frames after this one are drained by the loop on push.
            return FrameOutcome::Incomplete;
        }
        let body = self.buf[body_start..body_start + content_length].to_vec();
        self.buf.drain(..body_start + content_length);
        FrameOutcome::Complete(body)
    }
}

/// Parse the `Content-Length` value out of a header block.
fn parse_content_length(header: &str) -> Result<usize, LspError> {
    let mut content_length: Option<usize> = None;
    for line in header.split("\r\n") {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(LspError::Protocol(format!(
                "malformed header line: {line:?}"
            )));
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err(LspError::Protocol(
                    "duplicate Content-Length header".to_owned(),
                ));
            }
            let value = value.trim();
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(LspError::Protocol(format!(
                    "invalid Content-Length value: {value:?}"
                )));
            }
            let parsed = value.parse::<usize>().map_err(|_| {
                LspError::Protocol(format!("Content-Length does not fit usize: {value:?}"))
            })?;
            content_length = Some(parsed);
        }
        // Other headers (e.g. Content-Type) are tolerated and ignored.
    }
    content_length.ok_or_else(|| LspError::Protocol("missing Content-Length header".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use proptest::prelude::*;
    use serde_json::json;

    fn push(decoder: &mut FrameDecoder, bytes: &[u8]) -> DecodedChunk {
        decoder.push(bytes)
    }

    fn push_ok(decoder: &mut FrameDecoder, bytes: &[u8]) -> Vec<Value> {
        let decoded = decoder.push(bytes);
        assert!(
            decoded.error.is_none(),
            "unexpected protocol error: {:?}",
            decoded.error
        );
        decoded.messages
    }

    #[test]
    fn frame_and_decode_roundtrip_with_multibyte_payload() {
        let message = json!({ "jsonrpc": "2.0", "method": "t", "params": { "text": "中文😀" } });
        let bytes = frame_message(&message);
        let mut decoder = FrameDecoder::new();
        assert_eq!(push_ok(&mut decoder, &bytes), vec![message]);
    }

    #[test]
    fn frame_header_uses_byte_length_not_char_count() {
        let body = serde_json::to_vec(&json!({ "text": "中文" })).unwrap();
        let bytes = frame_message(&json!({ "text": "中文" }));
        let header = String::from_utf8(bytes[..bytes.len() - body.len()].to_vec()).unwrap();
        assert!(header.starts_with(&format!("Content-Length: {}\r\n\r\n", body.len())));
    }

    #[test]
    fn decodes_multiple_glued_frames_at_once() {
        let mut bytes = frame_message(&json!({ "n": 1 }));
        bytes.extend(frame_message(&json!({ "n": 2 })));
        let mut decoder = FrameDecoder::new();
        assert_eq!(
            push_ok(&mut decoder, &bytes),
            vec![json!({ "n": 1 }), json!({ "n": 2 })]
        );
    }

    #[test]
    fn decodes_frames_split_across_arbitrary_pushes() {
        let bytes = frame_message(&json!({ "hello": "world" }));
        let (head, rest) = bytes.split_at(3);
        let (mid, tail) = rest.split_at(rest.len() - 2);
        let mut decoder = FrameDecoder::new();
        assert!(push_ok(&mut decoder, head).is_empty());
        assert!(push_ok(&mut decoder, mid).is_empty());
        assert_eq!(
            push_ok(&mut decoder, tail),
            vec![json!({ "hello": "world" })]
        );
    }

    #[test]
    fn tolerates_extra_and_lowercase_headers() {
        let body = br#"{"a":1}"#;
        let mut bytes = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        bytes.extend_from_slice(body);
        let mut decoder = FrameDecoder::new();
        assert_eq!(push_ok(&mut decoder, &bytes), vec![json!({ "a": 1 })]);
    }

    #[test]
    fn empty_and_partial_pushes_produce_no_messages() {
        let bytes = frame_message(&json!({ "n": 1 }));
        let mut decoder = FrameDecoder::new();
        assert!(push_ok(&mut decoder, &[]).is_empty());
        assert!(push_ok(&mut decoder, &bytes[..7]).is_empty());
        assert_eq!(push_ok(&mut decoder, &bytes[7..]), vec![json!({ "n": 1 })]);
    }

    #[test]
    fn missing_content_length_is_a_protocol_error() {
        let mut decoder = FrameDecoder::new();
        let bytes = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}".to_vec();
        let decoded = push(&mut decoder, &bytes);
        assert!(matches!(decoded.error, Some(LspError::Protocol(_))));
        assert!(decoded.messages.is_empty());
    }

    #[test]
    fn malformed_header_line_is_a_protocol_error() {
        let mut decoder = FrameDecoder::new();
        let decoded = push(&mut decoder, b"NotAHeader\r\n\r\n");
        assert!(matches!(decoded.error, Some(LspError::Protocol(_))));
    }

    #[test]
    fn invalid_content_length_value_is_a_protocol_error() {
        let mut decoder = FrameDecoder::new();
        let decoded = push(&mut decoder, b"Content-Length: 12abc\r\n\r\n");
        assert!(matches!(decoded.error, Some(LspError::Protocol(_))));
        let decoded = push(&mut decoder, b"Content-Length: \r\n\r\n");
        assert!(matches!(decoded.error, Some(LspError::Protocol(_))));
    }

    #[test]
    fn duplicate_content_length_is_a_protocol_error() {
        let mut decoder = FrameDecoder::new();
        let bytes = b"Content-Length: 2\r\nContent-Length: 3\r\n\r\n{}".to_vec();
        let decoded = push(&mut decoder, &bytes);
        assert!(matches!(decoded.error, Some(LspError::Protocol(_))));
    }

    #[test]
    fn valid_bad_json_valid_keeps_surrounding_messages() {
        let mut bytes = frame_message(&json!({ "first": true }));
        bytes.extend_from_slice(b"Content-Length: 5\r\n\r\nno{}s");
        bytes.extend(frame_message(&json!({ "next": true })));
        let mut decoder = FrameDecoder::new();
        let decoded = push(&mut decoder, &bytes);
        assert!(
            matches!(decoded.error, Some(LspError::Protocol(_))),
            "the bad JSON frame must still be reported"
        );
        assert_eq!(
            decoded.messages,
            vec![json!({ "first": true }), json!({ "next": true })],
            "valid frames before and after the bad JSON body must both survive"
        );
        // The bad frame was consumed and the decoder stays synchronized.
        assert!(push_ok(&mut decoder, &[]).is_empty());
    }

    #[test]
    fn bad_json_after_valid_frame_is_reported_without_dropping_the_valid_one() {
        let mut decoder = FrameDecoder::new();
        let mut bytes = frame_message(&json!({ "first": true }));
        bytes.extend_from_slice(b"Content-Length: 5\r\n\r\nno{}s");
        let decoded = push(&mut decoder, &bytes);
        assert_eq!(decoded.messages, vec![json!({ "first": true })]);
        assert!(matches!(decoded.error, Some(LspError::Protocol(_))));
    }

    #[test]
    fn invalid_json_body_is_a_protocol_error_and_keeps_the_rest() {
        let mut decoder = FrameDecoder::new();
        let mut bytes = b"Content-Length: 5\r\n\r\nno{}s".to_vec();
        bytes.extend(frame_message(&json!({ "next": true })));
        let decoded = push(&mut decoder, &bytes);
        assert!(matches!(decoded.error, Some(LspError::Protocol(_))));
        assert_eq!(decoded.messages, vec![json!({ "next": true })]);
        // The broken frame was consumed; the following frame already decoded.
        assert!(push_ok(&mut decoder, &[]).is_empty());
    }

    #[test]
    fn oversized_declared_length_is_rejected_and_decoder_resyncs() {
        let mut decoder = FrameDecoder::new();
        let oversized = format!("Content-Length: {}\r\n\r\n", MAX_FRAME_SIZE + 1);
        let decoded = push(&mut decoder, oversized.as_bytes());
        assert!(matches!(decoded.error, Some(LspError::Protocol(_))));
        let bytes = frame_message(&json!({ "ok": true }));
        assert_eq!(push_ok(&mut decoder, &bytes), vec![json!({ "ok": true })]);
    }

    #[test]
    fn unframed_data_past_the_header_limit_is_rejected() {
        // A stream that never produces a header terminator must not grow the
        // buffer without bound. The header limit is checked independently of
        // the body limit, which is why a large header is not charged against
        // MAX_FRAME_SIZE.
        let mut bytes = b"GET / HTTP/1.1\r\n".to_vec();
        bytes.resize(MAX_HEADER_SIZE + HEADER_TERMINATOR.len(), b'x');
        let mut decoder = FrameDecoder::new();
        let decoded = push(&mut decoder, &bytes);
        assert!(matches!(decoded.error, Some(LspError::Protocol(_))));
    }

    #[test]
    fn large_headers_do_not_trigger_the_body_buffer_limit() {
        // A legitimate frame with a header larger than the old 4096-byte
        // slack: while its max-size body is still incomplete, the buffer is
        // larger than MAX_FRAME_SIZE + 4096, which the old combined check
        // rejected. The header/body limits must be enforced separately.
        let body_len = MAX_FRAME_SIZE;
        let pad = "x".repeat(8192);
        let header = format!("Content-Length: {body_len}\r\nX-Pad: {pad}\r\n\r\n");
        let mut bytes = header.into_bytes();
        bytes.resize(bytes.len() + body_len - 1, b'x');
        assert!(bytes.len() > MAX_FRAME_SIZE + 4096);
        let mut decoder = FrameDecoder::new();
        let decoded = push(&mut decoder, &bytes);
        assert!(
            decoded.error.is_none(),
            "a large header plus a partial legitimate body is not a protocol error: {:?}",
            decoded.error
        );
        assert!(decoded.messages.is_empty());
    }

    #[test]
    fn a_max_size_header_split_inside_the_terminator_is_accepted() {
        let prefix = "Content-Length: 2\r\nX-Pad: ";
        let pad_len = MAX_HEADER_SIZE - prefix.len();
        let mut bytes = format!("{prefix}{}\r\n\r\n{{}}", "x".repeat(pad_len)).into_bytes();
        let split = MAX_HEADER_SIZE + 3; // three bytes of the blank line, no terminator yet
        let mut decoder = FrameDecoder::new();
        let first = push(&mut decoder, &bytes[..split]);
        assert!(
            first.error.is_none(),
            "a header at the limit with a split terminator is still valid: {:?}",
            first.error
        );
        assert!(first.messages.is_empty());
        // Finish the terminator and body.
        bytes.drain(..split);
        assert_eq!(push_ok(&mut decoder, &bytes), vec![json!({})]);
    }

    fn payload_strategy() -> impl Strategy<Value = Value> {
        // Text payloads deliberately cover CJK ranges, emoji, quotes and control chars.
        let text = proptest::string::string_regex(
            "[a-zA-Z0-9 \\x{4E00}-\\x{9FFF}\\x{1F300}-\\x{1F6FF}\"\r\n\t\\\\]{0,80}",
        )
        .expect("valid test regex");
        (text, any::<i64>()).prop_map(|(text, n)| json!({ "text": text, "n": n }))
    }

    fn encode_all(messages: &[Value]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for message in messages {
            bytes.extend(frame_message(message));
        }
        bytes
    }

    fn feed_in_chunks(bytes: &[u8], chunk_sizes: &[usize]) -> Result<Vec<Value>, LspError> {
        let mut decoder = FrameDecoder::new();
        let mut decoded = Vec::new();
        let mut offset = 0;
        let mut round = 0;
        while offset < bytes.len() {
            let size = chunk_sizes[round % chunk_sizes.len()].min(bytes.len() - offset);
            let outcome = decoder.push(&bytes[offset..offset + size]);
            decoded.extend(outcome.messages);
            if let Some(error) = outcome.error {
                return Err(error);
            }
            offset += size;
            round += 1;
        }
        Ok(decoded)
    }

    proptest! {
        #[test]
        fn roundtrips_random_payloads_through_random_chunking(
            messages in proptest::collection::vec(payload_strategy(), 1..6),
            chunk_sizes in proptest::collection::vec(1usize..97, 1..40),
        ) {
            let bytes = encode_all(&messages);
            let decoded = feed_in_chunks(&bytes, &chunk_sizes)?;
            prop_assert_eq!(decoded, messages);
        }

        #[test]
        fn roundtrips_random_payloads_byte_by_byte(
            messages in proptest::collection::vec(payload_strategy(), 1..4),
        ) {
            let bytes = encode_all(&messages);
            let mut decoder = FrameDecoder::new();
            let mut decoded = Vec::new();
            for byte in &bytes {
                let outcome = decoder.push(std::slice::from_ref(byte));
                decoded.extend(outcome.messages);
                prop_assert!(outcome.error.is_none());
            }
            prop_assert_eq!(decoded, messages);
        }
    }
}
