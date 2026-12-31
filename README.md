<p align="center">
  <img src="https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/assets/iarsee.png" width="184" alt="iarsee">
</p>

<h1 align="center">iarsee</h1>

<p align="center">
  An IRC client for Windows, Linux and macOS, written in Rust.<br>
  Movable conversations, hand-drawn pixel type and apps that work through ordinary chat.
</p>

<p align="center">
  <strong>0.1.4 · Ritz</strong><br>
  <a href="https://github.com/mojomast/iarsee/releases/tag/v0.1.4">Download Ritz</a> ·
  <a href="https://github.com/mojomast/iarsee/blob/v0.1.4/RELEASE.md">Release notes</a> ·
  <a href="https://github.com/mojomast/iarsee/blob/v0.1.4/GUIDE.md">User guide</a> ·
  <a href="https://github.com/mojomast/iarsee/blob/v0.1.4/plugins/README.md">Build an app</a> ·
  <a href="https://github.com/mojomast/iarsee/blob/v0.1.4/PLAN.md">Roadmap</a>
</p>

![Ritz in the offline iarsee Lab with pixel portraits and the channel switchbar](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/ritz-workspace.png)

**iarsee** (say the letters “I R C”) starts with the parts of classic IRC that reward muscle memory: slash commands, aliases, a switchbar and movable conversations. Keep a busy channel open while you answer a question in another. Click a header to change where you’re typing. Your unfinished reply stays with its channel.

The second idea is that a room can run a little application together. One person opens a poll in iarsee. Anyone in the channel can type `vote B` from their usual IRC client. The person running the poll sees the count change and can share the result as a plain message. Everyone can participate even if only one person has the app.

## Download 0.1.4 · Ritz

| Platform | Downloads | Start here |
| --- | --- | --- |
| Windows x64 | [Portable ZIP](https://github.com/mojomast/iarsee/releases/download/v0.1.4/iarsee-0.1.4-Ritz-Windows-x64.zip) | Extract the whole ZIP into a new writable folder and run `iarsee.exe`. Unsigned. |
| Linux x86_64 | [Debian / Ubuntu](https://github.com/mojomast/iarsee/releases/download/v0.1.4/iarsee-0.1.4-Ritz-linux-x86_64.deb) · [Portable tarball](https://github.com/mojomast/iarsee/releases/download/v0.1.4/iarsee-0.1.4-Ritz-linux-x86_64.tar.gz) | [Install or extract](https://github.com/mojomast/iarsee/blob/v0.1.4/LINUX.md#installation), then run `iarsee` or `bin/iarsee`. Unsigned. |
| macOS · Apple silicon and Intel | [Universal DMG](https://github.com/mojomast/iarsee/releases/download/v0.1.4/iarsee-0.1.4-Ritz-macos-universal.dmg) · [Universal ZIP](https://github.com/mojomast/iarsee/releases/download/v0.1.4/iarsee-0.1.4-Ritz-macos-universal.zip) | [Copy the app to Applications](https://github.com/mojomast/iarsee/blob/v0.1.4/MACOS.md#installation). Ad-hoc signed and unnotarized; Gatekeeper may block it. |

Compare the download with the [SHA-256 checksums](https://github.com/mojomast/iarsee/releases/download/v0.1.4/SHA256SUMS.txt) before opening it. Back up your existing data before trying the preview. [Release notes and test coverage](https://github.com/mojomast/iarsee/blob/v0.1.4/RELEASE.md) · [Source at v0.1.4](https://github.com/mojomast/iarsee/tree/v0.1.4)

## Try it in a minute

1. Launch iarsee. On macOS, use **Command** for the main **Ctrl** shortcuts below.
2. Stay in **iarsee Lab**, the offline workspace. Open `/start`, or try `/split` and `/float`. Use **Ctrl+K** to jump between conversations and commands. Press **F1** for the animated changelog and credits.
3. In **#lounge**, enter `/demos studio`. Review the permissions, choose **Allow & open**, then **Dock**. Send a line to raise the energy meter, select a scene and try **Pop out**.
4. To use a real network, press **Ctrl+N**, enter the server and your nickname, and leave TLS on. After registration, type `/join #channel`. Use `/demo` to switch back to the Lab; `/disconnect` ends the active connection.

No network connection, chat logging or plugin activation happens on first launch. The Lab conversations in these screenshots are fictional.

## What's new in Ritz

In the offline Lab, press **F4** to browse channels. Try `/whois fern` for a nickname card, then **F6** to open Script Studio. Press **Step** to run one line of the example and inspect its trace.

| [Channel browser](https://github.com/mojomast/iarsee/blob/v0.1.4/CHANNELS.md) | [Script Studio](https://github.com/mojomast/iarsee/blob/v0.1.4/AUTOMATION.md) |
| --- | --- |
| ![The Lab channel directory](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/ritz-directory.png) | ![A local script and its debugger](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/ritz-studio.png) |

- **Catch up.** **F2** goes to the next unread conversation, starting with mentions. **F3** opens the inbox. Try `/mentions`, `/search from:fern tea` and `/keys` for [custom shortcuts](https://github.com/mojomast/iarsee/blob/v0.1.4/GUIDE.md#ritz-shortcuts).
- **Review links.** `/links` lists recent HTTPS destinations. Choose **Load image** to request an inline preview. The image host sees your IP address. [Preview rules](https://github.com/mojomast/iarsee/blob/v0.1.4/LINKS.md).
- **Explore signed apps.** `/catalog` starts locally. **Browse online** requests the [online catalog](https://github.com/mojomast/iarsee/blob/v0.1.4/PACKAGES.md); loading a screenshot, installing a package and approving its permissions are separate actions.
- **Find friends.** `/friends` shows shared-channel presence and manages verified device keys. Experimental rooms connect three or four people through encrypted Tailcat links. **The host can read and relay every message.** [Trust and pairing](https://github.com/mojomast/iarsee/blob/v0.1.4/PEERS.md).
- **Customize the desktop.** Try `/theme Ritz` for the theater marquee and skyline. The light follows local time; the weather is decorative. Use `/desktop` to preview colors or add a draggable unread widget, and `/avatars` to draw [pixel portraits](https://github.com/mojomast/iarsee/blob/v0.1.4/themes/README.md).

| [Desktop & colors](https://github.com/mojomast/iarsee/blob/v0.1.4/DESKTOP.md) | Ritz · **F1** |
| --- | --- |
| ![Theme editor in the offline Lab](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/ritz-desktop.png) | ![Ritz title artwork and release reel](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/ritz.png) |

## Also available in Vermont

| [Signed plugin browser](https://github.com/mojomast/iarsee/blob/v0.1.4/PACKAGES.md) | [Trusted contacts](https://github.com/mojomast/iarsee/blob/v0.1.4/PEERS.md) |
| --- | --- |
| ![Reviewing Maple's publisher and permissions](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/maple-review.png) | ![The offline pairing screen before exchanging keys](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/peers.png) |

- **`/catalog`** browses signed packages in a local folder. Try **Maple tea break**: install it, enter `/demos maple` in **#lounge**, review its access, then choose **Allow & open** and **Open**. Anyone can vote with `!maple tea` or `!maple cider`. Installing never enables an app.
- **`/peers`** opens an experimental encrypted Tailcat session for one trusted contact. Compare keys and share the invitation through another secure channel. Never paste it into IRC. Files up to 16 MiB require explicit acceptance and a new destination. The relay sees IP addresses. Public-relay and two-device testing remain open.
- **`/detach`** gives a channel or query a [native window](https://github.com/mojomast/iarsee/blob/v0.1.4/CHAT-WINDOWS.md) with its own draft and scrolling. Move it to another monitor and keep typing in the main window.
- **`/script`** runs [local routines](https://github.com/mojomast/iarsee/blob/v0.1.4/AUTOMATION.md) with counters and conditions. Try this in a Lab channel, one line at a time. The second test prints `Tea break for 2!` locally.

```text
/script routine bell inc %tea; if %tea >= 2 then notice Tea break for %tea!
/script on cups contains kettle => run bell
/script test kettle
/script test kettle
```

| Independent chat window | Lab script test |
| --- | --- |
| ![Detached lounge with a separate draft](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/detached.png) | ![A local notice after two synthetic events](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/scripting.png) |

**Vermont** has five pixel landscapes that change with the seasons. Open `/theme Vermont`, then visit the Lab channels to see each scene. The strip below combines their headers.

![Winter views of a covered bridge, quarry, waterfront, tramway and lake](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/landscapes.png)

## The workspace

| [Side by side](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/split.png) | [Floating conversation](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/floating.png) |
| --- | --- |
| ![Two Lab channels with a shared composer](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/split.png) | ![A movable Rust conversation above the lounge](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/floating.png) |

- **Chat.** Right-click nicknames, review topic, mode and ban changes in the [channel manager](https://github.com/mojomast/iarsee/blob/v0.1.4/CHANNELS.md), and configure [highlights, ignores, popups, aliases and timers](https://github.com/mojomast/iarsee/blob/v0.1.4/AUTOMATION.md). Try `/alias wave /me waves to $1`, then `/wave fern`.
- **Connections.** TLS by default, SASL PLAIN over TLS, reconnect, channel rejoin and live IRCv3 capability negotiation. Save profiles locally and optionally store a [login in the system credential store](https://github.com/mojomast/iarsee/blob/v0.1.4/CREDENTIALS.md).
- **Layout.** `/layout` remembers pane positions and the window size. [Restoration](https://github.com/mojomast/iarsee/blob/v0.1.4/LAYOUT.md) keeps connections manual. Rejoin a live channel to restore its pane.
- **History.** Search with **Ctrl+F** or scroll through `/history` in pages of 25. Opt-in SQLite history includes channel chat, actions, scheduled messages and automatic app replies. Direct messages and Lab traffic stay out of the log.
- **Appearance.** Switch between seven [theme packs](https://github.com/mojomast/iarsee/blob/v0.1.4/themes/README.md), edit JSON colors live, or open `/effects` to choose Phosphor, Hybrid or Smooth. Adjust type, icons, glow, scanlines, illustrated headers and motion separately. Turn off compact layout in **Ctrl+,** for more space.

| Type & effects | Previous release · Vermont |
| --- | --- |
| ![Live typography preview and independent switches](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/appearance.png) | ![Pixel title card above the scrolling changelog](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/vermont.png) |

The About screen loops from the changelog into the credits. **Space** pauses or resumes the scroll. **Left** and **Right** jump between sections. With motion off, the same text is available as two scrollable pages.

## Apps built around IRC

`/demos` lists the installed examples. `/plugin` shows each grant and can stop every channel app at once. Drafts require review. **Channel FAQ** requests separate permission to send automatic replies to `!faq` requests in one channel, at most once every ten seconds.

Try `/demos quiz` in **#lounge**. Choose **Ask**, review the question and send it. Anyone can answer `!quiz B` from an ordinary IRC client. The quiz receives only addressed replies. `/demos traffic` counts activity without receiving names or message text.

| Signal studio | Channel manager |
| --- | --- |
| ![Studio docked beside the conversation](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/studio.png) | ![Review channel bans, modes and topic](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/channel.png) |

| Installed examples | Spark · the last 32 samples |
| --- | --- |
| ![Installed app demos labelled by runtime](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/demos.png) | ![The Spark port plotting values in a host-rendered chart](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/spark.png) |

| Example | Runtime | Try it |
| --- | --- | --- |
| [Signal studio](https://github.com/mojomast/iarsee/tree/v0.1.4/plugins/studio) | Wasm | Select a scene, watch the activity meter and save a note count locally. |
| [Channel FAQ](https://github.com/mojomast/iarsee/tree/v0.1.4/plugins/faq) | Wasm | Try `!faq join` in the Lab. Pause automatic replies from the panel. |
| [Channel trivia](https://github.com/mojomast/iarsee/tree/v0.1.4/plugins/quiz) | Wasm | Host four rounds, collect `!quiz A` and `!quiz B`, then reveal the answer. |
| [Room traffic](https://github.com/mojomast/iarsee/tree/v0.1.4/plugins/traffic) | Wasm | Count messages, actions, joins, parts, kicks and topic changes. |
| [Pulse](https://github.com/mojomast/iarsee/tree/v0.1.4/plugins/pulse) | Wasm | Count new messages and highlights in one channel. |
| [Quick tally](https://github.com/mojomast/iarsee/tree/v0.1.4/plugins/tally) | Wasm | Count A and B using local buttons or `/app tally A`. |
| [Message counter](https://github.com/mojomast/iarsee/tree/v0.1.4/plugins/message-counter) | Wasm | Show a local notice every five new Lab messages. |
| [Channel poll](https://github.com/mojomast/iarsee/blob/v0.1.4/sdk/examples/poll.rs) | Native Rust | Ask a question with `/app poll Tea or coffee?` and tally `vote A` or `vote B` by nickname. |
| [Spark](https://github.com/mojomast/iarsee/blob/v0.1.4/sdk/spark/README.md) | Native Rust | Plot `sample 17` from chat. A port of Zach Holman’s [spark](https://github.com/holman/spark). |
| [Beacon](https://github.com/mojomast/iarsee/blob/v0.1.4/sdk/beacon/README.md) | Native Rust | Run a real encrypted Tailcat ping between two peers on this PC through a loopback relay. |
| [Duet](https://github.com/mojomast/iarsee/blob/v0.1.4/demos/duet/README.md) | Native Go · source only | Two trusted contacts exchange Ready/Waiting signals after explicit pairing outside IRC. Experimental. |

**Trust matters.** Wasm components compile and run in separate, resource-limited workers with no filesystem or network imports. Native programs are locked by default. `--isolated-app` requires Windows AppContainer, Linux bubblewrap or macOS Seatbelt. `--native-app` grants full user access. Both require the exact executable path and an in-app review. See the [permission guide](https://github.com/mojomast/iarsee/blob/v0.1.4/plugins/README.md) before unlocking one.

**Build an app.** Use [host-rendered widgets](https://github.com/mojomast/iarsee/blob/v0.1.4/WIDGETS.md), request a 1 KiB snapshot, and try `/plugin reload` or `--watch-plugins` while editing. Rescanning expires all grants. [Signed local installs and updates](https://github.com/mojomast/iarsee/blob/v0.1.4/PACKAGES.md) pin the publisher key you verify independently.

The Tailcat examples request draft access only. Keep peer invitations out of IRC, including private messages. Beacon tests a local connection. Duet’s public relay and cross-network behavior are still unverified. Read the [trusted-contact design](https://github.com/mojomast/iarsee/blob/v0.1.4/PEERS.md) before experimenting.

## How it works

**Start with a line of IRC.** The network task parses a message. A session updates the channel, nick list and unread state. The workspace then decides whether the line belongs in history or an app’s event stream. Scrolling through old messages cannot cast a second vote. The same path can be exercised with a scripted local server.

**Keep the UI responsive when an app falls behind.** Each v3 app has a bounded queue and a worker. If a burst fills the queue, the host reports how many chat events were missed. Apps return a small view of text, actions and an optional draft. The host draws the controls and checks the selected channel again before inserting a suggestion.

**Render for the display.** Short plain lines use a glyph atlas built at physical pixel size from the bundled iarsee Pixel font. The renderer can light stroke edges and shade alternate rows inside the letters. Wrapped, styled and multilingual lines use native shaping. GPUI handles selection geometry in both paths.

See [architecture and verification](https://github.com/mojomast/iarsee/blob/v0.1.4/DEVELOPMENT.md) for the code map, testing method and release procedure.

## Build from source

The source on `main` is still 0.1.2. Use the tagged Ritz source for the downloads and features described here.

Use the [Linux build instructions](https://github.com/mojomast/iarsee/blob/v0.1.4/LINUX.md#building-from-source) or [macOS build instructions](https://github.com/mojomast/iarsee/blob/v0.1.4/MACOS.md#prerequisites-and-build) with the `v0.1.4` tag. For Windows, follow the steps below.

### Build on Windows

Install Git, Rust 1.100.1 or newer with the x64 MSVC toolchain, Visual Studio C++ Build Tools, the Windows SDK, CMake and NASM. Run from PowerShell:

```powershell
git clone --branch v0.1.4 https://github.com/mojomast/iarsee.git
cd iarsee
cargo build --locked --release
.\target\release\iarsee.exe
```

The source checkout includes seven Wasm examples and the optional Maple package. Native examples build separately. Only Duet needs Go. See the [desktop verification checklist](https://github.com/mojomast/iarsee/blob/v0.1.4/PORTING.md). The screenshots here are from Windows.

## Roadmap

| Stage | Focus |
| --- | --- |
| [Genesis](https://github.com/mojomast/iarsee/releases/tag/v0.1.0-preview) | Original Windows preview with the offline Lab, live IRC and two conversation panes. |
| [0.1.2 · Supernintendo Chalmers](https://github.com/mojomast/iarsee/releases/tag/v0.1.2-windows.1) | Channel management, opt-in logins, layout restoration, scoped app automation and separate app windows. |
| [0.1.3 · Vermont](https://github.com/mojomast/iarsee/releases/tag/v0.1.3-windows.1) | Local catalog, scripting, detached chats, trusted contacts, seasonal artwork and desktop ports. |
| [0.1.4 · Ritz](https://github.com/mojomast/iarsee/releases/tag/v0.1.4) | Windows, Linux and macOS downloads, channel browser, Script Studio, marketplace, friends, group chat, desktop customization and unread navigation. |
| **Next** | Broader server and bouncer testing, keyboard access, versioned SDK tooling and scripting compatibility tests. |
| **Validation** | Multi-monitor focus and scaling, real-device peer transfers, native packaging and signing. |

The local script language supports a subset of classic workflows. Full `.mrc` execution remains outside this preview. See the [roadmap](https://github.com/mojomast/iarsee/blob/v0.1.4/PLAN.md).

For bugs, [open an issue](https://github.com/mojomast/iarsee/issues) with the preview version, OS, display scale and steps to reproduce. Please redact chat, account names, server details and peer invitations.

---

iarsee is an independent IRC client inspired by classic mIRC workflows. Geist is bundled under the [SIL Open Font License](https://github.com/mojomast/iarsee/blob/v0.1.4/assets/OFL.txt). See the [Spark license](https://github.com/mojomast/iarsee/blob/v0.1.4/sdk/spark/LICENSE.md) and [Tailcat notices](https://github.com/mojomast/iarsee/blob/v0.1.4/sdk/beacon/THIRD_PARTY_NOTICES.md) for third-party credits.
