# Apps and plugins in iarsee

Start iarsee with the project root as its working directory. iarsee discovers
`plugins/<id>/plugin.toml` on startup and starts with every plugin disabled.
Use `/demos` to browse installed examples and `/plugin` for all packages.
The portable build includes three Wasm components and three optional native
examples. From source, the three Wasm examples work without any extra builds.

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
| `channel.draft` | An optional draft in response to a command or button click. The host checks the grant, selected channel, current suggestion and empty composer again on insertion. |

One running instance can have one channel grant (a `#` or `&` channel on a
specific connection). Changing tabs leaves the grant on its original channel.
Closing the buffer, your PART or KICK, disconnecting, replacing the connection
or disabling the app revokes it. To move it, disable and grant again. Escape
closes the panel only. There is no host API for automatic sending.

| `on-event` kind | `value` | `author`, `highlight` |
| --- | --- | --- |
| `open` | Empty | Empty, false |
| `command` | Arguments after `/app <id>` | Empty, false |
| `action` | Exact manifest button label | Empty, false |
| `chat` | Up to 2,048 UTF-8 bytes | Sender nick, highlight flag |
| `gap` | Decimal count of skipped messages | Empty, false |

Return a tuple of newline-separated text and an optional draft. Views have at
most eight lines of 256 characters each. A line of up to 32 block glyphs
(`▁▂▃▄▅▆▇█`) draws a bar chart. Drafts are limited to 350 UTF-8 bytes, with
no control characters, directional overrides or initial slash. A draft is a
snapshot; request another if the counts change before you share it.

Each v3 app has its own worker and 32-slot queue. Chat leaves four slots for
interaction. After overload the app gets a gap count; there is no replay.
Wasm components have a 4 MiB file limit, 16 MiB memory limit and two million
fuel units per call. The host provides no WASI imports. Invalid replies or
traps stop the app. Restart iarsee to discover new files.

### Native apps are full-trust programs

Native `.exe` apps use the [JSON Lines protocol](../sdk/README.md) and run
with your Windows account's access to files and networking. Permissions only
control what iarsee passes through its API. Review the executable and its
location before each launch. In PowerShell, from the **extracted** folder:

```powershell
.\iarsee.exe --native-app (Resolve-Path .\plugins\spark\spark.exe).Path
```

Choose a channel, type `/demos spark` and click **Trust & run**. Press Escape
and try `/app spark 4 8 2 16 7 11`. Other clients can contribute with `sample 17`.
Repeat the flag with another absolute path to unlock a second executable.
There is no persisted approval. The protocol gives each reply three seconds.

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
Restart iarsee and review the app in the manager. Keep WIT packages separate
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

iarsee runs plugins on a worker thread with bounded queues, file sizes, guest
memory, and fuel per invocation. Bursts can drop chat events; a plugin that
traps or exhausts its budget is disabled. Restart iarsee to discover package
or manifest changes.
