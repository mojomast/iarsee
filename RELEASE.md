## iarsee 0.2.0 · Independence — unreleased

The integration branch adds a welcome panel with a shortcut to saved
messages and device management, private direct
LAN rooms, an independent device identity and two consent-based room apps.
If a connection breaks while both clients are open, the same two devices can
[reconnect](GUIDE.md#reconnect-after-an-interruption) with a fresh invitation.
The interrupted chat and draft stay read-only. Each new session needs fresh
app approvals. You can also save separate encrypted chat and draft copies
for offline review. The optional [protected outbox](GUIDE.md#queue-text-for-delivery-after-restart)
lets two saved devices queue text offline and exchange it after restarting.
Each person reviews a fresh connection and can send the first queued
message or receive only. Ordinary live chat still ends on exit.

Create and simulate a poll in [App Studio](docs/app-studio.md), customize
a [workspace](docs/workspace-manager.md) or draw a sprite. Each tool
can exchange unencrypted JSON files. A saved device can keep one encrypted
project and one template through an explicit save and review. Two matching
clients can offer a compact Studio poll or counter in a verified room and
exchange custom tab layouts. Each new session requires fresh approval.
Interrupted Studio sessions can recover in memory while both clients remain
open. Both people must renew sharing and explicitly sync their earlier edits.

The Tailcat preview includes resumable transfers and paired definitions.
The three-person MLS and asynchronous mailbox experiments remain isolated
from the desktop. See [privacy and delivery](docs/privacy-and-delivery.md),
[setup](GUIDE.md#private-lan-rooms) and the [release gates](docs/independence.md).
No public Independence build has been issued.

## iarsee 0.1.4 · Ritz — desktop preview

[Download Ritz](https://github.com/mojomast/iarsee/releases/tag/v0.1.4) for Windows, Linux or macOS. Start offline in **iarsee Lab**, then use **Ctrl+N** (**⌘N** on macOS) to connect when you're ready.

![Ritz in the offline Lab](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.4/docs/screenshots/ritz-workspace.png)

### Choose a package

Back up your previous installation and data. Compare the SHA-256 of your download with [SHA256SUMS.txt](https://github.com/mojomast/iarsee/releases/download/v0.1.4/SHA256SUMS.txt) before opening it. Checksums verify file integrity only.

| Platform | Package and installation |
| --- | --- |
| Windows x64 | Run `Get-FileHash .\iarsee-0.1.4-Ritz-Windows-x64.zip` in PowerShell. Extract the entire unsigned ZIP to a new writable folder and run `iarsee.exe`. |
| [Linux x86_64](LINUX.md#installation) | Use the unsigned `.deb` on Debian or Ubuntu, or extract the `.tar.gz` and run `bin/iarsee`. Check the file with `sha256sum`. |
| [macOS universal](MACOS.md#installation) | Use `shasum -a 256` on the DMG or ZIP. Copy `iarsee.app` to Applications. The Apple silicon and Intel build is ad-hoc signed without Developer ID or notarization. Gatekeeper may block launch. |

### New since Vermont

- Browse `/list`, open WHOIS cards, and review channel changes. Server denials for operator privileges, channel membership and sending appear in the affected channel and Status.
- Step through local scripts in **Script Studio**. Browse the signed marketplace on request and review permissions separately after installation.
- Bookmark friends, see shared-channel presence and set up experimental encrypted rooms for three or four verified devices.
- Try the Ritz skyline, pixel portraits, custom colors, an unread widget and remappable function keys. Vermont and the other five themes remain available.
- Jump to unread conversations and search by sender or mention. Long history pages now scroll without overlapping rows. With channel logging enabled, scheduled messages and automatic FAQ replies appear in saved history.

### Try Ritz in the offline Lab

1. Press **F4** to browse channels or enter `/whois fern`.
2. Press **F6** to step through a local example in Script Studio.
3. Press **F9** to change the palette or add the draggable unread widget.
   Open `/avatars` to draw nickname portraits and **F1** for the new reel.
4. Try `/search from:fern tea`, `/unread` and `/keys` for [shortcuts](GUIDE.md#ritz-shortcuts).

### Before going online

Connections, logging and plugin activation remain opt-in. `/catalog` can
check a GitHub-hosted index on request. Verify publishers independently.
`/links` requests an image only when you choose **Load image**; the site
receives your IP address. Browser navigation follows the browser's own rules.

`/friends` includes experimental three- and four-person Tailcat rooms.
Everyone must verify device keys separately. The host reads and forwards
messages and controls attribution. Keep invitations out of IRC. Public relay,
physical multi-monitor and native credential-store testing remain open.
See [peer limits](PEERS.md), [links](LINKS.md) and [package trust](PACKAGES.md).

### Verification and limits

Two Windows clients on one PC exercised live IRC over TLS on Libera.Chat, including moderation, private chat, a quiz and a shared poll. A follow-up run verified permission errors and opt-in logging for timers and FAQ replies. The offline Lab covered history pagination, wrapping and both layout densities.

Native builds and automated checks cover all three platforms. Linux X11 and Wayland sessions, macOS Finder and Gatekeeper behavior, and cross-device peer sessions still need hands-on testing. Native plugins start locked. See the [user guide](GUIDE.md), [plugin permissions](plugins/README.md) and [desktop checklist](PORTING.md).

---

## iarsee 0.1.3 · Vermont — Windows x64 preview

Press **F1** for Vermont’s animated changelog and credits. **Space** pauses the reel, **Left/Right** jump between sections, and **Replay** starts over. Turn off motion in `/effects` for a scrollable reader.

![Vermont release reel](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.3-windows.1/docs/screenshots/vermont.png)

### Start here

1. Download `iarsee-0.1.3-Vermont-Windows-x64.zip` from **Assets**. The Windows x64 executable is unsigned. Compare `Get-FileHash .\iarsee-0.1.3-Vermont-Windows-x64.zip` with the attached SHA-256 file.
2. Extract the complete ZIP to a new writable folder and run `iarsee.exe`. Keep your earlier folder and data as a backup. Startup is offline in **iarsee Lab**.
3. Try `/start` and `/detach` in **#lounge**. Use **Ctrl+N** when you’re ready to connect. Logging and plugins start disabled.

### New since Supernintendo Chalmers

- **Signed plugin browser.** Review local packages in `/catalog`. Try Maple, a separately installable tea-or-cider vote. Install and update expire grants. Approve access separately with `/demos maple`.
- **Local scripting.** Define counters, conditions and channel routines. Use `/script help` and test events in the Lab.
- **Independent chat windows.** Move a channel or private conversation to another monitor with `/detach`. Each window has its own composer and scroll position.
- **Trusted contacts.** Use `/peers` for temporary encrypted Tailcat chat and consent-based file transfers up to 16 MiB.
- **Vermont artwork.** Five new channel scenes change with the seasons. Use `/theme Vermont` if your profile has another palette saved.

### Preview limits

Contacts is experimental. Verify keys over a separate secure channel and keep invitations out of IRC. The relay sees IP addresses. Private-relay tests cover pairing, messaging, consent and overwrite prevention. Public-relay and cross-network use still need two-device testing. [Read the limits](https://github.com/mojomast/iarsee/blob/v0.1.3-windows.1/PEERS.md).

Native apps start locked. `--isolated-app` requires a compatible executable and Windows file permissions. `--native-app` grants full user access. The browser uses local folders only. Scripts do not run arbitrary `.mrc` files.

This preview contains Windows binaries. [Linux and macOS](https://github.com/mojomast/iarsee/blob/v0.1.3-windows.1/PORTING.md) have separate native packaging and verification steps.

[User guide](https://github.com/mojomast/iarsee/blob/v0.1.3-windows.1/GUIDE.md) · [Plugin permissions](https://github.com/mojomast/iarsee/blob/v0.1.3-windows.1/plugins/README.md) · [0.1.2](https://github.com/mojomast/iarsee/releases/tag/v0.1.2-windows.1) · [Genesis](https://github.com/mojomast/iarsee/releases/tag/v0.1.0-preview) · [Report a bug](https://github.com/mojomast/iarsee/issues)
