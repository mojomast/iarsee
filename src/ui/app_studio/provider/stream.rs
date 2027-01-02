//! A single Chat Completions event stream. No reconnect, retry or partial result.
use super::{MAX_RESPONSE, TOO_LARGE, open, transport};
use iarsee_studio::MAX_PACKAGE_BYTES;
use reqwest::header;
use serde::Deserialize;
use serde_json::Value;

const INVALID: &str = "Incomplete or invalid structured provider stream.";
const LIMIT: &str = "Structured provider stream exceeded its limits.";
const MAX_EVENT: usize = 64 * 1024;

pub(super) async fn receive(
    request: reqwest::RequestBuilder,
    mut progress: impl FnMut(usize, usize),
) -> Result<String, &'static str> {
    let mut response = open(request).await?;
    let mut types = response.headers().get_all(header::CONTENT_TYPE).iter();
    let mime = types.next().and_then(|v| v.to_str().ok()).ok_or(INVALID)?;
    if types.next().is_some()
        || !mime
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("text/event-stream")
    {
        return Err(INVALID);
    }
    let mut decoder = Decoder::default();
    // Keep reading after [DONE]: reject trailing events, broken chunk framing
    // or a premature close relative to Content-Length.
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        decoder.push(&chunk, &mut progress)?;
    }
    decoder.finish()
}

#[derive(Deserialize)]
struct Chunk {
    id: Option<String>,
    choices: Vec<Choice>,
    error: Option<Value>,
    usage: Option<Value>,
}

#[derive(Deserialize)]
struct Choice {
    index: u32,
    delta: Delta,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delta {
    role: Option<String>,
    content: Option<String>,
    refusal: Option<Value>,
    tool_calls: Option<Value>,
    function_call: Option<Value>,
}

#[derive(Default)]
struct Decoder {
    wire_bytes: usize,
    line: Vec<u8>,
    data: Option<String>,
    events: usize,
    id: Option<String>,
    text: String,
    deltas: usize,
    stopped: bool,
    usage: bool,
    done: bool,
}

impl Decoder {
    fn push(
        &mut self,
        bytes: &[u8],
        progress: &mut impl FnMut(usize, usize),
    ) -> Result<(), &'static str> {
        if bytes.len() > MAX_RESPONSE - self.wire_bytes {
            return Err(TOO_LARGE);
        }
        self.wire_bytes += bytes.len();
        // UTF-8 continuation bytes cannot contain LF. Decode only whole lines,
        // including when the transport splits a scalar or a CRLF pair.
        for &byte in bytes {
            if byte != b'\n' {
                if self.line.len() >= MAX_EVENT {
                    return Err(LIMIT);
                }
                self.line.push(byte);
                continue;
            }
            let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
            let line = std::str::from_utf8(line).map_err(|_| INVALID)?;
            if line.contains(['\r', '\0']) {
                return Err(INVALID);
            }
            if line.is_empty() {
                if let Some(data) = self.data.take() {
                    self.event(&data, progress)?;
                }
            } else if self.done {
                return Err(INVALID);
            } else if !line.starts_with(':') {
                let value = line.strip_prefix("data:").ok_or(INVALID)?;
                let value = value.strip_prefix(' ').unwrap_or(value);
                if let Some(data) = &mut self.data {
                    if data.len() + 1 + value.len() > MAX_EVENT {
                        return Err(LIMIT);
                    }
                    data.push('\n');
                    data.push_str(value);
                } else {
                    self.data = Some(value.to_owned());
                }
            }
            self.line.clear();
        }
        Ok(())
    }

    fn event(
        &mut self,
        data: &str,
        progress: &mut impl FnMut(usize, usize),
    ) -> Result<(), &'static str> {
        if data == "[DONE]" {
            if !self.stopped || self.text.is_empty() {
                return Err(INVALID);
            }
            self.done = true;
            return Ok(());
        }
        self.events += 1;
        if self.events > 4096 {
            return Err(LIMIT);
        }
        // Serde also accepts structs encoded as positional arrays. Require
        // named objects for all three levels, retaining typed duplicate checks.
        let object: Value = serde_json::from_str(data).map_err(|_| INVALID)?;
        if !object.is_object() {
            return Err(INVALID);
        }
        let chunk: Chunk = serde_json::from_str(data).map_err(|_| INVALID)?;
        if chunk.error.is_some() {
            return Err(INVALID);
        }
        if let Some(id) = chunk.id {
            if id.len() > 256 || self.id.as_ref().is_some_and(|current| current != &id) {
                return Err(INVALID);
            }
            self.id = Some(id);
        }
        if self.stopped {
            if self.usage
                || !chunk.choices.is_empty()
                || !chunk.usage.is_some_and(|v| v.is_object())
            {
                return Err(INVALID);
            }
            self.usage = true;
            return Ok(());
        }
        let [choice] = chunk.choices.as_slice() else {
            return Err(INVALID);
        };
        let delta = &choice.delta;
        if !object["choices"][0]["delta"].is_object()
            || choice.index != 0
            || (choice.finish_reason.is_none() && delta.content.is_none() && delta.role.is_none())
            || delta.role.as_deref().is_some_and(|r| r != "assistant")
            || delta.refusal.is_some()
            || delta.function_call.is_some()
            || delta
                .tool_calls
                .as_ref()
                .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        {
            return Err(INVALID);
        }
        match choice.finish_reason.as_deref() {
            None => {}
            Some("stop") => self.stopped = true,
            Some(_) => return Err(INVALID),
        }
        if let Some(content) = delta.content.as_deref().filter(|s| !s.is_empty()) {
            if content.len() > MAX_PACKAGE_BYTES - self.text.len() {
                return Err(LIMIT);
            }
            self.text.push_str(content);
            self.deltas += 1;
            progress(self.text.len(), self.deltas);
        }
        Ok(())
    }

    fn finish(self) -> Result<String, &'static str> {
        if !self.done || !self.line.is_empty() || self.data.is_some() {
            return Err(INVALID);
        }
        Ok(self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decode(bytes: &[u8]) -> Result<String, &'static str> {
        let mut decoder = Decoder::default();
        for byte in bytes.chunks(1) {
            decoder.push(byte, &mut |_, _| {})?;
        }
        decoder.finish()
    }

    fn event(content: &str) -> String {
        let chunk = json!({"choices":[{"index":0,"delta":{"content":content}}]});
        format!("data: {chunk}\n\n")
    }

    const STOP: &str =
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";
    const DONE: &str = "data: [DONE]\n\n";

    #[test]
    fn single_byte_transport_handles_unicode_multiline_events_and_usage() {
        let prefix = ": comment\r\n\r\ndata: {\"choices\":\r\ndata: [{\"index\":0,\"delta\":{\"role\":\"assistant\"}}]}\r\n\r\n";
        let usage = "data: {\"choices\":[],\"usage\":{\"total_tokens\":42}}\n\n";
        let text = format!("{prefix}{}{STOP}{usage}{DONE}", event("🍎 café 雪"));
        assert_eq!(decode(text.as_bytes()).unwrap(), "🍎 café 雪");
        for end in 0..text.len() {
            assert!(decode(&text.as_bytes()[..end]).is_err());
        }
    }

    #[test]
    fn rejects_bad_frames_even_when_all_content_already_arrived() {
        let content = event("{}");
        for extra in [
            "data: broken\n\n",
            "event: error\n\n",
            "data: {\"error\":{\"message\":\"private\"},\"choices\":[]}\n\n",
            "data: {\"choices\":[{\"index\":1,\"delta\":{\"content\":\"x\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":[]}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"refusal\":\"no\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{}]}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"length\"}]}\n\n",
            STOP,
            DONE,
        ] {
            let stream = format!("{content}{extra}{STOP}{DONE}");
            assert_eq!(decode(stream.as_bytes()), Err(INVALID));
        }
        for suffix in [DONE, STOP, "data: junk", ":\n\n"] {
            let stream = format!("{content}{STOP}{DONE}{suffix}");
            assert_eq!(decode(stream.as_bytes()), Err(INVALID));
        }
        let invalid = [
            content.as_bytes(),
            b":\xff\n",
            STOP.as_bytes(),
            DONE.as_bytes(),
        ]
        .concat();
        assert_eq!(decode(&invalid), Err(INVALID));
    }

    #[test]
    fn wire_line_and_decoded_text_have_independent_limits() {
        let mut decoder = Decoder::default();
        assert_eq!(
            decoder.push(&vec![0; MAX_RESPONSE + 1], &mut |_, _| {}),
            Err(TOO_LARGE)
        );
        assert_eq!(decode(&vec![b'x'; MAX_EVENT + 1]), Err(LIMIT));
        let full = event(&"x".repeat(MAX_PACKAGE_BYTES));
        assert_eq!(
            decode(format!("{full}{STOP}{DONE}").as_bytes())
                .unwrap()
                .len(),
            MAX_PACKAGE_BYTES
        );
        assert_eq!(
            decode(format!("{full}{}{STOP}{DONE}", event("a")).as_bytes()),
            Err(LIMIT)
        );
    }
}
