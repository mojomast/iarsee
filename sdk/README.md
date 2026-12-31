# iarsee 0.1.2 native plugin SDK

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
{"type":"restore","state":"saved state"}
{"type":"open"}
{"type":"command","input":"Where should we eat?"}
{"type":"action","label":"Results"}
{"type":"chat","nick":"ada","text":"vote A","highlight":false}
{"type":"request","nick":"ada","input":"vote A"}
{"type":"activity","kind":"join"}
{"type":"gap","missed":3}
```

`restore` arrives once before the initial `open` if a matching
`app.storage` snapshot exists. `open`, `command` and `action` are local
events. A table selection or form submission arrives as `command`.
Observations require opt-in permissions in a v3 manifest:

- `channel.read` delivers ordinary new `chat` with nick, text and highlight
  in the granted channel; there is no history or DM access.
- `channel.commands` delivers `request` only for new ordinary channel chat
  addressed to this plugin with the exact lowercase `!<package-id> [args]`.
  `nick` is the author;
  `input` contains the arguments without the command prefix, or `""` if there
  are no arguments. The host rejects manifests that combine `channel.commands`
  and `channel.read` to prevent duplicate delivery.
- `channel.activity` delivers anonymous `activity` with only a `kind`: `join`,
  `part`, `kick`, `topic`, `message`, or `action`.

A view has `lines` (up to eight visible lines of at most 256 characters
each) and `draft` (optional). A draft requires `channel.draft` and a
`command` or `action` event. It must be nonblank, at most 350 UTF-8 bytes,
with no controls, directional formatting characters or slash after leading
whitespace. **Insert into composer** requires an empty input in the original
channel, and the user sends the draft manually.
`View::new().line("…").draft("…")` builds a view. Example response:

```json
{"lines":["Where should we eat?","A: 1   B: 0"],"draft":null}
```

Use `.line("@save STATE")` once in a `command` or `action` response when
granted `app.storage`. `STATE` is at most 1,024 UTF-8 bytes, with no controls
or directional formatting characters. The host maintains one local slot per
package ID and restores it only for the same component digest and scope.
Use `.line("@reply TEXT")` once in a `request` response when granted
`channel.reply`, which also requires `channel.commands`. `TEXT` must be
trimmed, 1–300 UTF-8 bytes, and free of controls, directional formatting
characters and an initial `/`, `!` or `.`. With that grant the host can
send a public reply in the original channel without review: one pending
reply per instance and at most one accepted every ten seconds. Excess
replies are dropped. The two directives are removed from the panel.

## Native launch modes

Pass one flag and an exact absolute `.exe` path per app, then review its
runtime, file SHA-256, and any channel grant in `/plugin` or `/demos`.
Approval is for this host launch; a [signed package](../PACKAGES.md) still
requires the flag and review. The host checks the executable again before
launch. It does not verify adjacent DLLs.

| Flag | Windows boundary | Job limits |
| --- | --- | --- |
| `--isolated-app` | Capability-free AppContainer, no child processes; choose **Run isolated** | 1 process, 256 MiB job memory, 20% CPU hard cap |
| `--native-app` | Runs with your Windows user access to files and networking; choose **Trust & run** | 8 processes including the app, 512 MiB job memory, 50% CPU hard cap |

Both modes run inside a kill-on-close Windows job and use only the protocol
stdio handles, with stderr discarded. The launcher constructs an environment
with `SystemRoot` and `WINDIR`; isolated apps also get `LOCALAPPDATA` pointing
to their per-user AppContainer profile, keyed by the executable's path.
Channel grants filter what iarsee passes to the app; they do not restrict
what a full-trust program can do with its own OS access.

For isolated apps use an ordinary local NTFS folder. The executable, any
DLLs it needs, and the working path must be readable or traversable by the
AppContainer as appropriate. If Windows denies launch, check read/execute
and traversal ACLs for the reported AppContainer SID on the required paths.
The launcher supplies no network capabilities and refuses profiles with a
Windows loopback exemption; OS ACLs and firewall policy determine effective
access. There is no fallback from AppContainer to full trust. Tools that
require loopback, such as Beacon, need the explicit full-trust mode.

## Build and try the channel poll

From the project root on Windows:

```powershell
cargo build --release --manifest-path sdk/Cargo.toml --example poll --target-dir target/sdk
```

1. Copy `target/sdk/release/examples/poll.exe` to `plugins/poll/poll.exe` and
   copy `sdk/poll.toml` to `plugins/poll/plugin.toml`.
2. Launch `iarsee.exe --isolated-app "<absolute path of poll.exe>"`, using the
   absolute path to the installed executable.
3. Select a channel and run `/demos poll`. Review which channel it can read
   and click **Run isolated**. Press Escape to return to chat.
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

Run `/plugin reload` after changing a manifest or rebuilding an executable.
This expires all current grants; review the new digest and re-enable the app.
Relaunch iarsee if the executable path or launch mode changes. The
[host contract](../plugins/README.md) covers scope, queues and revocation.
For reference implementations of `@save` and `@reply` see the
[Studio](../plugins/studio/studio.wat) and [FAQ](../plugins/faq/faq.wat) components.
See the [Spark port](spark/README.md), [Rust Tailcat loopback example](beacon/README.md)
and [Go peer experiment](../demos/duet/README.md) for other implementations.
