# iarsee plugin ecosystem: design recommendations

**Make iarsee a host for applications that work at three levels:** a local tool, an IRC-compatible activity anyone can participate in, and an optional [trusted peer session](PEERS.md). Keep the same UI and plugin API across transports. IRC remains useful even when only one participant has iarsee installed.

**0.1.2 implementation:** The v1 [Lab observer](plugins/iarsee.wit) and v2
[local command app](plugins/command.wit) share a host supervisor. Each enabled
Wasm plugin runs in its own helper process. V3 [channel apps](plugins/app.wit)
get separate host event queues; native v3 apps use the same events over
[JSON Lines](sdk/README.md). The [plugin guide](plugins/README.md) is the
current contract. Beacon and Duet use their own native code.

**Tailcat development build:** [Paired apps](demos/ready-board/README.md)
use local declarative JSON and a host-rendered view. The host binds a round
to a verified contact and a digest of the versioned definition. A peer can
only choose a valid action for the current turn. See [consent, limits and
design references](PEERS.md). Native and Wasm package APIs remain unchanged.

| First-party precedent | What iarsee should take, and the tradeoff |
| --- | --- |
| **VS Code:** [`contributes`](https://code.visualstudio.com/api/references/contribution-points) declares commands, menus, keybindings, settings and views in the manifest; [activation](https://code.visualstudio.com/api/references/activation-events) loads code on demand. Since 1.74, contributed commands and views imply their own activation triggers. | Index metadata without instantiating guests. Activate an enabled plugin on first command, panel open, or matching authorized event. Cold starts need a deadline and loading state; avoid startup-wide activation. |
| **WeeChat:** its [IRC signals](https://weechat.org/files/doc/stable/weechat_plugin_api.en.html#hook_signal_xxx_irc_in_yyy) distinguish `irc_in` before IRC processing (can consume the message) from `irc_in2` afterward. Its [IRC modifiers](https://weechat.org/files/doc/stable/weechat_plugin_api.en.html#hook_modifier_irc_in_xxx) return replacement strings; `irc_in2` there means after charset decoding, a different boundary. | Publish typed observations after iarsee updates session state. Separate presentation annotations from protocol mutation: synchronous rewrite chains introduce ordering dependencies, can hide traffic and put guest latency on the IRC path. Start with annotations and draft suggestions. |
| **Zed:** [TOML and static assets](https://zed.dev/docs/extensions/developing-extensions) cover themes and snippets without executable code; procedural extensions compile to Wasm. Its [capability settings](https://zed.dev/docs/extensions/capabilities) can narrow operations by parameters such as download host/path, returning an error on denial. | Allow data-only packages and make permission scope part of each operation. Narrow interfaces require more host work but make grants understandable and revocable. |
| **Wasmtime:** [WIT worlds and interfaces](https://component-model.bytecodealliance.org/design/wit.html) declare typed contracts. The [component linker](https://docs.wasmtime.dev/api/wasmtime/component/struct.Linker.html#names-and-semver) can resolve compatible import names in either direction, assuming a published interface’s shape stays fixed. | Use named, versioned interfaces and [generated bindings](https://docs.wasmtime.dev/api/wasmtime/component/macro.bindgen.html). Linker matching is not API negotiation or permission checking; preflight the actual component and test supported combinations. |

## 0.1.2 security decisions

Treat every network message as untrusted input, even when the sender has a
familiar nickname. The host owns the connection, access review and composer.
The app computes a view. A remote user can change a quiz count by typing
`!quiz B`; they cannot invoke an app button or send a draft. An explicitly
granted app such as FAQ can answer an addressed request publicly in its
single granted channel, subject to host validation and a cooldown.

| Boundary | Evidence and implementation |
| --- | --- |
| Wasm imports | [Wasmtime security](https://docs.wasmtime.dev/security.html) describes external access through explicit imports. iarsee uses an empty component linker, no WASI, and no precompiled guest artifacts. Plugins get no host functions for files, sockets, clipboard, environment, process launch or raw IRC. |
| Runtime maintenance | [Wasmtime release policy](https://docs.wasmtime.dev/stability-release.html) gives LTS majors two years of maintenance. 0.1.2 uses Wasmtime 48 LTS. Keep the lockfile current within the supported line and run the component tests before distributing an update. |
| Resource limits | [Store limits](https://docs.rs/wasmtime/48.0.12/wasmtime/struct.StoreLimitsBuilder.html) apply per memory and table. Limit each store to one memory, two tables of up to 1,024 elements each, eight core instances and a 256 KiB Wasm stack. Set [fuel](https://docs.wasmtime.dev/examples-interrupting-wasm.html) before instantiation and each invocation. Fuel does not bound compilation, host memory, or wall time. |
| Wasm process boundary | Supply component bytes only after the helper is in a one-process, 512 MiB kill-on-close Windows job. The helper parses and compiles the bytes, with ten seconds for startup and three seconds per event. It is a separate process with resource limits, not an AppContainer. |
| IRC data minimization | Check the original wire target and [batch tag](https://ircv3.net/specs/extensions/batch) before using rendered events. Separate anonymous activity, addressed requests and ordinary chat, and bind channel grants to one connection and buffer. An activity observer can still infer timing and volume. A bouncer replaying untagged lines can make them indistinguishable from live input. |
| Outbound text and storage | A reviewed draft is distinct from `@reply`, which can send plain text only on an addressed `request` with `channel.reply`, at most once per ten seconds per instance. The host rechecks the original channel before sending. `@save` allows one 1 KiB local snapshot on `command` or `action` with `app.storage`; matching state is restored before `open`, keyed by package ID, component digest and scope. There is no guest path or general storage API. |
| Backpressure and revocation | Use [bounded Tokio mailboxes](https://docs.rs/tokio/latest/tokio/sync/mpsc/) with space for local actions. Record gaps, stop queued delivery on revocation and discard late results. An in-flight operation can finish; data already delivered cannot be recalled. |
| Native Windows process boundary | Start a reviewed absolute image, recheck its SHA-256, inherit only protocol stdio and provide a minimal constructed environment. The launcher assigns a [kill-on-close job](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) at process creation. `--isolated-app` verifies a capability-free [AppContainer](https://learn.microsoft.com/en-us/windows/win32/secauthz/appcontainer-isolation) token, rejects loopback exemptions and blocks child processes (one process, 256 MiB, 20% CPU cap). `--native-app` retains user access and permits up to eight job processes (512 MiB, 50% CPU cap). See the [SDK launcher notes](sdk/README.md#native-launch-modes) for ACL and protocol limits. |
| Package identity and reload | [Sign local releases](PACKAGES.md) using Ed25519 over the manifest and component hashes. Require an explicit publisher key, pin it separately, and stage same-publisher replacement. Verification is independent of permission and launch approval. `/plugin reload` and the opt-in development watcher `--watch-plugins` both expire all grants before the new catalog is used. |

### What to test before changing a grant

1. Run `cargo test --locked plugins::` for sandbox limits, missing imports,
   overload, cancellation, framing, native file identity, signed updates and
   draft checks.
2. Run `cargo test --locked workspace::tests` for simultaneous quiz and
   traffic subscriptions, unrelated channels, private and status messages,
   batches, local echoes, KICK/PART and an empty outbound queue.
3. In a clean Windows folder, check native paths in both launcher modes,
   termination on disable, changed-file rejection and grant expiry on rescan.
   In the Lab, check FAQ rate limiting and Studio restore before open. Verify
   that revocation removes pending outbound text. Use synthetic fixtures.

### Remaining work

The native launcher checks the reviewed executable, without authenticating
adjacent DLLs. Job limits contain resources and terminate job members; they
do not remove the user permissions of `--native-app`. AppContainer access
still depends on Windows ACLs and firewall policy. The Wasm helper limits
resource use and keeps compilation out of the desktop process, but a Windows
job is not an OS capability sandbox. Prefer a reviewed Wasm component for
extensions that need only the host API.

## Proposed extensions to the current API

1. **Commands and panels.** Add manifest contributions for namespaced command IDs, help, typed arguments/completion, palette and context-menu placement, suggested keybindings, settings and panel descriptors. Route slash commands and UI actions through the same host dispatcher; reserve built-in names and let users choose aliases. Use host-owned context predicates such as buffer kind or connection state for visibility, then authorize again at invocation. Render bounded text/list/table/form models with native controls, theme tokens and keyboard focus. Route actions back as typed commands. The smaller surface gives up arbitrary layouts in exchange for consistent accessibility and validation.
2. **Grants.** Default deny; distinguish live chat, membership, replay/history, private messages, plugin-local storage and IRC send. Scope grants per plugin to stable network/buffer IDs, filter before queueing and recheck at delivery and on every host call. Use explicit send targets, host validation and throttling; separate user-triggered sends from background automation. Keep credentials out of events and avoid ambient WASI, raw sockets and raw IRC commands. On revocation, purge pending data and invalidate outstanding work.
3. **Recoverable streams.** Deliver ordered batches per subscription, with opaque cursors, event IDs and live/replay provenance. Use per-plugin bounded mailboxes and a separate control lane for commands, disable and cancellation. Coalesce replaceable presence updates; signal gaps on overflow. Resume within authorized retention or return `reset-required`; pair a snapshot with its high-water cursor to avoid missing updates between snapshot and subscribe. Document that replay can duplicate events and may be unavailable. Keep history replay from triggering live sends or notifications.
4. **Cancellation and quotas.** Keep fuel for deterministic guest computation budgets; use [Wasmtime epoch interruption](https://docs.wasmtime.dev/examples-interrupting-wasm.html) for lower-overhead, approximate guest deadlines. Host I/O needs its own cancellable deadline; guest interruption cannot undo a committed send. Bound compilation separately, cap per-plugin memory, queues, storage, in-flight calls and output/send rate, and schedule plugins fairly. Cancel on disable/reload, discard stale results, and show quota, gap and trap reasons in plugin diagnostics.
5. **SDK and migration.** Build on the versioned WIT and manual local install/reload loop with starter projects, generated bindings, offline transcript fixtures, and per-plugin logs. Follow [Zed’s dev install and compatibility matrix](https://github.com/zed-industries/zed/tree/main/crates/extension_api#compatible-zed-versions). Keep manifest schema, API compatibility, package release and saved-state versions separate. Explore explicit snapshot migrations between component digests and test restoring matching prior state.

**Next experiment: a poll that survives reconnection.** Today's [poll](sdk/examples/poll.rs) keys in-memory votes by ASCII-lowercased nick. Nick changes and missed events can skew the result. Evaluate [account-tag](https://ircv3.net/specs/extensions/account-tag) for attribution and [message IDs](https://ircv3.net/specs/extensions/message-ids) for deduplication. Treat [IRCv3 batches](https://ircv3.net/specs/extensions/batch) as grouping and [draft history](https://ircv3.net/specs/extensions/chathistory) as optional backfill. On servers without those features, show partial results and keep ordinary chat usable.

## How to extend a channel without breaking other clients

| App | Useful on ordinary IRC | Extra iarsee experience |
|---|---|---|
| Poll | Host announces a poll; anyone replies `vote A` or `vote B`. Host reviews a summary. | Native counts today; explicit close and private sharing are ideas for later. |
| Project board | Agreed short text commands create and claim tasks. | Filtered columns and history; trusted partners can exchange private draft edits. |
| Tabletop session | A bot posts moves and turn summaries. | A local board renders structured moves. Two verified contacts can exchange private game state. |

**Transport contract:** negotiate [message-tags](https://ircv3.net/specs/extensions/message-tags) per connection. When available, use a vendor-prefixed client-only tag under a domain the project controls to associate a human-readable message with an app protocol and event ID. Reserve `TAGMSG` for disposable hints. Tags can be forged, filtered or absent from history. Avoid large payloads, binary blobs, relay addresses, or secrets on IRC. Choose a local-only or ordinary-text fallback on every server. Send nothing unless that specific app and target have a grant.

**Two independent permission checks:** a contact is permission to offer a session; a plugin capability is permission to perform a specific operation. Even when both are trusted, forwarding channel content to a peer requires a separate, visible export grant. The initial peer mode should accept only explicit local input. Drop all guest handles on unload. Reserve host transport adapters for separate host releases; installing a signed native app cannot register a transport or authorize itself to run.
