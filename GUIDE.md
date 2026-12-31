# Using iarsee · Genesis

iarsee is a Windows-first IRC client with a command-driven workspace.
It starts in an offline sample workspace, iarsee Lab; it does not connect to a
network or enable plugins on startup.

**Press F1** or choose **iarsee → About iarsee** to see the Genesis sky.
`/about` opens it too. Use Left or Right to toggle credits, **Replay sky**
to see the meteor shower again, and Escape to return to chat.

## Build and run on Windows

Install Rust with the MSVC toolchain and the Visual Studio C++ build tools.
From the workspace root in PowerShell:

```powershell
cargo build --release
.\target\release\iarsee.exe
```

For the portable preview, extract the entire ZIP to a writable folder and
open `iarsee.exe` alongside the `themes` and `plugins` directories. Use that
folder as the working directory when launching from a shortcut. iarsee
creates `data\iarsee.sqlite3` relative to the working directory for preferences
and optional history; the folder must be writable.

## Quickstart

- Select an iarsee Lab buffer in the sidebar and type a message to try the
  interface offline. `/demo` returns to the sample workspace.
- To connect, use **Ctrl+N** or enter `/server irc.example.net +6697 nickname`.
  `/server` and `/connect` use TLS, defaulting to port 6697; the connection
  dialog also offers a TLS toggle and optional session-only SASL PLAIN
  authentication over TLS. Disabling TLS sends traffic unencrypted.
- Once registered, use `/join #channel`, type messages in the channel, and
  use `/query nick` or `/msg nick text` for private conversation. `/disconnect`
  disconnects the active network; `/quit [reason]` sends a quit message.
- `/help` lists commands. Other examples include `/me text`, `/nick newnick`,
  `/part [#channel] [reason]`, `/whois nick`, `/topic`, `/mode`, `/kick`,
  `/notice`, `/alias name command`, and `/unalias name`.

Open the **iarsee**, **Chat**, or **View** menu on the title bar. **F10** opens
the first menu; use the arrow keys to navigate and Enter to select an action.
Drag the blank area in the middle of the title bar to move the window.

Use **Ctrl+K** for the action palette, **Ctrl+F** for search, **Ctrl+T** to
join, **Ctrl+\\** to toggle the split view, and **Ctrl+Tab** /
**Ctrl+Shift+Tab** to cycle buffers. **Ctrl+,** opens settings. In the
composer, Up/Down recall input and Tab completes a command or nickname.
Compact layout is on by default. Turn it off in **Ctrl+, → Compact layout**
for larger type, rows and panels. iarsee saves this preference across restarts.
Escape closes a panel. Use `/float` to float or dock the second conversation,
drag its top bar to move it, and drag its bottom-right corner to resize it.
Select a pane's channel header to direct the composer to that pane.

## History and boundaries

Logging is off by default and can be enabled in settings. When enabled, iarsee
stores live network channel chat and actions in the local SQLite database;
private conversations, status buffers, and iarsee Lab are not logged by this
path. `/history` shows recent history and `/search text` searches the active
buffer. Without logging, search uses the current in-memory buffer. Stored chat
is local data: protect the database accordingly.

Preferences and aliases are stored locally even with logging off. Avoid
putting passwords, invitations or tokens in aliases, drafts or commands.
Turning off logging stops new writes; it does not erase existing history.
`/clear` clears the current display. `/close` hides the conversation; use
`/part` when you intend to leave the channel.

## Aliases and apps

In the Lab try `/alias wave /me waves to $1`, then `/wave fern`.
Use `$1-` for the rest of the words, `$chan` for the active conversation,
and `$me` for your nick. `/alias` lists definitions; `/unalias wave` removes one.

`/demos` lists installed examples, `/plugin` shows all packages and `/app id`
opens an enabled panel. Try `/demos pulse` in **#lounge**, approve the grant,
close the panel, send a line and check `/app pulse`. Use `/plugin disable pulse`
to stop it. See the [plugin guide](plugins/README.md) for native app setup,
permissions and limits. Native apps run with your Windows account's privileges.
No peer session starts when iarsee launches. [Peer experiments](PEERS.md)
are optional and distinct from ordinary IRC.

## Artwork and type

Open `/effects` to switch between Phosphor, Hybrid and Smooth. Customize pixel
labels, chat, controls, lighting, scanlines, header artwork and motion independently.
The Genesis animation respects the motion switch and Windows reduced motion.
Use `/theme` to choose a palette, `/theme Ember` to switch directly and
`/reload` after editing a pack. See [theme inheritance and validation](themes/README.md).

The app embeds iarsee Pixel and iarsee Display, two icon sets, 12 nickname
sprites and four illustrated channel headers. Short plain ASCII chat uses a
device-pixel glyph atlas by default. Wrapped, styled or multilingual text uses
native shaping. Geist is bundled under the [SIL Open Font License](assets/OFL.txt).
The portable version requires no system font installation.

## Prototype scope

iarsee supports real IRC connections and a two-pane workspace.
[PLAN.md](PLAN.md) tracks the longer-term goals.
Planned work includes broader IRCv3 compatibility, network profiles and
credential integration, mIRC script compatibility, richer workspace
management, accessibility, packaging and updates, and performance validation.
