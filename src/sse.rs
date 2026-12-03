//! 增量读取受管 HTTP 正文中的 BPS SSE 事件

use crate::MAX_EVENT_BYTES;
use gateway_plugin_sdk::{ErrorCode, PluginFault, client::HostHttpBody};
use serde_json::{Map, Value};
use std::time::Duration;

pub(crate) struct SseStream {
    body: HostHttpBody,
    chunk: Vec<u8>,
    offset: usize,
    decoder: SseDecoder,
}

impl SseStream {
    pub(crate) fn new(body: HostHttpBody) -> Self {
        Self {
            body,
            chunk: Vec::new(),
            offset: 0,
            decoder: SseDecoder::default(),
        }
    }

    pub(crate) async fn read(&mut self) -> Result<Option<Value>, PluginFault> {
        loop {
            let mut unread = &self.chunk[self.offset..];
            let event = self.decoder.next(&mut unread)?;
            self.offset = self.chunk.len() - unread.len();
            if event.is_some() {
                return Ok(event);
            }
            // 仅限制单次上游读取。注释心跳和跨块事件同样表示连接仍有数据。
            let chunk = tokio::time::timeout(Duration::from_secs(120), self.body.read())
                .await
                .map_err(|_| {
                    PluginFault::new(ErrorCode::Timeout, "BPS HTTP/SSE was idle for 120 seconds.")
                })??;
            let Some(chunk) = chunk else {
                return self.decoder.finish();
            };
            self.chunk = chunk;
            self.offset = 0;
        }
    }

    pub(crate) async fn close(&mut self) -> Result<(), PluginFault> {
        self.body.close().await
    }
}

#[derive(Default)]
struct SseDecoder {
    line: Vec<u8>,
    event: String,
    data: Vec<u8>,
    saw_line: bool,
    skip_lf: bool,
}

impl SseDecoder {
    fn next(&mut self, bytes: &mut &[u8]) -> Result<Option<Value>, PluginFault> {
        while !bytes.is_empty() {
            if std::mem::take(&mut self.skip_lf) && bytes[0] == b'\n' {
                *bytes = &bytes[1..];
                continue;
            }
            let end = bytes.iter().position(|byte| matches!(byte, b'\r' | b'\n'));
            let fragment = &bytes[..end.unwrap_or(bytes.len())];
            if self.line.len() + fragment.len() > MAX_EVENT_BYTES + b"data: ".len() {
                return Err(upstream("BPS SSE line exceeds its size limit."));
            }
            if let Some(end) = end {
                self.skip_lf = bytes[end] == b'\r';
                *bytes = &bytes[end + 1..];
                let event = if self.line.is_empty() {
                    self.line(fragment)?
                } else {
                    self.line.extend_from_slice(fragment);
                    self.finish_line()?
                };
                if event.is_some() {
                    return Ok(event);
                }
            } else {
                self.line.extend_from_slice(fragment);
                *bytes = &[];
            }
        }
        Ok(None)
    }

    fn finish_line(&mut self) -> Result<Option<Value>, PluginFault> {
        let mut line = std::mem::take(&mut self.line);
        let event = self.line(&line)?;
        line.clear();
        self.line = line;
        Ok(event)
    }

    fn finish(&mut self) -> Result<Option<Value>, PluginFault> {
        // BPS clients also accept the final JSON event without a trailing blank line.
        if !self.line.is_empty()
            && let Some(event) = self.finish_line()?
        {
            return Ok(Some(event));
        }
        self.dispatch()
    }

    fn line(&mut self, mut line: &[u8]) -> Result<Option<Value>, PluginFault> {
        if !self.saw_line {
            self.saw_line = true;
            line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        }
        if line.is_empty() {
            return self.dispatch();
        }
        let (field, value) = match line.iter().position(|byte| *byte == b':') {
            Some(index) => (&line[..index], &line[index + 1..]),
            None => (line, &[][..]),
        };
        let value = value.strip_prefix(b" ").unwrap_or(value);
        match field {
            b"data" => {
                if self.data.len() + value.len() > MAX_EVENT_BYTES {
                    return Err(upstream("BPS SSE event exceeds its size limit."));
                }
                self.data.extend_from_slice(value);
                self.data.push(b'\n');
            }
            b"event" => {
                if value.len() > 128 {
                    return Err(upstream("BPS SSE event name exceeds its size limit."));
                }
                let name = std::str::from_utf8(value)
                    .map_err(|_| upstream("BPS sent an invalid SSE event name."))?;
                self.event.clear();
                self.event.push_str(name.trim());
            }
            _ => {}
        }
        Ok(None)
    }

    fn dispatch(&mut self) -> Result<Option<Value>, PluginFault> {
        let name = std::mem::take(&mut self.event);
        if self.data.pop().is_none() || self.data.is_empty() {
            return Ok(None);
        }
        if self.data == b"[DONE]" {
            return Err(upstream("BPS SSE ended without a terminal response."));
        }
        let mut event: Map<String, Value> = serde_json::from_slice(&self.data)
            .map_err(|_| upstream("BPS sent invalid SSE JSON."))?;
        self.data.clear();
        if !name.is_empty()
            && event
                .get("type")
                .is_none_or(|kind| kind.is_null() || kind == "")
        {
            event.insert("type".to_owned(), Value::String(name));
        }
        Ok(Some(Value::Object(event)))
    }
}

fn upstream(message: &'static str) -> PluginFault {
    PluginFault::new(ErrorCode::Upstream, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_limits_aggregate_event_size_across_data_lines() {
        let mut decoder = SseDecoder::default();
        let mut line = b"data: ".to_vec();
        line.resize(6 + MAX_EVENT_BYTES / 2, b'x');
        line.push(b'\n');
        assert!(decoder.next(&mut line.as_slice()).unwrap().is_none());
        assert!(decoder.next(&mut line.as_slice()).is_err());
    }
}
