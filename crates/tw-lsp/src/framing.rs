//! JSON-RPC `Content-Length` framing over byte streams.
//!
//! A frame is `Content-Length: N\r\n\r\n` followed by `N` bytes of UTF-8 JSON.
//! [`FrameDecoder`] handles chunk boundaries of any shape (glued frames,
//! half-frames, byte-by-byte delivery).

use serde_json::Value;

use crate::error::LspError;

/// Upper bound for a single frame body. A well-behaved server never gets close
/// to this; anything larger is treated as a protocol violation.
pub const MAX_FRAME_SIZE: usize = 64 * 1024 * 1024;

/// Slack allowed on top of [`MAX_FRAME_SIZE`] for headers and partial bodies
/// buffered while a legitimate max-size frame is still arriving.
const MAX_BUFFER_SLACK: usize = 4096;

const HEADER_TERMINATOR: &[u8; 4] = b"\r\n\r\n";

/// Serialize one JSON-RPC message into a framed byte vector.
pub fn frame_message(value: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(value).expect("serializing serde_json::Value cannot fail");
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(&body);
    out
}

/// Incremental decoder turning raw byte chunks into complete JSON messages.
///
/// After a framing-level [`LspError::Protocol`] the internal buffer is cleared,
/// so the decoder can resynchronize on the next well-framed message. A frame
/// whose body is not valid JSON is consumed and reported as an error while the
/// remaining buffered bytes are kept intact.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    /// Create an empty decoder.
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    /// Feed the next raw chunk and return every message that became complete.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Value>, LspError> {
        self.buf.extend_from_slice(chunk);
        let mut messages = Vec::new();
        loop {
            match self.try_take_frame() {
                Ok(Some(body)) => {
                    let value = serde_json::from_slice(&body).map_err(|error| {
                        LspError::Protocol(format!("frame body is not valid JSON: {error}"))
                    })?;
                    messages.push(value);
                }
                Ok(None) => {
                    // Check only after draining all complete frames already
                    // buffered: one chunk may legitimately contain several
                    // large frames whose combined size exceeds a single
                    // frame's limit.
                    if self.buf.len() > MAX_FRAME_SIZE + MAX_BUFFER_SLACK {
                        self.buf.clear();
                        return Err(LspError::Protocol(format!(
                            "incoming buffer grew past the {} byte frame limit without a complete frame",
                            MAX_FRAME_SIZE
                        )));
                    }
                    return Ok(messages);
                }
                Err(error) => {
                    // Framing itself is broken; drop the buffered bytes so the
                    // decoder can resynchronize on the next well-formed frame.
                    self.buf.clear();
                    return Err(error);
                }
            }
        }
    }

    /// Try to cut one complete frame off the front of the buffer.
    fn try_take_frame(&mut self) -> Result<Option<Vec<u8>>, LspError> {
        let Some(header_end) = self
            .buf
            .windows(4)
            .position(|window| window == HEADER_TERMINATOR)
        else {
            return Ok(None);
        };
        let header = std::str::from_utf8(&self.buf[..header_end])
            .map_err(|_| LspError::Protocol("frame headers are not valid ASCII".to_owned()))?;
        let content_length = parse_content_length(header)?;
        if content_length > MAX_FRAME_SIZE {
            return Err(LspError::Protocol(format!(
                "declared frame of {content_length} bytes exceeds the {} byte limit",
                MAX_FRAME_SIZE
            )));
        }
        let body_start = header_end + HEADER_TERMINATOR.len();
        if self.buf.len() < body_start + content_length {
            return Ok(None);
        }
        let body = self.buf[body_start..body_start + content_length].to_vec();
        self.buf.drain(..body_start + content_length);
        Ok(Some(body))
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

    #[test]
    fn frame_and_decode_roundtrip_with_multibyte_payload() {
        let message = json!({ "jsonrpc": "2.0", "method": "t", "params": { "text": "中文😀" } });
        let bytes = frame_message(&message);
        let mut decoder = FrameDecoder::new();
        assert_eq!(decoder.push(&bytes).unwrap(), vec![message]);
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
            decoder.push(&bytes).unwrap(),
            vec![json!({ "n": 1 }), json!({ "n": 2 })]
        );
    }

    #[test]
    fn decodes_frames_split_across_arbitrary_pushes() {
        let bytes = frame_message(&json!({ "hello": "world" }));
        let (head, rest) = bytes.split_at(3);
        let (mid, tail) = rest.split_at(rest.len() - 2);
        let mut decoder = FrameDecoder::new();
        assert!(decoder.push(head).unwrap().is_empty());
        assert!(decoder.push(mid).unwrap().is_empty());
        assert_eq!(
            decoder.push(tail).unwrap(),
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
        assert_eq!(decoder.push(&bytes).unwrap(), vec![json!({ "a": 1 })]);
    }

    #[test]
    fn empty_and_partial_pushes_produce_no_messages() {
        let bytes = frame_message(&json!({ "n": 1 }));
        let mut decoder = FrameDecoder::new();
        assert!(decoder.push(&[]).unwrap().is_empty());
        assert!(decoder.push(&bytes[..7]).unwrap().is_empty());
        assert_eq!(decoder.push(&bytes[7..]).unwrap(), vec![json!({ "n": 1 })]);
    }

    #[test]
    fn missing_content_length_is_a_protocol_error() {
        let mut decoder = FrameDecoder::new();
        let bytes = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}".to_vec();
        assert!(matches!(decoder.push(&bytes), Err(LspError::Protocol(_))));
    }

    #[test]
    fn malformed_header_line_is_a_protocol_error() {
        let mut decoder = FrameDecoder::new();
        assert!(matches!(
            decoder.push(b"NotAHeader\r\n\r\n"),
            Err(LspError::Protocol(_))
        ));
    }

    #[test]
    fn invalid_content_length_value_is_a_protocol_error() {
        let mut decoder = FrameDecoder::new();
        assert!(matches!(
            decoder.push(b"Content-Length: 12abc\r\n\r\n"),
            Err(LspError::Protocol(_))
        ));
        assert!(matches!(
            decoder.push(b"Content-Length: \r\n\r\n"),
            Err(LspError::Protocol(_))
        ));
    }

    #[test]
    fn duplicate_content_length_is_a_protocol_error() {
        let mut decoder = FrameDecoder::new();
        let bytes = b"Content-Length: 2\r\nContent-Length: 3\r\n\r\n{}".to_vec();
        assert!(matches!(decoder.push(&bytes), Err(LspError::Protocol(_))));
    }

    #[test]
    fn invalid_json_body_is_a_protocol_error_and_keeps_the_rest() {
        let mut decoder = FrameDecoder::new();
        let mut bytes = b"Content-Length: 5\r\n\r\nno{}s".to_vec();
        bytes.extend(frame_message(&json!({ "next": true })));
        assert!(matches!(decoder.push(&bytes), Err(LspError::Protocol(_))));
        // The broken frame was consumed; the following frame still decodes.
        assert_eq!(decoder.push(&[]).unwrap(), vec![json!({ "next": true })]);
    }

    #[test]
    fn oversized_declared_length_is_rejected_and_decoder_resyncs() {
        let mut decoder = FrameDecoder::new();
        let oversized = format!("Content-Length: {}\r\n\r\n", MAX_FRAME_SIZE + 1);
        assert!(matches!(
            decoder.push(oversized.as_bytes()),
            Err(LspError::Protocol(_))
        ));
        let bytes = frame_message(&json!({ "ok": true }));
        assert_eq!(decoder.push(&bytes).unwrap(), vec![json!({ "ok": true })]);
    }

    #[test]
    fn unframed_data_past_the_buffer_limit_is_rejected() {
        // A stream that never produces a header terminator must not grow the
        // buffer without bound.
        let mut bytes = b"GET / HTTP/1.1\r\n".to_vec();
        bytes.resize(MAX_FRAME_SIZE + 8192, b'x');
        let mut decoder = FrameDecoder::new();
        assert!(matches!(decoder.push(&bytes), Err(LspError::Protocol(_))));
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
            decoded.extend(decoder.push(&bytes[offset..offset + size])?);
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
                decoded.extend(decoder.push(std::slice::from_ref(byte))?);
            }
            prop_assert_eq!(decoded, messages);
        }
    }
}
