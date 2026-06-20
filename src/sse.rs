//! SSE stream interception layer.
//!
//! Wraps the upstream chat-completion byte stream so we can:
//!   1. Re-frame partial chunks into complete `data: …\n\n` events.
//!   2. Inspect each event for upstream error envelopes — most importantly
//!      `code: "sensitive_words_detected"` — and convert them into a
//!      user-visible content-moderation notice instead of leaking a raw
//!      500 to the client.
//!   3. Forward every other event byte-for-byte.

use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use futures_util::Stream;
use serde_json::Value;

/// Code returned by the upstream gateway when its moderation layer fires.
pub const SENSITIVE_WORDS_CODE: &str = "sensitive_words_detected";

/// User-facing message we emit in place of the raw moderation error.
const MODERATION_NOTICE: &str =
    "[content blocked by upstream moderation filter — please rephrase your request]";

/// Inspect a single decoded JSON value (the payload after `data: `) and, if
/// it looks like the sensitive-words moderation error, return the error code.
///
/// The upstream gateway has been observed to return shapes like:
/// ```json
/// { "error": { "code": "sensitive_words_detected", "message": "..." } }
/// { "error": { "type": "...", "code": "sensitive_words_detected" } }
/// { "code": "sensitive_words_detected", "message": "..." }
/// ```
/// so we look in both the root object and a nested `error` object.
pub fn detect_moderation_code(value: &Value) -> Option<&str> {
    fn code_of(v: &Value) -> Option<&str> {
        v.get("code").and_then(Value::as_str)
    }

    let direct = code_of(value);
    let nested = value.get("error").and_then(code_of);

    match (direct, nested) {
        (Some(c), _) | (_, Some(c)) if c == SENSITIVE_WORDS_CODE => Some(SENSITIVE_WORDS_CODE),
        _ => None,
    }
}

/// Build the synthetic SSE body we hand back to the client when moderation
/// fires. Shaped like a normal OpenAI streaming response so OpenCode renders
/// it as assistant content rather than choking on the schema.
pub fn moderation_sse_body(model: &str) -> String {
    let chunk = serde_json::json!({
        "id": "moderation-block",
        "object": "chat.completion.chunk",
        "created": chrono_now_secs(),
        "model": model,
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "content": MODERATION_NOTICE },
            "finish_reason": "content_filter",
        }],
        "agentrouter_proxy": {
            "moderated": true,
            "code": SENSITIVE_WORDS_CODE,
        }
    });

    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

// Avoid pulling in the full `chrono` crate just for one timestamp.
fn chrono_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Stream adapter that re-frames upstream SSE bytes and intercepts moderation
/// errors. Emits `Bytes` chunks suitable for direct forwarding to the client.
pub struct ModeratedSseStream<S> {
    inner: S,
    buffer: Vec<u8>,
    /// Set once the upstream stream is fully drained.
    upstream_done: bool,
    /// Set once we've emitted a synthetic moderation frame; we drop everything
    /// after it so the client doesn't see contradictory chunks.
    short_circuited: bool,
    /// Model id from the original request, used to label the synthetic frame.
    model: String,
}

impl<S> ModeratedSseStream<S> {
    pub fn new(inner: S, model: impl Into<String>) -> Self {
        Self {
            inner,
            buffer: Vec::with_capacity(8 * 1024),
            upstream_done: false,
            short_circuited: false,
            model: model.into(),
        }
    }
}

impl<S, E> Stream for ModeratedSseStream<S>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
    E: std::error::Error + Send + Sync + 'static,
{
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            if self.short_circuited {
                return Poll::Ready(None);
            }

            // 1. Try to extract a complete SSE event from the buffer.
            if let Some(frame_end) = find_frame_end(&self.buffer) {
                let frame: Vec<u8> = self.buffer.drain(..frame_end).collect();

                match classify_frame(&frame) {
                    FrameAction::Forward => {
                        return Poll::Ready(Some(Ok(Bytes::from(frame))));
                    }
                    FrameAction::Drop => {
                        tracing::debug!(
                            bytes = frame.len(),
                            "dropping upstream keep-alive frame (data: null)"
                        );
                        continue;
                    }
                    FrameAction::Moderated => {
                        tracing::warn!(
                            model = %self.model,
                            code = SENSITIVE_WORDS_CODE,
                            "upstream content moderation triggered mid-stream; substituting clean notice"
                        );
                        self.short_circuited = true;
                        let body = moderation_sse_body(&self.model);
                        return Poll::Ready(Some(Ok(Bytes::from(body))));
                    }
                }
            }

            // 2. Buffer is short of a full frame — pull more from upstream.
            if self.upstream_done {
                // Flush any trailing bytes (e.g. a `data: [DONE]` without the
                // final blank line) so the client isn't left hanging.
                if !self.buffer.is_empty() {
                    let tail = std::mem::take(&mut self.buffer);
                    return Poll::Ready(Some(Ok(Bytes::from(tail))));
                }
                return Poll::Ready(None);
            }

            match Pin::new(&mut self.inner).poll_next(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Ok(chunk))) => {
                    self.buffer.extend_from_slice(&chunk);
                    continue;
                }
                Poll::Ready(Some(Err(e))) => {
                    tracing::error!(error = %e, "upstream SSE stream error");
                    return Poll::Ready(Some(Err(std::io::Error::other(e))));
                }
                Poll::Ready(None) => {
                    self.upstream_done = true;
                    continue;
                }
            }
        }
    }
}

enum FrameAction {
    Forward,
    /// Drop the frame entirely (e.g. upstream sent `data: null` as a keep-alive).
    Drop,
    Moderated,
}

/// Look for the end of the next SSE event (`\n\n` terminator) in `buf`.
/// Returns the exclusive index just past the terminator if found.
fn find_frame_end(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\n\n").map(|i| i + 2)
}

/// Decide whether to forward, drop, or replace a frame.
///
/// We treat anything that isn't a valid `data:` JSON payload as opaque and
/// forward it unmodified — comments, keep-alive pings, and the `[DONE]`
/// sentinel all flow through untouched. Frames whose payload decodes to
/// JSON `null` are dropped: the upstream gateway emits them as keep-alives
/// but they break strict client validators (e.g. OpenCode's Zod parser,
/// which expects each `data:` payload to be an object).
fn classify_frame(frame: &[u8]) -> FrameAction {
    // SSE events may carry multiple `data:` lines; concatenate them per spec.
    let text = match std::str::from_utf8(frame) {
        Ok(t) => t,
        Err(_) => return FrameAction::Forward,
    };

    let mut payload = String::new();
    let mut saw_data_line = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            saw_data_line = true;
            let trimmed = rest.trim_start();
            if trimmed == "[DONE]" {
                return FrameAction::Forward;
            }
            payload.push_str(trimmed);
        }
    }

    if !saw_data_line || payload.is_empty() {
        return FrameAction::Forward;
    }

    match serde_json::from_str::<Value>(&payload) {
        Ok(Value::Null) => FrameAction::Drop,
        Ok(value) => {
            if detect_moderation_code(&value).is_some() {
                FrameAction::Moderated
            } else {
                FrameAction::Forward
            }
        }
        Err(_) => FrameAction::Forward,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_moderation_code_at_root() {
        let v: Value =
            serde_json::from_str(r#"{"code":"sensitive_words_detected","message":"x"}"#).unwrap();
        assert_eq!(detect_moderation_code(&v), Some(SENSITIVE_WORDS_CODE));
    }

    #[test]
    fn detects_moderation_code_nested() {
        let v: Value = serde_json::from_str(
            r#"{"error":{"type":"server_error","code":"sensitive_words_detected"}}"#,
        )
        .unwrap();
        assert_eq!(detect_moderation_code(&v), Some(SENSITIVE_WORDS_CODE));
    }

    #[test]
    fn ignores_unrelated_codes() {
        let v: Value = serde_json::from_str(r#"{"error":{"code":"rate_limit"}}"#).unwrap();
        assert_eq!(detect_moderation_code(&v), None);
    }

    #[test]
    fn classify_forwards_normal_chunk() {
        let frame = b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n";
        assert!(matches!(classify_frame(frame), FrameAction::Forward));
    }

    #[test]
    fn classify_catches_moderation_frame() {
        let frame =
            b"data: {\"error\":{\"code\":\"sensitive_words_detected\",\"message\":\"blocked\"}}\n\n";
        assert!(matches!(classify_frame(frame), FrameAction::Moderated));
    }

    #[test]
    fn classify_forwards_done_sentinel() {
        assert!(matches!(classify_frame(b"data: [DONE]\n\n"), FrameAction::Forward));
    }

    #[test]
    fn classify_drops_null_keepalive() {
        // Observed in the wild from agentrouter.org: a `data: null` line
        // emitted mid-stream as a keep-alive. Strict client validators
        // (OpenCode's Zod parser) reject it because `null` is neither a
        // valid chunk object nor a valid error envelope.
        assert!(matches!(classify_frame(b"data: null\n\n"), FrameAction::Drop));
    }

    #[test]
    fn finds_frame_boundary() {
        assert_eq!(find_frame_end(b"data: x\n\nrest"), Some(9));
        assert_eq!(find_frame_end(b"data: partial"), None);
    }

    /// End-to-end exercise: drive `ModeratedSseStream` over chunks that
    /// arrive with arbitrary byte boundaries (including a frame split across
    /// two upstream packets) and confirm the moderation frame short-circuits
    /// the stream and emits a clean synthetic response.
    #[tokio::test]
    async fn moderated_stream_intercepts_sensitive_words() {
        use futures_util::stream;

        let chunks: Vec<Result<Bytes, std::io::Error>> = vec![
            Ok(Bytes::from_static(
                b"data: {\"choices\":[{\"delta\":{\"content\":\"hello \"}}]}\n\n",
            )),
            // Frame split intentionally mid-payload.
            Ok(Bytes::from_static(b"data: {\"error\":{\"code\":\"")),
            Ok(Bytes::from_static(
                b"sensitive_words_detected\",\"message\":\"blocked\"}}\n\n",
            )),
            // This frame should never reach the consumer.
            Ok(Bytes::from_static(b"data: [DONE]\n\n")),
        ];

        let upstream = stream::iter(chunks);
        let mut moderated = ModeratedSseStream::new(upstream, "claude-opus-4-7");

        use futures_util::StreamExt;
        let mut out = Vec::new();
        while let Some(chunk) = moderated.next().await {
            out.extend_from_slice(&chunk.expect("no transport error expected"));
        }

        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("hello"), "first normal frame must be forwarded");
        assert!(
            text.contains("content_filter"),
            "moderation notice must use finish_reason=content_filter"
        );
        assert!(
            text.contains("moderated"),
            "synthetic frame must include the moderated marker"
        );
        assert!(
            text.trim_end().ends_with("data: [DONE]"),
            "stream must terminate with [DONE]"
        );
    }
}
