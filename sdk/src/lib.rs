//! Native iarsee plugin protocol over stdin and stdout.

use std::io::{self, BufRead, Read, Write};

use serde::{Deserialize, Serialize};

pub mod host;
pub mod lifecycle;
pub mod shared;
pub mod transfer;

const MAX_JSON_BYTES: usize = 16 * 1024;

/// An event delivered by the iarsee host.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Event {
    Open,
    /// A saved snapshot for this app and scope, delivered once before Open.
    Restore {
        state: String,
    },
    Command {
        input: String,
    },
    Action {
        label: String,
    },
    Chat {
        nick: String,
        text: String,
        highlight: bool,
    },
    /// A new ordinary channel message addressed to this package with
    /// `!<package-id> [args]`, delivered with the v3 `channel.commands` grant.
    /// `input` contains only the arguments and is empty when none were supplied.
    Request {
        nick: String,
        input: String,
    },
    /// An anonymous event delivered with the v3 `channel.activity` grant.
    /// `kind` is `join`, `part`, `kick`, `topic`, `message`, or `action`.
    Activity {
        kind: String,
    },
    Gap {
        missed: u64,
    },
}

/// The panel contents and an optional draft to place in the IRC input box.
///
/// The host accepts up to eight lines of 256 characters each. A draft may
/// contain up to 350 UTF-8 bytes, with no control characters or leading slash.
/// Drafts are only allowed in response to [`Event::Command`] and
/// [`Event::Action`] with the `channel.draft` grant.
#[derive(Default, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct View {
    pub lines: Vec<String>,
    pub draft: Option<String>,
}

impl View {
    /// Start with an empty panel and no draft.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a line to the panel.
    pub fn line(mut self, line: impl Into<String>) -> Self {
        self.lines.push(line.into());
        self
    }

    /// Set the draft text without sending it.
    pub fn draft(mut self, draft: impl Into<String>) -> Self {
        self.draft = Some(draft.into());
        self
    }
}

/// Handle events in order, flushing one compact JSON reply per event.
///
/// This returns on EOF or on a framing, JSON, or I/O error. Keep stdout
/// reserved for protocol replies; write diagnostics to stderr.
pub fn serve(handler: impl FnMut(Event) -> View) -> io::Result<()> {
    serve_io(io::stdin().lock(), io::stdout().lock(), handler)
}

fn serve_io(
    mut input: impl BufRead,
    mut output: impl Write,
    mut handler: impl FnMut(Event) -> View,
) -> io::Result<()> {
    let mut request = Vec::new();
    loop {
        request.clear();
        let count = (&mut input)
            .take((MAX_JSON_BYTES + 2) as u64)
            .read_until(b'\n', &mut request)?;
        if count == 0 {
            return Ok(());
        }
        if count > MAX_JSON_BYTES + 1 || request.pop() != Some(b'\n') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request must be LF-terminated and at most 16 KiB of JSON",
            ));
        }

        let event = serde_json::from_slice(&request).map_err(io::Error::other)?;
        let mut reply = serde_json::to_vec(&handler(event)).map_err(io::Error::other)?;
        if reply.len() > MAX_JSON_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "reply exceeds 16 KiB of JSON",
            ));
        }
        reply.push(b'\n');
        output.write_all(&reply)?;
        output.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn event_wire_shapes() {
        for (event, wire) in [
            (Event::Open, json!({"type": "open"})),
            (
                Event::Restore { state: "42".into() },
                json!({"type":"restore","state":"42"}),
            ),
            (
                Event::Command {
                    input: "status".into(),
                },
                json!({"type": "command", "input": "status"}),
            ),
            (
                Event::Action {
                    label: "Share".into(),
                },
                json!({"type": "action", "label": "Share"}),
            ),
            (
                Event::Chat {
                    nick: "ada".into(),
                    text: "vote A".into(),
                    highlight: true,
                },
                json!({"type": "chat", "nick": "ada", "text": "vote A", "highlight": true}),
            ),
            (
                Event::Request {
                    nick: "ada".into(),
                    input: "vote A".into(),
                },
                json!({"type": "request", "nick": "ada", "input": "vote A"}),
            ),
            (
                Event::Request {
                    nick: "ada".into(),
                    input: String::new(),
                },
                json!({"type": "request", "nick": "ada", "input": ""}),
            ),
            (
                Event::Activity {
                    kind: "join".into(),
                },
                json!({"type": "activity", "kind": "join"}),
            ),
            (
                Event::Gap { missed: 3 },
                json!({"type": "gap", "missed": 3}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&event).unwrap(), wire);
            assert_eq!(serde_json::from_value::<Event>(wire).unwrap(), event);
        }
    }
}
