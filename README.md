<p align="center">
  <img src="assets/iarsee.png" width="184" alt="iarsee">
</p>

<h1 align="center">iarsee</h1>

<p align="center">
  A Windows-first IRC client written in Rust.<br>
  Two conversations side by side, hand-drawn pixel type, and apps that work through ordinary chat.
</p>

<p align="center">
  <strong>0.1.0 preview · Genesis</strong><br>
  <a href="https://github.com/mojomast/iarsee/releases/tag/v0.1.0-preview">Download for Windows x64</a> ·
  <a href="GUIDE.md">User guide</a> ·
  <a href="plugins/README.md">Build an app</a> ·
  <a href="PLAN.md">Roadmap</a>
</p>

![Two channels in iarsee Lab, with separate timelines, a shared composer and a member list](docs/screenshots/split.png)

**iarsee** (say the letters “I R C”) starts with the parts of classic IRC that reward muscle memory: slash commands, aliases, a switchbar and movable conversations. Keep a busy channel open while you answer a question in another. Click a header to change where you’re typing. Your unfinished reply stays with its channel.

The second idea is that a room can run a little application together. One person opens a poll in iarsee. Anyone in the channel can type `vote B` from their usual IRC client. The person running the poll sees the count change and can share the result as a plain message. Everyone can participate even if only one person has the app.

## Try it in a minute

1. Download the **[Genesis portable ZIP](https://github.com/mojomast/iarsee/releases/download/v0.1.0-preview/iarsee-0.1.0-preview-Genesis.zip)** and extract it to a writable folder. Run `iarsee.exe` next to `themes` and `plugins`. This is an unsigned preview. A SHA-256 checksum is on the release page.
2. Stay in **iarsee Lab**, the offline workspace. Type `/split` to see two channels, then `/float` to move and resize the second one. Use **Ctrl+K** to jump between conversations and commands.
3. In **#lounge**, enter `/demos pulse`. Review the permission and choose **Allow & open**. Press Escape, send a line, then type `/app pulse` to see the count. **Share** prepares a draft for you to review.
4. To use a real network, press **Ctrl+N**, enter the server and your nickname, and leave TLS on. After registration, type `/join #channel`. Use `/demo` to switch back to the Lab; `/disconnect` ends the active connection.

No network connection, chat logging or plugin activation happens on first launch. The Lab conversations in these screenshots are fictional.

## The workspace

| [Single channel](docs/screenshots/workspace.png) | [Floating conversation](docs/screenshots/floating.png) |
| --- | --- |
| ![The lounge, including its sunset banner, nickname portraits and channel switchbar](docs/screenshots/workspace.png) | ![A movable Rust conversation above the lounge](docs/screenshots/floating.png) |

- **Chat.** Channels, private conversations, nick completion, mentions, unread counts, IRC formatting, moderation commands and input recall. Try `/alias wave /me waves to $1`, then `/wave fern`.
- **Connections.** TLS by default, optional session-only SASL PLAIN over TLS, reconnect and channel rejoin. IRCv3 negotiation includes message tags, server time and multi-prefix.
- **History.** Search the current conversation with **Ctrl+F**. Opt into local SQLite full-text search for live channel messages and actions. The logger excludes direct messages and Lab traffic. Preferences and aliases are saved independently.
- **Appearance.** Switch between five [theme packs](themes/README.md), edit JSON colors live, or open `/effects` to choose Phosphor, Hybrid or Smooth. Adjust type, icons, glow, scanlines, illustrated headers and motion separately. Turn off compact layout in **Ctrl+,** for more space.

| Type & effects | Genesis · press **F1** |
| --- | --- |
| ![Live typography preview and seven independent switches](docs/screenshots/appearance.png) | ![The iarsee wordmark and its wide-eyed final e over the Genesis skyline](docs/screenshots/genesis.png) |

## Apps built around IRC

`/demos` shows the examples installed in your copy. `/plugin` manages access. An app can use local commands alone, request new chat from one channel, or suggest text for the composer. You decide whether to insert and send it.

| Installed examples | Spark · the last 32 samples |
| --- | --- |
| ![The six portable apps labelled by runtime](docs/screenshots/demos.png) | ![The Spark port plotting values in a host-rendered chart](docs/screenshots/spark.png) |

| Example | Runtime | Try it |
| --- | --- | --- |
| [Pulse](plugins/pulse) | Wasm | Count new messages and highlights in one channel. |
| [Quick tally](plugins/tally) | Wasm | Count A and B using local buttons or `/app tally A`. |
| [Message counter](plugins/message-counter) | Wasm | Show a local notice every five new Lab messages. |
| [Channel poll](sdk/examples/poll.rs) | Native Rust | Ask a question with `/app poll Tea or coffee?` and tally `vote A` or `vote B` by nickname. |
| [Spark](sdk/spark/README.md) | Native Rust | Plot `sample 17` from chat. A port of Zach Holman’s [spark](https://github.com/holman/spark). |
| [Beacon](sdk/beacon/README.md) | Native Rust | Run a real encrypted Tailcat ping between two peers on this PC through a loopback relay. |
| [Duet](demos/duet/README.md) | Native Go · source only | Two trusted contacts exchange Ready/Waiting signals after explicit pairing outside IRC. Experimental. |

**Trust matters.** Wasm components run under Wasmtime with execution and memory limits and no filesystem or network imports. Native programs run with your Windows account’s privileges. They require both an explicit executable path at launch and **Trust & run** inside iarsee. See the [permission and setup guide](plugins/README.md) before unlocking one.

The Tailcat examples request draft access only. Keep peer invitations out of IRC, including private messages. Beacon tests a local connection. Duet’s public relay and cross-network behavior are still unverified. Read the [trusted-contact design](PEERS.md) before experimenting.

## How it works

**Start with a line of IRC.** The network task parses a message. A session updates the channel, nick list and unread state. The workspace then decides whether the line belongs in history or an app’s event stream. Scrolling through old messages cannot cast a second vote. The same path can be exercised with a scripted local server.

**Keep the UI responsive when an app falls behind.** Each v3 app has a bounded queue and a worker. If a burst fills the queue, the host reports how many chat events were missed. Apps return a small view of text, actions and an optional draft. The host draws the controls and checks the selected channel again before inserting a suggestion.

**Render for the display.** Short plain lines use a glyph atlas built at physical pixel size from the bundled iarsee Pixel font. The renderer can light stroke edges and shade alternate rows inside the letters. Wrapped, styled and multilingual lines use native shaping. GPUI handles selection geometry in both paths.

See [architecture and verification](DEVELOPMENT.md) for the code map, testing method and release procedure.

## Build on Windows

Install Git, Rust with the x64 MSVC toolchain, Visual Studio C++ Build Tools and the Windows SDK. Genesis was built with Rust 1.100.1. Run from PowerShell:

```powershell
git clone https://github.com/mojomast/iarsee.git
cd iarsee
cargo build --locked --release
.\target\release\iarsee.exe
```

The base build includes all three Wasm examples. The [native SDK](sdk/README.md) and peer experiments build separately. Only the Duet experiment needs Go.

## Build and install on macOS

Genesis includes a native macOS port (Apple Silicon and Intel via Universal 2, Metal rendering through GPUI, native application menus, traffic-light window controls, Command shortcuts, and standard macOS Application Support storage).

### Build from source

Install Xcode Command Line Tools and Rust (`rustup target add x86_64-apple-darwin` for Universal 2):

```bash
git clone https://github.com/mojomast/iarsee.git
cd iarsee
cargo build --locked --release
./target/release/iarsee
```

To build the Universal 2 `.app` bundle, drag-to-Applications `.dmg`, `.zip`, notices, and SHA-256 checksums:

```bash
python3 build_macos.py --arch universal
python3 package_macos.py --arch universal
```

### macOS paths, shortcuts, and signing status

- **Storage:** SQLite history and preferences live in `~/Library/Application Support/iarsee/` (override with `IARSEE_DATA_DIR`); optional user themes live in `~/Library/Application Support/iarsee/themes/`.
- **Shortcuts:** `⌘K` command palette, `⌘,` settings, `⌘F` search, `⌘N` connect to network, `⌘\` split pane, `⌘Q` quit, `⌘H` hide, `⌘W` close window, `⌘M` minimize, `⌃⌘F` fullscreen.
- **Native plugins:** Pass `--native-app` with the absolute path to a trusted macOS executable (for example, `/Applications/iarsee.app/Contents/Resources/plugins/poll/poll`).
- **Signing & notarization:** Preview builds packaged without an Apple Developer ID certificate are **ad-hoc signed** (`codesign --sign -`) and are **not notarized**. Do not disable Gatekeeper. If macOS blocks a downloaded ad-hoc preview, build locally from source or use a Developer ID–signed and notarized release (`python3 package_macos.py --sign-identity "Developer ID Application: ..."`).

![iarsee on macOS](docs/screenshots/macos/workspace.png)

## Roadmap

| Stage | Focus |
| --- | --- |
| **Genesis · available** | Two-pane workspace, offline Lab, live IRC, theme packs, local history, Wasm and trusted native app previews. |
| **Next** | Saved network profiles, credential storage, reconnect testing, keyboard access, popup menus and workspace restore. |
| **Then** | Richer app views, diagnostics for missed events, versioned SDK tooling and a compatibility suite for mIRC-style scripting. |
| **Research** | A host-managed peer session between verified contacts, with visible expiry and revocation. |

Genesis supports two panes in one desktop window. Full `.mrc` execution, a plugin marketplace and built-in peer pairing are future work. The [roadmap](PLAN.md) lists the tests each milestone needs.

For bugs, [open an issue](https://github.com/mojomast/iarsee/issues) with the preview version, Windows build, display scale and steps to reproduce. Please redact chat, account names, server details and peer invitations.

---

iarsee is an independent IRC client inspired by classic mIRC workflows. Geist is bundled under the [SIL Open Font License](assets/OFL.txt). See the [Spark license](sdk/spark/LICENSE.md) and [Tailcat notices](sdk/beacon/THIRD_PARTY_NOTICES.md) for third-party credits.
