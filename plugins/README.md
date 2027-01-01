# Apps and plugins in iarsee 0.1.4

Start iarsee from the project root or extracted portable folder. It scans
`plugins/<id>/plugin.toml` with all plugins disabled. Use `/demos` for examples
and `/plugin` to review packages and grants. The seven Wasm examples run from
their `.wat` files; the portable build also supplies Poll, Spark and Beacon as
optional native executables.

After adding, removing or editing files, run `/plugin reload` (or **Rescan
packages** in the plugin manager). This rescans all packages, stops running
apps and expires their grants; review and enable them again. For development,
launch with `--watch-plugins` to rescan after changes to `.toml`, `.wat`,
`.wasm`, `.exe` or `.key` files under `plugins/`. The watcher is off by
default, and its rescans also expire grants without restarting apps.
Unsigned developer folders are supported. Browse local releases in
`/catalog`, choose **Browse online** to check the marketplace, or use the
[package CLI](../PACKAGES.md). Maple is an optional
signed example with a dedicated demo key. For other publishers, verify the
full key independently before installing. The manager
labels verified publishers. Signing grants neither channel access nor native
launch approval.

## Choose the smallest grant

The development build also has a separate [paired app format](../demos/ready-board/README.md).
Open `/peerapps` to preview a local JSON definition, then pair through
`/peers` for a live round. Both people must approve identical definitions.
The host exchanges only bounded actions. Plugin package permissions, native
launch approval and IRC channel access confer no peer access. End a round
in **Paired apps**; `/plugin reload` only manages the package system.

| Goal | Example | Data the app needs |
| --- | --- | --- |
| Keep a personal count | `/app tally A` | Only your local input and button clicks |
| Count activity | `/demos traffic` | Event types, without names or message bodies |
| Run a shared quiz | `/demos quiz` | The author and arguments of `!quiz` requests, plus reviewed drafts |
| Answer common questions | `/demos faq` | Addressed `!faq` requests and permission for public automatic replies |
| Try widgets and saved state | `/demos studio` | Anonymous activity and one local snapshot |
| Highlight or chart ordinary conversation | `/demos pulse` or `/demos spark` | New chat in the selected channel |
| Prepare text from a separate tool | `/demos beacon` | Reviewed drafts; no IRC subscription |

Try **Channel trivia** in the offline Lab. Open `/demos quiz`, allow access,
then choose **Ask**. The question becomes a draft. Insert it, send it and try
`!quiz B` in the channel. Open `/app quiz` and choose **Reveal**. **Next**
starts another round. The quiz counts responses, including repeats. On a
real network, anyone using an ordinary IRC client can play. The question and
replies are public channel messages. Never put secrets in them.

Try **Room traffic** in the same channel. Send a line and `/me waves`, then
use `/app traffic`. The two counters advance separately. On a live network
the panel also counts joins, parts, kicks and topic changes. It doesn't
receive a user list, nicknames, reasons or topics. Each counter stops at 999.
**Reset** clears the app's totals; the host keeps a session-wide loss count.

Try **Channel FAQ** in the offline Lab. Open `/demos faq` and choose **Allow
automatic replies**, then send `!faq join` in that channel. The answer is
public and normally goes out without a composer review. Try **Pause** to stop
answers or disable the app to revoke its grant. **Signal studio** (`/demos
studio`) shows [interactive widgets](../WIDGETS.md); choose a scene and submit
a note, then disable it and re-enable it in the same channel to see what was saved.

## Try a channel app (manifest v3)

1. Choose **#lounge** in iarsee Lab. Type `/demos pulse`. Check the channel,
   permissions and runtime, then click **Allow & open**.
2. Press Escape, type `hello` and press Enter. Open `/app pulse`. The first
   count should read `001`. Earlier conversation is outside the grant.
3. Click **Share**, review the draft, then choose **Insert into composer**.
   You can edit it or discard it. Pressing Enter in chat is a separate step.
4. Run `/plugin disable pulse` to clear the grant and the counters.

The [Pulse manifest](pulse/plugin.toml), [component](pulse/pulse.wat) and
[WIT world](app.wit) are a complete example. Keep the v2 ID, title and action
rules below, except v3 supports five actions. Use `version = 3` with an
array containing zero or more of:

| Permission | What the host supplies |
| --- | --- |
| `channel.read` | New ordinary channel chat, including local echoes, with nick, text and highlight flag. No DMs, actions, notices, stored history or batch-tagged traffic. |
| `channel.commands` | Only new ordinary channel messages starting with the exact lowercase `!<id>` followed by a space or the end of the line. Receives author and arguments. Mutually exclusive with `channel.read`. |
| `channel.activity` | One event type: `message`, `action`, `join`, `part`, `kick` or `topic`. No message text, nick, or channel identifiers in the payload. |
| `channel.draft` | An optional draft in response to a command or button click. The host checks the grant, selected channel, current suggestion and empty composer again on insertion. |
| `channel.reply` | Public plain-text automatic replies to `request` events in the granted channel. Requires `channel.commands`. |
| `app.storage` | One small host-managed local snapshot; this permission alone does not require a channel. |

One running instance can have one channel grant (a `#` or `&` channel on a
specific connection). Live networks require a confirmed self-JOIN. Changing tabs leaves the grant on its original channel.
Closing the buffer, your PART or KICK, disconnecting, replacing the connection
or disabling the app revokes it. To move it, disable and grant again. Escape
closes the panel only. Use **Stop all channel apps** in `/plugin` to revoke
every v3 channel grant across all networks while leaving local tools alone.
V3 apps with no channel permissions can run as local tools. An app cannot pick
a reply destination, send raw IRC, or send unsolicited chat through the host.

| `on-event` kind | `value` | `author`, `highlight` |
| --- | --- | --- |
| `restore` | Matching saved snapshot, when present; delivered before the initial `open` | Empty, false |
| `open` | Empty | Empty, false |
| `command` | Nonempty arguments after `/app <id>`, or a table/form interaction | Empty, false |
| `action` | Exact manifest button label | Empty, false |
| `chat` | Up to 2,048 UTF-8 bytes | Sender nick, highlight flag |
| `request` | Arguments after `!<id>` with initial spaces stripped, or empty | Sender nick, false |
| `activity` | One of the six event types above | Empty, false |
| `gap` | Decimal count of skipped events | Empty, false |

Requests with controls, directional overrides or more than 2,048 argument
bytes are ignored. The request and activity streams exclude private messages,
status-prefixed and multi-target sends, notices and IRCv3 batches. Only
`action` and `command` can produce a draft. An `activity` whose value is
`action` means an IRC `/me` message; it is never a button click.

Return a tuple of newline-separated text and an optional draft, together at most
16 KiB. The visible panel accepts up to eight lines of 256 characters each.
A line of up to 32 block glyphs
(`▁▂▃▄▅▆▇█`) draws a bar chart. Drafts are limited to 350 UTF-8 bytes, with
no control characters, directional formatting characters or slash after
leading whitespace. A draft must contain non-whitespace text. Review and send
it yourself; observations and gap notifications do not replace it.

Two v3 text directives use a space after the name. Each can appear at most
once in a response and is removed before the visible panel is validated.
Invalid or unauthorized directives stop the app.

- `@save STATE` requires `app.storage` and a local `command` or `action`.
  `STATE` is at most 1,024 UTF-8 bytes with no controls or directional
  formatting characters. The single local slot belongs to the package ID and
  restores only for the same component SHA-256 and network/channel (or local
  scope). Saving from another scope replaces the slot; disabling or reloading
  does not erase it. No guest-supplied file paths are accepted.
- `@reply TEXT` requires `channel.reply` and a `request` event. `TEXT` is
  1–300 UTF-8 bytes, already trimmed, with no controls or directional formatting
  characters and no initial `/`, `!` or `.`. The host rechecks the granted
  channel and sends there even when another tab is selected. One reply can be
  pending per running instance, at most one accepted per ten seconds. Replies
  during the cooldown or while one is pending are dropped. In the
  offline Lab, replies appear locally.

Discovery scans up to 64 entries and accepts up to 16 packages. Manifests are
limited to 4 KiB. Up to eight v3 apps can run at once. Each has a 32-slot queue. IRC
events leave four slots for interaction. After overload the app gets a
gap count; there is no replay. `/plugin` reports missed events and why an
app stopped. A successful restart clears the error. Wasm v3 components
have a 4 MiB file limit, one linear memory up to 16 MiB and two million fuel
units for instantiation and per call. All Wasm versions use an empty linker
(no WASI or host imports) and a separate helper per enabled plugin.
Windows uses a one-process, 512 MiB kill-on-close job. See
[Unix workers and native launchers](../UNIX-WORKERS.md) for Linux and macOS
resource and teardown policies. All platforms allow ten seconds
for startup and three seconds per event. Invalid replies, timeouts and traps
stop the app.
See the [security rationale and test plan](../PLUGIN-RESEARCH.md).

### Launch a native app on Windows

Native v3 `.exe` apps use the [JSON Lines protocol](../sdk/README.md).
They are locked unless the host is started with an explicit absolute path for
each executable. In PowerShell, from the extracted folder:

```powershell
.\iarsee.exe --isolated-app (Resolve-Path .\plugins\spark\spark.exe).Path
```

Choose a channel, type `/demos spark` and click **Run isolated**. Press Escape
and try `/app spark 4 8 2 16 7 11`; others can contribute with `sample 17`.
For a trusted tool that needs user-level files or networking (such as the
Beacon loopback demo), explicitly use `--native-app` and **Trust & run**.
Repeat a flag/path pair for each app. Neither mode saves approval between
launches. Review the file path and both halves of the displayed SHA-256; the
host rechecks the executable (128 MiB maximum) at launch. See the
[SDK launcher notes](../sdk/README.md#native-launch-modes) for job limits,
AppContainer ACLs and limitations.

## Offline observer walkthrough

1. Run `/plugin list`.
2. Run `/plugin enable message-counter`.
3. After the enable notice, enter five chat messages in an iarsee Lab `#` channel.
   The counter emits a local notice for every five messages it receives.
4. Run `/plugin disable message-counter` to stop it. Enabling it again starts
   with a fresh counter.

## Local command apps (manifest v2)

Open `/plugin`, enable **Quick tally**, then click **Open**. Try the A, B and
Reset buttons or type `/app tally A`. The same app appears under **Ctrl+K**.
Counts are local to this instance and reset when disabled. App invocations
are omitted from composer recall. No action sends anything to IRC.

To author another app, use [tally/plugin.toml](tally/plugin.toml) and
[tally/tally.wat](tally/tally.wat) as a working example. Create a folder named
after the new ID and implement the [local-command world](command.wit) with a
Wasm component toolchain. Point `component` at its `.wasm` or `.wat` file.
Run `/plugin reload` and review the app in the manager. Keep WIT packages separate
when generating bindings. The manifest version and WIT package version are independent.

- V2 requires `permissions = []`, a printable ASCII title (1–40 bytes), and
  optionally up to four unique printable ASCII action labels (1–12 bytes each).
  Package IDs use lowercase ASCII letters, digits, `_` and `-` and begin with
  a letter or digit. Names are limited to 40 bytes before the extension.
- `on-command(input)` receives an empty string when opened, the user's argument
  string, or a clicked label. Input is limited to 2,048 bytes without controls.
  Return plain text: up to six displayed lines, 256 characters per line. The first
  line is prominent. The host owns button layout, permissions and window chrome.
- Apps have no chat subscriptions or host imports. Use no WASI. Keep the
  component under 256 KiB, memory within 2 MiB and execution within 50,000 fuel
  units per call. A full language runtime may exceed these prototype limits.

## Demo chat observers (manifest v1)

Use the bundled `plugin.toml` as a template. Schema version 1 requires an `id`
matching the directory name and a component filename in the same directory
(`.wasm` or `.wat`). The package exports the `on-message` handler in
[`iarsee.wit`](iarsee.wit).

For version 1, `/plugin enable <id>` grants `demo.channel-chat` until the plugin is disabled
or iarsee exits. The permission exposes the channel name, sender nick, message
text (up to 2,048 UTF-8 bytes), and highlight flag for new chat in built-in
offline Demo `#` channels. Live networks, private conversations, status
buffers, history, and non-chat events are excluded. No host imports are
provided: there is no WASI, filesystem, network, or IRC send API. The handler
may return one short, plain-text UI notice.

V1 and v2 share a host supervisor and a bounded 32-slot work queue; each guest
has its own Wasm helper process. V1 uses the same component, memory and fuel
limits as v2. Bursts can drop chat events; a plugin that traps or exhausts its
budget is disabled.
