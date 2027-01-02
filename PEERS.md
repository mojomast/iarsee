# Trusted contacts and peer-to-peer transport

## Independence private LAN rooms

Use [the room walkthrough](GUIDE.md#private-lan-rooms) for `/rooms`.
This two-device preview has its own identity, composer and in-memory
live history. A public device card (`iarsee-device-v1.`) and one-use invitation
(`iarsee-room-v1.`) establish a direct TLS 1.3 connection after fingerprint
review. The invitation discloses the host endpoint and device information.
Only manual private, link-local or loopback IPv4 is supported. There is no
automatic discovery, relay fallback or native connection to IRC.

Manual reconnect is available while both clients retain the same interrupted
session. Each checks a fresh invitation against the original device pins.
Inside the new mutually authenticated TLS connection, both must identify
the same interrupted session before chat opens. This links the sessions
for the two participants. A normal join cannot complete a reconnect.
The new session has independent receipts and app grants. No pending live text,
board edits or checklist data is replayed.

Saving the device protects its private key with a separate OS-vault-backed
store. It does not save peer trust, chats or app contents. A profile backup
alone is insufficient to restore the device; an older valid snapshot may
still be accepted. Compare both fingerprints again when pairing.
Explicit draft and chat saves each use a separate encrypted database and
fresh vault key. Each copy records the full SHA-256 digest of that session's invitation
and both authenticated device pins. A new invitation creates a different
session. Recovery is offline, requires manual review and restores no grants.
The chat copy holds up to 128 messages and their historical delivery labels.
It omits display names, the composer, queues, app data and permissions.
The profile reveals the presence and approximate size of each saved copy.
Deleting a copy removes its key first; an interruption can leave an encrypted
file blocking a new save. Backups and clipboard history can retain copies.

The [protected outbox](GUIDE.md#queue-text-for-delivery-after-restart)
uses a dedicated encrypted database and vault key. Set it up in a live
chat using a private `iarsee-outbox-v1.` code. Each side stores the same
random outbox ID and both device fingerprints. After restart, restore
the device manually. Both devices must be reachable for each reviewed
exchange. Each can send one queued message or receive only. A lost
receipt leaves the same message available for an explicit retry.
The Contacts commands below use different keys, invitations and transports.

## Tailcat development build

**Use an updated build on both sides.** One-to-one invitations now carry
a `.v2` suffix and use a matching v2 session handshake. Older one-to-one
invitations are rejected. Group rooms keep the Ritz protocol. This has no
effect on normal IRC connections. The Lab starts offline, and opening any
of these panels does not contact a relay.

### Remember your own device

1. Open `/friends` → **Trusted devices**. Every launch starts with a new
   temporary key. To keep it, choose **Save my current identity**. An
   existing vault entry cannot be overwritten.
2. After restarting, choose **Restore saved identity** before creating or
   accepting an invitation. Verify the displayed public key. If another
   person's key changes, compare it independently before updating their pin.
3. **Forget saved identity…** asks for confirmation. Deletion starts a new
   temporary identity. Tell your contacts to verify the new key. Finish
   pending invitations, sessions and rooms before changing your identity.

The key is scoped to the canonical data directory. Moving a portable
installation or changing `IARSEE_DATA_DIR` can select a different account.
Restore or remove an old entry using its original directory. Storage uses
[Windows Credential Manager](https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credwritew),
[macOS Keychain](https://developer.apple.com/documentation/security/keychain-services)
or the Linux [Secret Service](https://specifications.freedesktop.org/secret-service-spec/latest-single/)
with an unlocked, persistent default collection. A locked or unavailable
vault leaves the current key unchanged. There is no plaintext fallback.
Use a trusted OS account: software with access to the same vault may be
able to read the key.

Saving another person's public key is separate. In `/peers`, choose
**Invite a contact** to select a saved device or enter a verified key.
When joining, a matching pin is identified during review. Always compare
the complete key through a separate authenticated channel. Forgetting a
device ends a matching active or pending connection in this client.

### File manager

Open `/transfers` after pairing. Queue up to four files including the
current upload. Files are read when their turn arrives; keep them in a
trusted local directory and leave them unchanged. One file in each
direction can be active. Each offer shares its basename, size and SHA-256
digest. The recipient must select a new absolute local destination for
each accepted offer. The host verifies the full digest before publishing
by a no-overwrite hard link. Use a local filesystem with hard-link support.

The manager shows byte progress, consent, pause, completion and errors.
Either side can pause; both must release any pause they set. Data already
in flight can arrive after pausing. Cancel before final publication or
receipt confirmation. The limits are **16 MiB per file, eight offers and
64 MiB per direction**. An outstanding offer times out the session after
about three minutes, including time spent paused.

After an unexpected disconnect, one partial download can remain in RAM
for ten minutes. The original save path and permission are discarded.
Pair again using the same two keys. Re-offer the identical file (name,
size and digest). Choose a new destination and **Accept and resume**, or
**Start over** to download from zero. The sender learns the accepted byte
offset. Use **Discard download** in `/transfers` while disconnected to
clear it early. Changing identity, quitting or cancelling the transfer
also discards its partial data. There is no unattended reconnect or disk
checkpoint. This protocol runs inside the existing encrypted session;
it does not send [DCC](https://modern.ircdocs.horse/dcc.html) requests.

### Paired apps

Open `/peerapps` to play both roles offline or review a live app with a
verified contact. Choose **Allow and invite** and have the other person
choose **Allow this round** within 90 seconds. **End app** revokes the
round without closing chat. Hiding a live panel keeps the session active.
Disconnecting clears round state and grants. Every new round requires
new approval, including a rematch with a pinned device.

The [example definitions and authoring guide](demos/ready-board/README.md)
cover Orbit Drop, Ready Lights, Twin Switches and Pixel Together. Load
custom JSON separately on each computer. Even whitespace matters. The host
matches a digest covering the protocol, app ID, version and exact definition
bytes. A match establishes consistency, not authorship. Use trusted local
files. No app definition, remote UI, executable code or arbitrary chat text
is accepted through the app channel. The host renders local labels and
enforces turns, valid actions and sequence numbers. IRC, filesystem and
socket access are unavailable to these definitions.

One round can be active at a time. A session tracks up to 16 app invitations.
Limits include 255 moves per round, 256 bytes per move, 12 incoming app
packets per second and 4 KiB per encrypted app payload. Each direction
allows at most 4,096 app frames and 4 MiB per session. Malformed or
out-of-order actions end the round. The JSON parser applies size and schema
limits consistent with [RFC 8259 §9](https://www.rfc-editor.org/rfc/rfc8259#section-9).
The [Tailcat transport](https://docs.rs/tailcat-rust/0.2.2/) uses the fixed
NYC relay described below; relay operators see IP addresses and timing.
Testing on separate physical devices and public relays remains open.

## Ritz: friends, trusted devices, and group chat

Open **Friends** with `/friends`. The **Friend list** saves an IRC nickname
for the selected live server endpoint and transport (TLS or plain IRC) when
you choose **Save friend locally**. Presence means the nickname is visible
in a shared, joined channel on a matching live connection. “Not seen”
doesn't mean offline. Presence uses channel membership the client already
receives; it does not send queries, track renames, or identify the person
behind a nickname. The demo and disconnected sessions do not count.

Under **Trusted devices**, copy your current public key and compare full keys
with each participant through a separate authenticated channel. A local label
and **Key matches · save locally** pin that exact key. IRC nicknames and
saved friends never establish device trust. In the released Ritz build,
the private identity changes every time it starts. Verify and save a restarted
device's new key explicitly, and forget its old pin. Saving a pin does not
connect to anyone or change `/peers` pairing and file consent.

### Start or join a group

1. The host selects two or three trusted guest keys in **Group chat** and
   chooses **Host this roster · connect**. The host shares each guest's
   separate, single-use invitation privately with that guest. Keep all
   invitations out of IRC.
2. Each guest pastes their invitation into the masked field and chooses
   **Inspect group invitation**. Compare the displayed host and every other
   key to the independently verified roster. Everyone must pin all the other
   participants' current keys. **Accept roster · connect** starts that guest's
   connection; inspecting or declining does not connect.
3. The host verifies each guest on a separate encrypted Tailcat stream and
   checks each recipient's invitation. Guests compare the complete roster sent
   over the encrypted connection to the one they approved. The room waits for
   every participant. **End group**, a participant disconnecting, or forgetting a
   device in the current roster ends the room. Changing its membership requires
   a fresh room and fresh consent.

**The room host can read and relay every message** and is trusted by guests
to report who sent it. Guests do not connect directly to each other, and
sender attribution from the host is not independently authenticated by other
guests. Tailcat encrypts each host–guest link. As with `/peers`, the fixed
NYC relay can see connecting IP addresses and connection metadata.

The books are stored in a local SQLite file, `social/ritz.sqlite3` under
iarsee's data directory (`IARSEE_DATA_DIR` when set), without cloud sync. The
database contains readable local nicknames, endpoints, labels and pinned
public keys. Presence, messages, private keys and invitations are never
saved there. The IRC composer's existing invitation guard also recognizes
Ritz invitations. Clear clipboard and clipboard history after sharing.

One room or `/peers` connection can use the current identity at a time.
Group invitations expire after two minutes, rooms after 30 minutes. Group
messages are limited to 4 KiB each and a room relays at most 1,024 messages
or 1 MiB of text. There are no group file transfers, saved conversations,
offline delivery, or automatic reconnections. Public-relay use and the full
native UI workflow still need testing on separate machines.

## Vermont: trusted contacts

The native Contacts panel in **iarsee 0.1.3 Vermont** opens one temporary, encrypted Tailcat session for two people who already trust each other. It uses `tailcat-rust` 0.2.2 and Tokio in the desktop host. Chat and files stay in this panel, separate from IRC and extensions. Closing a session discards its in-memory state; there is no peer history, offline delivery, or automatic session reconnect.

1. Open `/peers` on both clients. Use **Copy my key** and compare the full **public keys** in person or through an already authenticated, end-to-end encrypted channel. Each client has an in-memory key that changes when iarsee restarts. An IRC nick, account, or hostmask does not verify a key.
2. The inviter enters the verified recipient key and chooses **Create invitation** to connect to the relay. Share the resulting invitation through the same out-of-band channel. It contains a secret: keep it out of IRC, including direct messages, tags, bots, and scrollback.
3. The recipient pastes the invitation into Contacts and compares the displayed host key with the key verified independently. Join only if they match. The inviter admits only the recipient key, and each side checks its authenticated peer before accepting any chat or files.
4. After connecting, send chat or choose **Share a file** and enter a full local path. An offer shows a basename and byte count. To receive it, enter a new absolute path including the filename and choose **Accept and save**. The recipient can decline without creating any file.
5. **End session** cancels a pending invitation or closes the active session. Escape hides the panel and keeps the session active. A session requires a fresh invitation each time; unused invitations last at most two minutes and a session lasts at most 30 minutes. A disconnected contact may take up to about 20 seconds to detect the loss of its peer. Ending cannot recall a file that has already been published to the selected path.

![Trusted contacts before either side connects](docs/screenshots/peers.png)

The IRC composer blocks the Vermont invitation marker to catch accidental
pastes. Use the masked invitation field in Contacts. Clear the clipboard and
its history after sharing; the operating system may keep copies.

### Limits and network behavior

- Vermont uses classic encrypted Tailcat streams through the library’s fixed NYC DERP map region. UDP discovery and direct probes are disabled. Invitations cannot select a relay host, port, certificate pin, proxy, or map URL. A relay operator can see connection metadata and the connecting IP addresses. Relay availability and performance are outside iarsee's control.
- Each side can send chat messages of at most 4 KiB, with a total of 1,024 chat messages and 1 MiB of chat per direction per session. An invitation, a peer session, and an outstanding file offer in either direction are all bounded. A file offer allows at most 16 MiB, eight offers and 64 MiB of offered file sizes per direction per session. An unresolved transfer ends the session after about three minutes.
- The host validates frame sizes, filenames, offer IDs and exact byte counts. Incoming names are display text; they cannot choose a disk path. Vermont buffers accepted transfers within the file size limit. It stages the complete file in the selected directory, then publishes it with an atomic no-overwrite hard link and removes the staging entry. Select a local filesystem that supports hard links, such as NTFS. A process or system crash during publication may leave a `.iarsee-*.part` file in that directory. The recipient never automatically opens a file.
- This is a private preview. The transport and file exchange have loopback-relay tests. Public-relay behavior, cross-NAT use, and the native interaction on two physical machines still need release verification.

## Standalone peer demos from Genesis

| Example | Implementation | What has been exercised |
| --- | --- | --- |
| [Beacon](sdk/beacon/README.md) · portable, locked by default | [`tailcat-rust` 0.2.2](https://docs.rs/tailcat-rust/0.2.2/) and Tokio | A local encrypted round trip with two checked peer identities and a private loopback relay on Windows. No external peers. |
| [Duet](demos/duet/README.md) · source only | Go Tailcat v0.8.0 and an explicit pairing process | Two signal lights, Windows pipe, local relay, permitted and rejected client tests. The public relay and cross-NAT paths remain unverified. |

Both manifests request draft suggestions only. Neither receives channel chat.
Native programs have the same system access as their user. Duet's terminal
helper has its own lifetime: use **End** or stop the terminal helper even
if you have closed iarsee. Never paste an invitation into IRC.

The independent Rust crate targets **classic TCP** compatibility with Go
Tailcat v0.8.0. Its Rust 1.100.1 minimum works with the preview toolchain.
Hybrid invitations and interoperability between the demos and the Vermont
Contacts protocol are outside the preview.

## Terminology

**Decision: use Tailcat for two people who already trust each other.** [Tailcat](https://github.com/tailscale/tailcat) is Tailscale's account-free Go library and CLI using its data plane without its control plane; [Tailscale](https://tailscale.com/docs/reference/connection-types) normally connects devices in a managed tailnet. The desktop host keeps ordinary conversations in IRC and uses the compatible Rust library for its separate Contacts panel.

## Comparison

| Option | Benefits | Costs and limitations |
| --- | --- | --- |
| **Tailcat** | No Tailscale account or administrator rights; out-of-band address exchange; WireGuard-encrypted streams. DERP bootstraps and relays if UDP hole punching fails. The Go library and CLI have Windows support; Vermont uses the Rust implementation of the classic protocol. [Source](https://github.com/tailscale/tailcat) | Peers exchange public and local endpoints during direct-path attempts; DERP sees connecting IPs. Its default address contains a secret bearer capability; never post it publicly. Public relays are rate-limited with no SLA, and API, CLI and wire format have no stability promises. [Source](https://github.com/tailscale/tailcat) |
| **Tailscale** | Existing Windows Tailscale users can use ordinary TCP over their tailnet; direct UDP where possible, peer relay or DERP otherwise; traffic is WireGuard encrypted. [Source](https://tailscale.com/docs/reference/connection-types) | Normal hosted use requires Tailscale identity/tailnet access and client setup; permissions and sharing are separate UX. The Rust application can use sockets but must not assume Tailscale is installed or reachable. Direct connections disclose endpoints to peers; relays see connecting addresses. Hard NAT or blocked UDP can force a slower relay. [Source](https://tailscale.com/docs/reference/device-connectivity) |
| **Iroh** | Native Rust, with documented Windows x86-64 and ARM64 support. Endpoint IDs and tickets support out-of-band invitations; QUIC hole punching attempts direct paths and relay fallback needs no user account on its public infrastructure. [Rust](https://docs.iroh.computer/languages/rust), [tickets](https://docs.iroh.computer/connect-two-endpoints), [NAT](https://docs.iroh.computer/concepts/nat-traversal) | Direct-path attempts exchange public and local IP addresses with the peer; relays see source IPs. Default N0 also publishes signed endpoint-to-relay records to a public lookup service; tickets can contain direct addresses. Public relays are shared, rate-limited and lack uptime/performance guarantees; custom infrastructure is an operational choice, not a prerequisite for a prototype. [Discovery](https://docs.iroh.computer/connecting/dns-address-lookup), [relays](https://docs.iroh.computer/concepts/relays) |
| **libp2p** | Rust implementation offers composable transports, authenticated connections, multiplexing and protocols; useful if future needs include a broader peer network. [Rust project](https://github.com/libp2p/rust-libp2p) | More application-level assembly: select discovery, NAT traversal and reachable relay services, and define access policies. No inherent vendor account requirement, but a chosen service may require one. Address exposure depends on selected discovery and transport; direct peers and relay operators can see network addresses. Windows support for the exact feature set must be validated; do not assume a built-in public relay service. |
| **WebRTC data channels** | Browser interoperability and NAT traversal via ICE; suitable if browser peers are a firm requirement. Signaling can use an existing channel. [WebRTC](https://webrtc.org/getting-started/peer-connections) | Signaling is not provided by WebRTC; STUN/TURN and any provider credentials must be arranged. ICE candidates can disclose addresses to the peer/signaling path; TURN sees client IPs. TURN relay adds bandwidth costs and latency. [TURN](https://webrtc.org/getting-started/turn-server). [webrtc-rs](https://github.com/webrtc-rs/webrtc) is an async Rust implementation but its recommended release line is pre-1.0; verify Windows, interoperability and API stability for the chosen version. |

Direct paths typically have lower latency and avoid relay bandwidth bottlenecks; they are not guaranteed across restrictive NATs or firewalls. Relay fallback adds a dependency and potentially significant cost at scale. A full mesh of *n* peers requires up to n(n−1)/2 connections, so start with one-to-one sessions and measure before considering groups. None of these transports by itself supplies IRC channel semantics, offline delivery, moderation, or authenticated binding between an IRC nickname and a peer key.

## Research notes for future executable plugin sessions

The following proposals go beyond the declarative paired apps available
in this branch. Native and Wasm channel plugins have no Tailcat session API.

Tailcat's [threat model](https://github.com/tailscale/tailcat/blob/main/SECURITY.md) describes an experimental wrapper originally designed for one person controlling both ends. Limit the first release to a private preview. Even a friend can have a compromised device. Treat a plugin, its data, and its author as separate trust decisions.

**Example:** Two people in `#studio` want to share a tally. They both have a compatible app installed. The channel sees ordinary conversation. The users approve one temporary tally session. Only bounded tally events cross the peer connection. A local-only copy keeps working if either person disconnects.

1. **Pair outside IRC.** In person, scan a QR code in a dedicated pairing screen, or exchange the contact's public key and a fresh invitation through an already authenticated, end-to-end encrypted channel. Verify the key fingerprint together. A saved contact pins a device key. Stop and re-pair on key change. Keep private device keys in Windows-protected storage. Never use a nick, hostmask, account tag, or channel membership as proof of the device.
2. **Invite explicitly.** The host shows the verified device, app ID, protocol version, requested send/receive scope, expiry, and possible IP disclosure. Both users opt in. A plain IRC message may ask “Share a tally?” Optional [IRCv3 client-only tags](https://ircv3.net/specs/extensions/message-tags) can carry an advisory app ID/version. Treat all such offers as untrusted and lossy. No automatic server start, incoming dial, installation, file open or permission grant. Keep the Tailcat address entirely outside IRC, including DMs, tags, scrollback, and bot logs. Do not expose it to extensions, command history, process arguments, diagnostics or telemetry.
3. **Admit one peer.** Retain the Tailcat pre-shared key and generate fresh invitation material. Allow only the paired client key. Check `PeerKey` for accepted connections. The dialing client verifies the server information obtained from the authenticated invitation. Use a single dedicated in-memory service. No shell, port forwarding, local-network access, remote file paths, or generic proxy. The host owns the address and validates inputs before any DNS or network use.
4. **Constrain the app.** The host verifies the peer and exact app protocol and issues an opaque, non-transferable session handle bound to the component instance, peer key, app/version, direction, limits and expiry. Expose only typed app events, never sockets or address material. Start with a tiny versioned tally protocol: one authoritative host, sequenced updates, deduplicated action IDs, snapshot on a gap. Enforce schema, frame size, rate and total byte limits in the host. A plugin can request a session; only iarsee can display the approval prompt. No remote code loading.
5. **End and revoke.** Expire unused invites after two minutes and consume the first approved connection once. Enforce those limits in iarsee. Display a persistent peer indicator and an End button. On expiry, plugin disable/update, disconnect or block, invalidate handles, clear queues, revoke admission and close the listener and endpoint. Delete session material and require new consent for reconnect. “Forget device” also removes the contact pin.

### Release gates

Verify two Windows machines on LAN, separate NATs and blocked UDP. Check DERP fallback, resource use, relay outage, expired/replayed invitations, wrong or changed device, rejected grants, malformed data, plugin crash, helper exit and revocation during a send. Confirm no background peer traffic before opt-in, no exposed local TCP services, and no recorded address material. Direct paths may disclose public and local IP addresses to the peer. Relay operators can see connection metadata. Avoid promising anonymity or relay-only privacy. Require an independent security review before widening the preview.

Keep **Iroh** as an alternative if tracking Tailcat's experimental API becomes too costly. If evaluated, configure discovery and relays explicitly: its [minimal preset](https://docs.iroh.computer/connecting/dns-address-lookup) omits both, while the default N0 preset publishes discovery records.
