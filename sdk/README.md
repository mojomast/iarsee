# iarsee native plugin SDK

`iarsee-sdk` is a standalone Rust crate for native iarsee plugins. From a
neighboring crate, add `iarsee-sdk = { path = "../sdk" }` to `[dependencies]`.
Use `serve` with a closure that can keep state between events:

```rust
use iarsee_sdk::{View, serve};

fn main() -> std::io::Result<()> {
    let mut events = 0;
    serve(|_event| {
        events += 1;
        View::new().line(format!("Events received: {events}"))
    })
}
```

## Protocol

Read UTF-8 JSON events from stdin and write exactly one compact JSON `View` per
event to stdout. Each message ends with LF, and each JSON payload is at most
16 KiB, excluding the LF. `serve` handles framing and flushes every reply.
The desktop host discards stderr and gives a native app three seconds per
reply. Keep stdout exclusively for the protocol. The event shapes are:

```jsonl
{"type":"open"}
{"type":"command","input":"Where should we eat?"}
{"type":"action","label":"Results"}
{"type":"chat","nick":"ada","text":"vote A","highlight":false}
{"type":"gap","missed":3}
```

A view has `lines` (up to eight lines of at most 256 characters each) and
`draft` (optional, up to 350 UTF-8 bytes, with no control characters or leading
slash). `View::new().line("…").draft("…")` builds a view. Example reply:

```json
{"lines":["Where should we eat?","A: 1   B: 0"],"draft":null}
```

## Build and try the channel poll

From the project root on Windows:

```powershell
cargo build --release --manifest-path sdk/Cargo.toml --example poll --target-dir target/sdk
```

1. Copy `target/sdk/release/examples/poll.exe` to `plugins/poll/poll.exe` and
   copy `sdk/poll.toml` to `plugins/poll/plugin.toml`.
2. Launch `iarsee.exe --native-app "<absolute path of poll.exe>"`, using the
   absolute path to the installed executable.
3. Select a channel and run `/demos poll`. Review which channel it can read
   and click **Trust & run**. Press Escape to return to chat.
4. Run `/app poll` to open the panel. Run `/app poll <question>` to set a new
   question and clear votes. Channel messages `vote A` and `vote B` count
   once per nick; a new vote replaces the previous one.

On Linux, build with `cargo build --release --manifest-path sdk/Cargo.toml --example poll`,
copy `sdk/target/release/examples/poll` to `~/.local/share/iarsee/plugins/poll/poll`
alongside `sdk/poll.toml` as `plugin.toml`, and launch
`iarsee --native-app /abs/path/to/poll`.

The **A** and **B** actions preview vote text, **Results** drafts
a plain-text summary, and **Reset** clears the tally. The panel reports missed
chat events when the host sends a gap notification. The example keeps its
state in memory and uses no files or networking.

Native plugins are disabled by default and run with full trust on your PC.
The channel grant controls what iarsee passes to the plugin. Drafts are never
sent automatically; review them and send them yourself.

`channel.draft` authorizes suggestions on `command` and `action` only.
**Insert into composer** requires an empty input in the original channel.
The [host contract](../plugins/README.md) covers limits and revocation.
See the [Spark port](spark/README.md), [Rust Tailcat loopback example](beacon/README.md)
and [Go peer experiment](../demos/duet/README.md) for other implementations.
