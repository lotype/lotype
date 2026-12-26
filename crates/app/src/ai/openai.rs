//! OpenAI-compatible SSE streaming adapter implementing [`lotype_ai::LlmProvider`].
//! HTTP I/O runs strictly on the supplied Tokio handle and forwards events via
//! `async_channel` so GPUI's executor never polls Tokio sockets.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::StreamExt;
use lotype_ai::{LlmError, LlmEvent, LlmProvider, LlmRequest, LlmStream, Role};
use serde_json::{Value, json};

/// Incremental UTF-8-safe byte buffer and SSE line parser so multi-byte
/// UTF-8 sequences split across TCP chunks are never corrupted and trailing
/// non-newline lines at EOF are still processed.
#[derive(Default)]
pub struct SseByteDecoder {
    pending: Vec<u8>,
    tracker: ToolCallTracker,
}

impl SseByteDecoder {
    /// Appends a raw TCP chunk and returns events from all complete `\n`-delimited lines.
    pub fn push_chunk(&mut self, chunk: &[u8]) -> Vec<Result<LlmEvent, LlmError>> {
        self.pending.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.pending.iter().position(|&b| b == b'\n') {
            let raw_line = self.pending[..pos]
                .strip_suffix(b"\r")
                .unwrap_or(&self.pending[..pos]);
            let line = String::from_utf8_lossy(raw_line);
            out.extend(parse_sse_line(&line, &mut self.tracker));
            self.pending.drain(..=pos);
        }
        out
    }

    /// Flushes any remaining buffered bytes at stream EOF when the server omits a final `\n`.
    pub fn finish(&mut self) -> Vec<Result<LlmEvent, LlmError>> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        let raw = std::mem::take(&mut self.pending);
        let trimmed = raw.strip_suffix(b"\r").unwrap_or(&raw);
        let line = String::from_utf8_lossy(trimmed);
        if line.trim().is_empty() {
            return Vec::new();
        }
        parse_sse_line(&line, &mut self.tracker)
    }
}
/// Tracks active tool-call IDs/names across partial SSE delta chunks.
#[derive(Default)]
pub struct ToolCallTracker {
    entries: HashMap<usize, (String, String)>,
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Generic OpenAI-compatible provider (`POST {base_url}/chat/completions`).
pub struct OpenAiProvider {
    runtime: tokio::runtime::Handle,
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

impl OpenAiProvider {
    /// Builds a new provider bound to `runtime`.
    pub fn new(
        runtime: tokio::runtime::Handle,
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(90))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            runtime,
            client,
            base_url: base_url.into().trim().trim_end_matches('/').to_owned(),
            api_key: api_key.into(),
            model: model.into(),
        }
    }
}

impl LlmProvider for OpenAiProvider {
    fn stream(&self, request: LlmRequest) -> LlmStream {
        let (tx, rx) = async_channel::unbounded::<Result<LlmEvent, LlmError>>();
        let client = self.client.clone();
        let url = format!("{}/chat/completions", self.base_url);
        let api_key = self.api_key.clone();
        let model = self.model.clone();

        let handle = self.runtime.spawn(async move {
            let mut messages = Vec::with_capacity(request.messages.len() + 1);
            if !request.system.is_empty() {
                messages.push(json!({ "role": "system", "content": request.system }));
            }
            for msg in &request.messages {
                let role = match msg.role {
                    Role::User => "user",
                    Role::Assistant => "assistant",
                };
                messages.push(json!({ "role": role, "content": msg.text }));
            }
            let tools: Vec<Value> = request
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.schema,
                        }
                    })
                })
                .collect();

            let mut body = json!({
                "model": model,
                "messages": messages,
                "stream": true,
            });
            if !tools.is_empty() {
                body["tools"] = Value::Array(tools);
            }

            let mut req = client.post(&url).json(&body);
            if !api_key.trim().is_empty() {
                req = req.bearer_auth(api_key.trim());
            }
            let resp = match req.send().await {
                Ok(r) => r,
                Err(err) => {
                    let _ = tx
                        .send(Err(LlmError(format!("Request failed: {err}"))))
                        .await;
                    return;
                }
            };
            if !resp.status().is_success() {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                let snippet: String = text.chars().take(240).collect();
                let _ = tx
                    .send(Err(LlmError(format!("HTTP {status}: {snippet}"))))
                    .await;
                return;
            }

            let mut byte_stream = resp.bytes_stream();
            let mut decoder = SseByteDecoder::default();

            while let Some(chunk) = byte_stream.next().await {
                if tx.is_closed() {
                    return;
                }
                let bytes = match chunk {
                    Ok(b) => b,
                    Err(err) => {
                        let _ = tx.send(Err(LlmError(format!("Stream error: {err}")))).await;
                        return;
                    }
                };
                for event in decoder.push_chunk(&bytes) {
                    match event {
                        Ok(LlmEvent::Done) => {
                            let _ = tx.send(Ok(LlmEvent::Done)).await;
                            return;
                        }
                        other => {
                            if tx.send(other).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            }
            for event in decoder.finish() {
                match event {
                    Ok(LlmEvent::Done) => {
                        let _ = tx.send(Ok(LlmEvent::Done)).await;
                        return;
                    }
                    other => {
                        if tx.send(other).await.is_err() {
                            return;
                        }
                    }
                }
            }
            let _ = tx.send(Ok(LlmEvent::Done)).await;
        });

        Box::pin(futures_util::stream::unfold(
            (rx, AbortOnDrop(handle)),
            |(rx, guard)| async move { rx.recv().await.ok().map(|item| (item, (rx, guard))) },
        ))
    }
}

/// Parses one Server-Sent Events line from an OpenAI-compatible chat completion stream.
pub fn parse_sse_line(
    line: &str,
    tracker: &mut ToolCallTracker,
) -> Vec<Result<LlmEvent, LlmError>> {
    let Some(data) = line.strip_prefix("data:") else {
        return Vec::new();
    };
    let payload = data.trim();
    if payload.is_empty() {
        return Vec::new();
    }
    if payload == "[DONE]" {
        return vec![Ok(LlmEvent::Done)];
    }
    let parsed: Value = match serde_json::from_str(payload) {
        Ok(v) => v,
        Err(err) => return vec![Err(LlmError(format!("Invalid SSE JSON: {err}")))],
    };
    if let Some(msg) = parsed.pointer("/error/message").and_then(Value::as_str) {
        return vec![Err(LlmError(msg.to_owned()))];
    }

    let mut events = Vec::new();
    let Some(choices) = parsed.get("choices").and_then(Value::as_array) else {
        return events;
    };
    for choice in choices {
        let Some(delta) = choice.get("delta") else {
            continue;
        };
        if let Some(content) = delta.get("content").and_then(Value::as_str)
            && !content.is_empty()
        {
            events.push(Ok(LlmEvent::TextDelta(content.to_owned())));
        }
        if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for call in tool_calls {
                let idx = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let entry = tracker
                    .entries
                    .entry(idx)
                    .or_insert_with(|| (format!("call_{idx}"), String::new()));
                if let Some(id) = call.get("id").and_then(Value::as_str)
                    && !id.is_empty()
                {
                    entry.0 = id.to_owned();
                }
                if let Some(name) = call.pointer("/function/name").and_then(Value::as_str)
                    && !name.is_empty()
                {
                    entry.1 = name.to_owned();
                }
                if let Some(args) = call.pointer("/function/arguments").and_then(Value::as_str)
                    && !args.is_empty()
                {
                    events.push(Ok(LlmEvent::ToolCallDelta {
                        id: entry.0.clone(),
                        name: entry.1.clone(),
                        args_delta: args.to_owned(),
                    }));
                }
            }
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_tool_calls_and_done_events() {
        let mut tracker = ToolCallTracker::default();
        let text = r#"data: {"choices":[{"delta":{"content":"Hello"}}]}"#;
        assert_eq!(
            parse_sse_line(text, &mut tracker),
            vec![Ok(LlmEvent::TextDelta("Hello".into()))]
        );

        let call_start = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"edit_block","arguments":"{\"a\":"}}]}}]}"#;
        assert_eq!(
            parse_sse_line(call_start, &mut tracker),
            vec![Ok(LlmEvent::ToolCallDelta {
                id: "c1".into(),
                name: "edit_block".into(),
                args_delta: "{\"a\":".into(),
            })]
        );

        let call_cont = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]}}]}"#;
        assert_eq!(
            parse_sse_line(call_cont, &mut tracker),
            vec![Ok(LlmEvent::ToolCallDelta {
                id: "c1".into(),
                name: "edit_block".into(),
                args_delta: "1}".into(),
            })]
        );

        assert_eq!(
            parse_sse_line("data: [DONE]", &mut tracker),
            vec![Ok(LlmEvent::Done)]
        );
    }

    #[test]
    fn preserves_multibyte_utf8_split_across_chunks_and_flushes_eof_tail() {
        let mut decoder = SseByteDecoder::default();
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"🚀 Halo — 日本語\"}}]}\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"tail without newline\"}}]}"
        );
        let mut events = Vec::new();
        // Feed 1 byte at a time so every 2-, 3-, and 4-byte UTF-8 sequence is split across chunks.
        for byte in stream.as_bytes() {
            events.extend(decoder.push_chunk(std::slice::from_ref(byte)));
        }
        events.extend(decoder.finish());
        assert_eq!(
            events,
            vec![
                Ok(LlmEvent::TextDelta("🚀 Halo — 日本語".into())),
                Ok(LlmEvent::TextDelta("tail without newline".into())),
            ]
        );
    }

    #[test]
    fn assigns_synthetic_ids_when_tool_calls_omit_id() {
        let mut tracker = ToolCallTracker::default();
        let first = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"edit_block","arguments":"{\"a\":1}"}}]}}]}"#;
        let second = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"function":{"name":"edit_block","arguments":"{\"b\":2}"}}]}}]}"#;
        assert_eq!(
            parse_sse_line(first, &mut tracker),
            vec![Ok(LlmEvent::ToolCallDelta {
                id: "call_0".into(),
                name: "edit_block".into(),
                args_delta: "{\"a\":1}".into(),
            })]
        );
        assert_eq!(
            parse_sse_line(second, &mut tracker),
            vec![Ok(LlmEvent::ToolCallDelta {
                id: "call_1".into(),
                name: "edit_block".into(),
                args_delta: "{\"b\":2}".into(),
            })]
        );
    }

    #[test]
    fn abort_on_drop_cancels_spawned_stream_task() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel::<()>();
            let handle = tokio::spawn(async move {
                let _signal = dropped_tx;
                std::future::pending::<()>().await;
            });
            let (_tx, rx) = async_channel::unbounded::<Result<LlmEvent, LlmError>>();
            let stream: LlmStream = Box::pin(futures_util::stream::unfold(
                (rx, AbortOnDrop(handle)),
                |(rx, guard)| async move { rx.recv().await.ok().map(|item| (item, (rx, guard))) },
            ));
            drop(stream);
            // Once the aborted task drops `_signal`, `dropped_rx` resolves as Err(RecvError).
            assert!(dropped_rx.await.is_err());
        });
    }
}
