# Using iarsee

## Private LAN rooms

Use the **0.2.0 Independence development build** on both devices.
Start with `/rooms` or **Chat → Private LAN rooms**. On the welcome
screen, **Device & saved messages** opens the same controls. If you already
have a room, choose **Return to room** or **Review disconnected room**.
Use Tab, Shift+Tab or the arrow keys and Enter. Type `/start` to return.
Opening this panel does not read saved credentials. No IRC connection,
account, public relay or internet service is required. The devices must
be reachable over IPv4. Hosts enter a private, link-local or loopback
address without a port. Check that the clocks agree. A firewall or guest
Wi-Fi isolation can prevent pairing. For two profiles on one machine, use `127.0.0.1`.

1. Each launch starts with a new device. From `/rooms`, **Save identity**
   stores it in an encrypted profile with a dedicated key in the OS vault.
   Saving cannot overwrite a saved device. After restart, choose **Restore
   identity** before pairing to reuse it. If the vault is unavailable,
   you can continue with a temporary device. Keep an independent record
   of verified fingerprints. Contacts keys and IRC names have no authority here.
2. The guest opens **Join room**, copies the public device card and shares
   it privately. The host chooses **Create room**, enters a display name,
   the host's LAN address and the guest card. Compare the entire guest
   fingerprint in person or on a separate authenticated channel before confirming.
3. The host copies the invitation and sends it privately. It contains
   addressing and device information. The guest enters a display name,
   reviews the endpoint and compares the host fingerprint independently.
   Cancel if either fingerprint differs. The listener accepts one attempt
   within two minutes. Create a fresh invitation if it expires or fails.
   Clipboard history and other apps may retain copied setup information.
4. Chat uses direct mutually authenticated TLS 1.3. Network observers see
   endpoints, timing and traffic sizes. Both members can copy what they
   receive. Names allow 64 UTF-8 bytes and messages 4,096, without control
   characters. Slash commands in this composer are literal messages.
   **Queued** means local. **Sending** appears during a stream write, which
   can finish between screen updates. **Sent** means the write completed.
   **Delivered** means the peer's client acknowledged it. There are no human
   read receipts. A snapshot taken before the write completes records the
   submission as unconfirmed.
5. **Creative Studio** starts on Pixel Board. **Friends** starts in
   Chat with a suggestion to try Checklist. These choices are local.
   Open Pixel Board or Checklist. Both people must allow the same app.
   Choose **Open read-only window** to keep either or both apps visible
   while you switch tabs. Edit in Rooms. Esc closes the extra window
   and leaves sharing active. Scroll a detached checklist with the arrow
   keys, Page Up/Down or Home/End. Hiding Rooms closes both extra windows.
   Reopening one manually during this launch reuses its last normal position
   and size, adjusted to fit a connected display.
   **Revoke & clear** on either device closes that app's window and
   clears both approvals. To start again, wait until both devices show
   **Allow sharing**. Approve on both, then reopen the window manually.
   The app starts blank.
   Rooms retain up to 128 chat lines in memory. Unconfirmed outgoing lines
   take priority over older incoming and delivered messages. At 64 unconfirmed
   messages, sending pauses and your draft stays in place until you try again.
   The device save excludes chats, drafts
   and shared app data. Live sessions and their queues end on exit.
   The [protected outbox](#queue-text-for-delivery-after-restart) is separate.
   Each direction allows 16,384 events and 64 unacknowledged events.
6. **Hide room** keeps the session and any sharing active. Use `/rooms` to
   return. **Show unread** clears the local marker and opens a read-only
   snapshot at the latest incoming message. **Review chat** opens the same
   view for live or disconnected chat. Use ← for newer pages, → for older
   pages and Page Up/Down to scroll. Go back for new messages and receipts.
   The indicator hides names and message contents. **Leave room** clears
   the live transcript and composer. A disconnect
   clears app state and leaves the retained lines and unsent draft in memory.
   Choose **Discard live chat & draft** before pairing afresh.
   After an interruption, **Review unconfirmed messages**
   shows retained outgoing messages without a receipt. “Submission unconfirmed”
   means the client did not observe a completed write. “Sent · Delivery
   unconfirmed” means it observed a write but no acknowledgement. In either
   case the peer may have received the message. Sending it again risks duplicates.
7. After saving or restoring your device, **Save encrypted draft copy**
   keeps one local copy of the current unsent text, up to 4,096 UTF-8 bytes.
   Wait for confirmation. Editing, sending, disconnecting or leaving keeps
   that copy unchanged. You can also save the draft after a disconnect.
8. To read it offline, open `/rooms` outside a session. After restarting,
   **Restore identity** first. Choose **Recover draft**, compare both original
   fingerprints with your records and select **Fingerprints match · Show draft**.
   The text opens read-only. Copying it may leave it in clipboard history.
   **Delete saved copy…** requires confirmation before another draft can be saved.
   Closing the view ignores pending results; writes and deletions may still finish.
9. **Save encrypted chat copy** keeps the retained chat lines from both sides
   in a separate local slot, with delivery labels as observed when you clicked.
   You can do this in chat or after disconnection. Later messages and receipts
   leave the copy unchanged. The copy excludes your composer and shared apps.
10. Outside a session, restore the same device and choose **Review saved chat**.
    Check both original fingerprints before **Fingerprints match · Show chat**.
    Use **Older** and **Newer** to read eight messages per page. Recovery stays
    offline and never retries messages. **Delete saved copy…** removes the entire
    chat copy after confirmation and leaves the saved draft alone.

### Reconnect after an interruption

Keep both clients open. On the disconnected screens, one person chooses
**Host again** and the other **Join again**. Exchange the device card and
a fresh invitation, then check the address and compare full fingerprints
again. Both devices must be returning from the same interrupted chat.
Each device has ten minutes from detecting the interruption and up to five
attempts across both roles. Cancelling setup leaves the interrupted chat
and draft available. Starting a listener or joining consumes an attempt,
even if you then cancel. Always exchange a new invitation.

After reconnecting, **Previous chat** appears if there were messages or a
draft. It opens read-only. The new chat starts in Classic with an empty composer. Nothing is resent,
and apps need fresh permission from both people. Only the most recent
interrupted chat is kept this way. Another successful reconnect replaces
it; leaving, discarding or exiting clears it. Save a protected copy before
reconnecting if you want to keep it. After a deliberate Leave or a restart,
create a new room instead. If either device hit a session limit or lacks
the reconnect controls, both people must pair afresh.

If the connection drops during setup and only one device reached the new
chat, the devices can disagree on which chat was interrupted. Save any
remaining text you need and pair afresh. The client will not fall back to
an older room. For a matching interrupted Studio project, both people
must [renew sharing and sync their edits](docs/app-studio.md#run-a-project-together)
before using the controls again.

### Queue text for delivery after restart

**Protected outbox** is a separate, optional exchange between two saved
devices. Ordinary room messages, drafts, app edits and permissions never
enter this queue. Each profile can have one outbox. With a saved identity,
**Review outbox offline** opens a read-only view from live or interrupted
chat. Verify both fingerprints even if the chat is still open: the outbox
may belong to a different conversation. Close the view to return to chat.

After a manual comparison, **Remember for this launch** lets you reopen that
one outbox without comparing it again. Anyone using the open client can then
reveal saved text. Use **Forget comparison** before handing over your device.
The choice expires on restart. A different chat partner requires a fresh
comparison. If the stored outbox ID or either fingerprint changes, the
remembered open fails. This option never connects or approves a send.

1. Save or restore both devices before starting a live LAN room. In Chat,
   both choose **Set up protected outbox**. One person generates and copies
   a setup code. Share it privately with the other person, who pastes it
   in the same live room and chooses **Review received code**. The code
   contains both device fingerprints, the session identifier and a new
   outbox ID. Clipboard history may keep it.
2. Compare the full fingerprints and outbox ID over a separate trusted
   channel. Only if all match, each confirms creation. Wait for confirmation
   on both devices. Leave the live room.
3. In `/rooms`, choose **Open protected outbox**, check the identifiers,
   then open offline. Type a message and choose **Queue locally**. Check
   the pending count before closing. Unqueued text is discarded. After
   restarting, restore the same device and open the outbox again. If a
   local save is uncertain or you stop waiting, reopen the same outbox
   outside chat during this launch. **Retry local save** checks the original
   request and can complete it if the queue is unchanged. The recovery
   copy stays in memory until confirmation, **Forget unsaved copy**, a
   device change, or exit. A changed queue blocks a conflicting retry and
   opens read-only. A different outbox cannot display the retained text.
   If the outbox will not open, **Forget in-memory copy…** on the Rooms
   home screen offers a separate confirmation without displaying the text
   or accessing the vault. This can discard the only copy of an unsaved
   message. A pending save may still finish after you forget the copy.
   After restarting, check the queue before typing the message again.
4. Both people open their outboxes. By default each only receives. To send,
   choose **Include first message**. Queue or clear unsaved text first.
   The guest shares a device card. The host reviews and confirms to create
   a fresh invitation, then the guest reviews and confirms. Check the host
   address and port, both fingerprints and any outgoing text. Cancelling
   cannot recall submitted text. If you cancel after a matching device
   acknowledgement but before your client confirms saving it, the notice
   distinguishes the peer's acknowledgement from the local receipt.
   Both devices must be reachable at the same time.
5. Reopen to review the result. Each direction exchanges at most one
   message. An acknowledgement means the peer device committed the message.
   It does not indicate that a person read it. After an interruption a
   pending message may already have arrived. Retry the original pending
   item; typing it again creates a separate message. If the histories disagree,
   stop retrying. Compare saved messages and receipt counts with your peer.

**Optional manual host retries.** After **Include first message**, choose
**Review manual host retries…** and check the text, both devices and your
address. **Allow retries · Prepare without connecting** starts a ten-minute
window for this message only. Each preparation counts toward six attempts.
Confirm each connection separately and share its fresh invitation privately.
The guest can leave their outbox in receive-only mode.

After an eligible interruption, **Prepare another attempt** becomes available
following a short delay. Waiting never opens a listener. A peer acknowledgement
stops retries even when saving the local receipt is uncertain. Closing the
panel cancels permission; it cannot recall text already sent.

Up to 64 outgoing messages of 4,096 UTF-8 bytes each can wait locally.
Text leaves the queue when the sender saves the matching receipt. If saving
fails, the original item may still be pending. Only the last 64 incoming messages are
kept. Deleting the outbox removes the local queue, received messages and
key after confirmation. Before retrying a save, starting an exchange or
deleting the outbox, iarsee checks the reviewed revision and contents.
These checks last only while that review is in memory. Your peer and
backups may retain copies. Replacing one side with an old backup can
disrupt delivery. Start a fresh outbox on
both devices if their histories disagree.

### Save a personal room layout

After you save or restore your device, open `/rooms` and choose **Personal
layout** on the home screen. This reads the local layout only when requested.
You can do this offline. If you are in a live room, finish it first. Leaving
discards live chat and the current draft.

1. Choose the starting view for new rooms. Review the last normal positions
   and sizes of the Pixel Board and Checklist windows. For an unopened window,
   the proposal keeps its saved position if available.
2. Choose **Review save…** and then **Confirm save**. This replaces the
   profile's encrypted layout after checking the revision you reviewed.
3. Choose **Use saved layout this launch** to apply it. After restarting,
   choose **Restore identity**, then **Personal layout** and repeat this step. You can
   override the starting view during setup. Reconnect uses Classic.
   For example, choose Developer or open the Checklist tab after pairing.
   Approve sharing on both devices, then choose **Open read-only window**.
   This restores the position and size. Your old checklist entries stay cleared.
4. To remove the saved settings, choose **Clear saved layout…** and
   **Confirm clear**. This writes an empty record. The database, separate
   vault key and current launch settings remain. Backups may retain older
   settings. Stopping a write can leave its outcome uncertain; open
   **Personal layout** again to check it.

**Reset this launch only** restores Classic and default window positions
without changing the saved layout. After applying a layout, this button is
also available on the Rooms home screen without reading the vault again.
Check which displays are connected before opening a window that could show
shared content. If vault access was denied before a key was created, reopen
the layout and review a fresh save. An interrupted first save can leave a
key or partially written data behind. iarsee preserves them and blocks
replacement; automatic recovery of that slot is unavailable.

The layout contains one preset and up to two rectangles. It excludes room
history, participant information, app data and permissions. It is separate
from IRC `/layout` and from exported workspace templates.

### Share a starting view

During a fresh **Create room** or **Join room**, select Classic, Friends,
Creative Studio or Developer and choose **Copy selected template**. Do this
before exchanging cards or invitations: copying replaces the clipboard,
and other apps or clipboard history may keep the JSON.

The JSON describes the bundled panels, theme suggestion and help topics.
It contains no names, device keys, addresses, conversations, window
positions, app contents or grants. You can pass it to another person as
text or save it for the [workspace example](crates/workspaces/README.md).

To use a suggestion, copy the JSON and choose **Review preset from
clipboard** in your own setup. Check the proposed starting view. Choose
**Keep current view** to go back unchanged or **Use for this setup** to
select it once. Esc cancels the entire setup and clears the entered details.
The setup clipboard accepts only the four built-in templates, up
to 8 KiB. For a custom layout, [select it in Workspace Manager](docs/workspace-manager.md#use-and-share-a-custom-room-layout)
and use **Apply tab layout**. Your theme, saved layout
and window positions stay local. Pairing, fingerprint verification and each
app approval are separate steps. Reconnect always starts in Classic.

### Room apps and keyboard controls

Classic and Friends start in chat, Creative Studio opens the Pixel Board consent
screen, and Developer opens Checklist. This is a local starting view.
Your choice grants no permissions and leaves the other device's layout
alone. Use Tab or Shift+Tab to move between controls, the arrow keys
within the palette and board, and Enter or Space to activate a button.
The first board swatch erases. Checklist allows 16 reusable slots per
device, each up to 64 UTF-8 bytes. Either person can
complete or remove a row. Concurrent changes to one cell or row resolve
to a single value. Use matching development builds on both ends.

## Local creator tools in Independence

Open `/start` and pick a tool, search the command palette or assign a
function key in `/keys`. No developer tools or network are required.

- [App Studio](docs/app-studio.md) (`/appstudio`): edit and simulate a poll,
  inspect the JSON and review a received `.iarsee-app`. `/studio` still opens
   Script Studio. Use [Live Studio](docs/app-studio.md#run-a-project-together)
   to offer a compact definition in a verified room.
- [Workspace Manager](docs/workspace-manager.md) (`/workspaces`): customize
  a preset, enable local tools and exchange `.iarsee-workspace` templates.
   Share a layout in a LAN room while keeping your desktop theme local.
- [Sprite Editor](docs/workspace-manager.md#draw-a-separate-sprite)
  (`/pixels`): draw on a local canvas and exchange `.iarsee-sprite` files.

Windows preview captures with sample data:
[App Studio](docs/screenshots/independence-app-studio.png) ·
[Workspace Manager](docs/screenshots/independence-workspaces.png) ·
[Sprite Editor](docs/screenshots/independence-sprite.png).

**Export unencrypted** writes a new JSON file. Pick a local folder you
trust and keep the suggested extension. Existing files are never replaced.
Check labels and attribution before sharing. Anyone with the file can read
them. A template carries suggestions and requests; the recipient reviews
each app separately.

In Workspace Manager, keep `.iarsee-workspace` for older clients. To try
the Renaissance package format, change the file extension to `.iarspace`
in the save dialog. This unsigned, unencrypted file holds one template
(8 KiB maximum, 16 KiB including the package). Use **Open file** to review
either format. Applying a local copy leaves app permissions pending.
Renaming an existing file does not convert its contents.

### Keep an encrypted definition

1. Save or restore the device in `/rooms` and leave Rooms at its home
   screen. Finish any active room or storage operation first.
2. In App Studio or Workspace Manager, return to the main view and scroll
   to **Review protected copy**. This reads one slot for that tool and
   saved device. Each slot uses a separate vault credential.
3. Review the stored and current definitions. Choose **Save protected
   copy** and confirm to replace the stored definition. Only an editable
   Studio draft can be saved this way. Studio's named **Save** snapshots
   last for this launch.
4. After restart, restore the same saved device, then review the slot.
   **Resume project** replaces the active draft after confirmation.
   **Review template** lets you create a fresh workspace copy and decide
   which apps to enable.

This saves no votes, undo history, app contents, window positions or
permissions. **Clear stored copy** leaves the credential and empty record
in place. Closing the panel ignores a pending result; a write may finish.
Review the slot again before retrying. Missing credentials or interrupted
first saves can block access. No external backup or rollback check is provided.

The [workspace file example](crates/workspaces/README.md),
[offline Studio CLI](crates/studio/README.md) and
[sprite transfer example](crates/room-apps/README.md) run separately
from the desktop and require a source checkout. The [SDK](sdk/README.md)
in the portable package includes Rust examples for a shared poll and a
silent step grid. To build them offline, use a local Rust toolchain, a
linker and cached dependencies. Receiving their data never installs or runs code.

## Ritz and existing IRC workflows

iarsee is a desktop IRC client with a command-driven workspace.
It starts in an offline sample workspace, iarsee Lab; it does not connect to a
network or enable plugins on startup. [Download Ritz](https://github.com/mojomast/iarsee/releases/tag/v0.1.4)
and follow the instructions for [Windows](#build-and-run-on-windows),
[Linux](LINUX.md#installation) or [macOS](MACOS.md#installation).
On macOS use Command for the main shortcuts, including `⌘K`, `⌘N` and `⌘,`.

Open `/start` or **iarsee → Getting started** for the in-app introduction.
Press **F1**, enter `/about`, or choose **iarsee → About iarsee** for the
demoscene-style changelog and credits. Left/Right select Changelog/Credits;
Space pauses or resumes, and **Replay** restarts the reel. With motion disabled
or reduced motion requested, use Up/Down or **Page up/Page down** to read.
Escape or **Close** returns to chat.

## Ritz shortcuts

In chat, `/keys` lets you reassign **F2–F9** or leave a key unassigned.
Your choices stay on this computer. These are the defaults:

| Key | Command | What to try |
| --- | --- | --- |
| F2 | `/nextunread` | Jump to an unread conversation, prioritizing mentions. |
| F3 | `/unread` | Pick a conversation from the inbox. |
| F4 | `/list` | Filter channels by name or topic. Try `/whois fern` for a nickname card. |
| F5 | `/friends` | Save nicknames and see presence in shared channels. Read [device and group limits](PEERS.md) before pairing. |
| F6 | `/studio` | Step through the example and compare the syntax preview and trace. This is separate from `/demos studio`. |
| F7 | `/links` | Review recent HTTPS links. Image previews require a separate request that reveals your IP to the image host. |
| F8 | `/catalog` | Inspect signed local packages or explicitly check the online marketplace. |
| F9 | `/desktop` | Preview a color, save overrides or show the draggable unread widget. Open `/avatars` to draw a portrait. |

Use `/history` for the latest 200 matches. Scroll within each page of up
to 25 messages, including wrapped lines. **Older** and
**Newer** change pages. **Refine** restores your query. Try
`/search from:fern is:mention coffee` or `/mentions`. `from:` matches an
exact nickname ignoring ASCII case. `is:mention` includes configured
highlights. In-memory search matches substrings; logged channel search
uses SQLite full-text terms. The filters work in either mode.

## Build and run on Windows

Install Rust 1.100.1 or newer with the MSVC toolchain, Visual Studio C++ build
tools, Windows SDK, CMake and NASM.
From the workspace root in PowerShell:

```powershell
cargo build --locked --release
.\target\release\iarsee.exe
```

For the portable preview, extract the entire ZIP to a writable folder and
open `iarsee.exe` alongside the `themes`, `plugins` and `catalog` directories. Use that
folder as the working directory when launching from a shortcut. iarsee
creates `data\iarsee.sqlite3` relative to the working directory for preferences
and optional history; the folder must be writable.

## Quickstart

- Select an iarsee Lab buffer in the sidebar and type a message to try the
  interface offline. `/demo` returns to the sample workspace.
- To connect, use **Ctrl+N** or enter `/server irc.example.net +6697 nickname`.
  `/server` and `/connect` use TLS, defaulting to port 6697; the connection
  dialog also offers a TLS toggle and optional SASL PLAIN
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
composer, Up/Down recall ordinary channel messages and Tab completes a command or nickname.
Compact layout is on by default. Turn it off in **Ctrl+, → Compact layout**
for larger type, rows and panels. iarsee saves this preference across restarts.
Escape closes a panel. Use `/float` to float or dock the second conversation,
drag its top bar to move it, and drag its bottom-right corner to resize it.
Select a pane's channel header to direct the composer to that pane.
`/layout` toggles optional workspace restoration; see [layout](LAYOUT.md).
For a separate native window, use `/detach`. Its composer sends one line
or a `/me` action to the channel or query in the title. Switch tabs in the
main window without moving the detached draft. See [chat windows](CHAT-WINDOWS.md).

## Profiles and nickname actions

- **Saved profiles:** Press **Ctrl+N**, enter a server and nickname, then
  choose **Save** or **Ctrl+S**. Use `host:port` or `[IPv6]:port`. Separate
  auto-join channels with commas and omit keys. Saving never connects.
  `/profiles` opens the list; use Up/Down and Enter or select a row. Review
  the settings, enter the password if using SASL, and choose **Connect**.
  The palette also searches saved servers and nicknames.
- The database stores up to 32 profiles with server, port, TLS, nickname,
  optional account name and up to 16 channels each. Saving the same host,
  port and nick updates the entry. **Forget… → Remove** removes it from the
  list and deletes its matching saved login. Existing connections and chat
  logs are unaffected. Protect the
  database: profiles are readable locally. Passwords are session-only unless
  you explicitly save a login in the system credential store. See
  [saved SASL logins](CREDENTIALS.md).
- **Nickname actions:** Right-click a member or a chat nickname in the active
  pane to start a query, append a mention, copy a name or request WHOIS.
  In a channel, **Prepare kick**, **Prepare voice** and **Prepare op** fill
  an empty composer for review. Enter sends the command. Remove aliases
  named `kick`, `voice` or `op` before using those commands.
- Choose nickname menu entries with `/popup`; see [automation](AUTOMATION.md).
- Use `/channel` or `/bans` in a joined channel to review bans, topic and
  modes. Changes require review before sending; [channel manager](CHANNELS.md)
  also explains its offline Lab mode.

## History and boundaries

Logging is off by default and can be enabled in settings. When enabled, iarsee
stores live network channel chat and actions in the local SQLite database,
including messages sent by timers and automatic app replies. Private
conversations, status buffers, and iarsee Lab are not logged by this
path. `/history` shows recent history and `/search text` searches the active
buffer. Without logging, search uses the current in-memory buffer. Stored chat
is local data: protect the database accordingly.

Preferences and aliases are stored locally even with logging off. Avoid
putting passwords, invitations or tokens in aliases, drafts or commands.
Turning off logging stops new writes; it does not erase existing history.
`/clear` clears the current display. `/close` hides the conversation; use
`/part` when you intend to leave the channel.

## Trusted contacts

`/peers` opens a separate, experimental Tailcat conversation. Both people
use **Copy my key** and compare keys over an authenticated channel outside
IRC. One chooses **Invite a contact**; the other chooses **Join privately**,
inspects the invitation and verifies the host key before connecting.
Invitations expire after two minutes. Clear the clipboard and its history.

In the Tailcat development build, use the same build on both devices.
To keep a key, open `/friends` → **Trusted devices** → **Save my current
identity**. Choose **Restore saved identity** after each restart, before
pairing. The app starts with a temporary key and leaves the vault alone
until you choose an identity action.

**Share a file** opens `/transfers`. Enter a full local path and choose
**Queue file** (up to four files, 16 MiB each). The recipient chooses
**Decline** or supplies a new absolute filename and chooses **Accept and
save**. Use a filesystem with hard links. Either person can pause; each
must release their own pause. After an unexpected disconnect, keep iarsee
open, pair again and re-offer the same file within ten minutes. The recipient
chooses a fresh destination and **Accept and resume** or **Start over**.

Try `/peerapps` → **Try on this device** to play both roles offline.
For a live round, pair first. Select an app, review the permissions and
choose **Allow and invite**. Your contact opens **App invite** and chooses
**Allow this round** or **Decline app**. **End app** leaves chat connected.
Closing the panel keeps a live session active; choose **End session** to
stop it. Sessions last at most 30 minutes. See [relay privacy and testing
limits](PEERS.md).

## Aliases, scripts and apps

In the Lab try `/alias wave /me waves to $1`, then `/wave fern`. Aliases,
highlights, ignore rules, manual timers and local text operations are covered
in [automation](AUTOMATION.md).

For a local counter, enter `/script on bell contains kettle => inc %tea`
in a Lab channel, then `/script test kettle` and `/script get %tea`.
Remove it with `/script off bell`. The test updates real session counters
without sending anything. See [routines and conditions](AUTOMATION.md#local-scripting).

Open the [plugin marketplace](PACKAGES.md) with `/catalog`.
Select **Maple tea break**, review its key and channel access, then choose
**Install / update**. This stops running apps and expires grants. In `#lounge`,
enter `/demos maple`, approve access, choose **Open** and then **Dock**.
Send `!maple tea` or `!maple cider` to [see the tally](docs/screenshots/maple.png).
For any other publisher, verify the full key independently before installing.

`/demos` browses examples, `/plugin` manages packages and grants, and
`/app id` opens an enabled app. Try `/demos studio` in **#lounge**, review its
permissions and choose **Allow & open**. Signal Studio demonstrates a pixel
canvas, table and local form; it requests anonymous channel activity and local
app storage. Its selected scene and note count persist, not note text or
activity. Use **Dock** to keep its panel beside chat or **Pop out** to open it
in a separate window. Closing a panel does not itself revoke a grant.

`/demos faq` offers an automatic channel FAQ. After explicitly approving its
`channel.commands` and `channel.reply` permissions for the selected channel,
users can ask `!faq help`, `!faq join`, `!faq me`, or `!faq rules`. Replies are
public, scoped to that channel and rate-limited; use **Pause** or disable the
app to stop them. Never put secrets in public chat. Other apps may request
different access: read the review screen before enabling.

Use `/plugin reload` or **Rescan packages** after changing local packages.
Developers can launch with `--watch-plugins` to rescan on edits. A rescan
stops all apps and expires previous grants. Review each app before enabling
it again. `/reload` refreshes the current theme.

`/plugin disable <id>` stops one app. Native apps require explicit executable
approval. `--isolated-app` requires Windows AppContainer, Linux bubblewrap
or macOS Seatbelt; `--native-app` grants your full user privileges. See the
[plugin walkthrough](plugins/README.md), [signed packages](PACKAGES.md)
and [widgets](WIDGETS.md).

## Artwork and type

Open `/effects` to switch between Phosphor, Hybrid and Smooth. Customize pixel
labels, chat, controls, lighting, scanlines, header artwork and motion independently.
The About reel and the Ritz and Vermont scenes respect the motion switch and system
reduced motion. Scenery pauses in the background. The header is hidden in
narrow panes. Use `/theme Ritz` to try the theater with a saved profile.
Use `/theme` to choose a palette, `/theme Ember` to switch directly and
`/reload` after editing a pack. See [theme inheritance and validation](themes/README.md).

The app embeds iarsee Pixel and iarsee Display, two icon sets, 12 nickname
sprites and [five seasonal landscapes](docs/screenshots/landscapes.png) alongside
the classic headers. Short plain ASCII chat uses a
device-pixel glyph atlas by default. Wrapped, styled or multilingual text uses
native shaping. Geist is bundled under the [SIL Open Font License](assets/OFL.txt).
The portable version requires no system font installation.

## Screenshots

[Getting started](docs/screenshots/welcome.png) · [Credits](docs/screenshots/credits.png) · [Plugin manager](docs/screenshots/plugins.png)

![Ritz About reel](docs/screenshots/ritz.png)

[Directory](docs/screenshots/ritz-directory.png) · [WHOIS card](docs/screenshots/ritz-whois.png) · [Script Studio](docs/screenshots/ritz-studio.png) · [Desktop](docs/screenshots/ritz-desktop.png) · [Shortcuts](docs/screenshots/ritz-keys.png) · [Unread inbox](docs/screenshots/ritz-unread.png)

[Themes](docs/screenshots/themes.png) · [Detached chat](docs/screenshots/detached.png) · [Local scripting](docs/screenshots/scripting.png) · [Trusted contacts](docs/screenshots/peers.png)

![Signal Studio](docs/screenshots/studio.png)

[Studio in a separate window](docs/screenshots/popout.png) · [Channel FAQ](docs/screenshots/faq.png)

![Channel manager](docs/screenshots/channel.png)

Earlier previews: [Genesis](docs/screenshots/genesis.png) and [Supernintendo Chalmers](docs/screenshots/chalmers.png).

## More guides

- [Layout and restoration](LAYOUT.md) · [Saved SASL logins](CREDENTIALS.md)
- [Automation](AUTOMATION.md) · [Channel manager](CHANNELS.md)
- [Signed local packages](PACKAGES.md) · [App widgets](WIDGETS.md)
- [Plugins](plugins/README.md) · [Trusted contacts and peer experiments](PEERS.md)
