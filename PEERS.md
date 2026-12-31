# Peer-to-peer transport options

## What you can try in Genesis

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
It is a candidate for a future Rust peer service. Hybrid invitations and
interoperability between these two demos are outside the preview. The host
design below is proposed work.

## Terminology

**Decision: prototype Tailcat for two people who already trust each other.** [Tailcat](https://github.com/tailscale/tailcat) is Tailscale's account-free Go library and CLI using its data plane without its control plane; [Tailscale](https://tailscale.com/docs/reference/connection-types) normally connects devices in a managed tailnet. The desktop host keeps IRC for conversation. Only the separate demonstrations use Tailcat.

## Comparison

| Option | Benefits | Costs and limitations |
| --- | --- | --- |
| **Tailcat** | No Tailscale account or administrator rights; out-of-band address exchange; WireGuard-encrypted streams. DERP bootstraps and relays if UDP hole punching fails. Windows binaries exist. [Source](https://github.com/tailscale/tailcat) | Go library/CLI, not a native Rust API: a Windows subprocess or C binding adds packaging and lifecycle work. Peers exchange public and local endpoints during direct-path attempts; DERP sees connecting IPs. Its default address contains a secret bearer capability; never post it publicly. Public relays are rate-limited with no SLA, and API, CLI and wire format have no stability promises. [Source](https://github.com/tailscale/tailcat) |
| **Tailscale** | Existing Windows Tailscale users can use ordinary TCP over their tailnet; direct UDP where possible, peer relay or DERP otherwise; traffic is WireGuard encrypted. [Source](https://tailscale.com/docs/reference/connection-types) | Normal hosted use requires Tailscale identity/tailnet access and client setup; permissions and sharing are separate UX. The Rust application can use sockets but must not assume Tailscale is installed or reachable. Direct connections disclose endpoints to peers; relays see connecting addresses. Hard NAT or blocked UDP can force a slower relay. [Source](https://tailscale.com/docs/reference/device-connectivity) |
| **Iroh** | Native Rust, with documented Windows x86-64 and ARM64 support. Endpoint IDs and tickets support out-of-band invitations; QUIC hole punching attempts direct paths and relay fallback needs no user account on its public infrastructure. [Rust](https://docs.iroh.computer/languages/rust), [tickets](https://docs.iroh.computer/connect-two-endpoints), [NAT](https://docs.iroh.computer/concepts/nat-traversal) | Direct-path attempts exchange public and local IP addresses with the peer; relays see source IPs. Default N0 also publishes signed endpoint-to-relay records to a public lookup service; tickets can contain direct addresses. Public relays are shared, rate-limited and lack uptime/performance guarantees; custom infrastructure is an operational choice, not a prerequisite for a prototype. [Discovery](https://docs.iroh.computer/connecting/dns-address-lookup), [relays](https://docs.iroh.computer/concepts/relays) |
| **libp2p** | Rust implementation offers composable transports, authenticated connections, multiplexing and protocols; useful if future needs include a broader peer network. [Rust project](https://github.com/libp2p/rust-libp2p) | More application-level assembly: select discovery, NAT traversal and reachable relay services, and define access policies. No inherent vendor account requirement, but a chosen service may require one. Address exposure depends on selected discovery and transport; direct peers and relay operators can see network addresses. Windows support for the exact feature set must be validated; do not assume a built-in public relay service. |
| **WebRTC data channels** | Browser interoperability and NAT traversal via ICE; suitable if browser peers are a firm requirement. Signaling can use an existing channel. [WebRTC](https://webrtc.org/getting-started/peer-connections) | Signaling is not provided by WebRTC; STUN/TURN and any provider credentials must be arranged. ICE candidates can disclose addresses to the peer/signaling path; TURN sees client IPs. TURN relay adds bandwidth costs and latency. [TURN](https://webrtc.org/getting-started/turn-server). [webrtc-rs](https://github.com/webrtc-rs/webrtc) is an async Rust implementation but its recommended release line is pre-1.0; verify Windows, interoperability and API stability for the chosen version. |

Direct paths typically have lower latency and avoid relay bandwidth bottlenecks; they are not guaranteed across restrictive NATs or firewalls. Relay fallback adds a dependency and potentially significant cost at scale. A full mesh of *n* peers requires up to n(n−1)/2 connections, so start with one-to-one sessions and measure before considering groups. None of these transports by itself supplies IRC channel semantics, offline delivery, moderation, or authenticated binding between an IRC nickname and a peer key.

## Proposed host-managed trusted-contact sessions

Tailcat's [threat model](https://github.com/tailscale/tailcat/blob/main/SECURITY.md) describes an experimental wrapper originally designed for one person controlling both ends. Limit the first release to a private preview. Even a friend can have a compromised device. Treat a plugin, its data, and its author as separate trust decisions.

**Example:** Two people in `#studio` want to share a tally. They both have a compatible app installed. The channel sees ordinary conversation. The users approve one temporary tally session. Only bounded tally events cross the peer connection. A local-only copy keeps working if either person disconnects.

1. **Pair outside IRC.** In person, scan a QR code in a dedicated pairing screen, or exchange the contact's public key and a fresh invitation through an already authenticated, end-to-end encrypted channel. Verify the key fingerprint together. A saved contact pins a device key. Stop and re-pair on key change. Keep private device keys in Windows-protected storage. Never use a nick, hostmask, account tag, or channel membership as proof of the device.
2. **Invite explicitly.** The host shows the verified device, app ID, protocol version, requested send/receive scope, expiry, and possible IP disclosure. Both users opt in. A plain IRC message may ask “Share a tally?” Optional [IRCv3 client-only tags](https://ircv3.net/specs/extensions/message-tags) can carry an advisory app ID/version. Treat all such offers as untrusted and lossy. No automatic server start, incoming dial, installation, file open or permission grant. Keep the Tailcat address entirely outside IRC, including DMs, tags, scrollback, and bot logs. Do not expose it to extensions, command history, process arguments, diagnostics or telemetry.
3. **Admit one peer.** Use an isolated, pinned Go helper behind private inherited pipes, with a versioned protocol and a kill-on-parent-exit job. Use the [Tailcat library](https://pkg.go.dev/github.com/tailscale/tailcat#Server), retaining the default pre-shared key and generating fresh listener material per invitation. Set `Server.AllowClient` before starting; its nil default admits all clients. Allow only the paired client key. Check `PeerKey` for accepted connections. The dialing client verifies the server information obtained from the authenticated invitation. Use a single dedicated in-memory service. No shell, port forwarding, local-network access, remote file paths, or generic proxy. The helper owns the address and validates inputs before any DNS or network use.
4. **Constrain the app.** The host verifies the peer and exact app protocol and issues an opaque, non-transferable session handle bound to the component instance, peer key, app/version, direction, limits and expiry. Expose only typed app events, never sockets or address material. Start with a tiny versioned tally protocol: one authoritative host, sequenced updates, deduplicated action IDs, snapshot on a gap. Enforce schema, frame size, rate and total byte limits in the host. A plugin can request a session; only iarsee can display the approval prompt. No remote code loading.
5. **End and revoke.** Expire unused invites after two minutes and consume the first approved connection once. Enforce those limits in iarsee. Display a persistent peer indicator and an End button. On expiry, plugin disable/update, disconnect or block, invalidate handles, clear queues, revoke admission, call `DisconnectClient` and close the listener. `AllowClient` alone does not eject an existing connection. Delete session material and require new consent for reconnect. “Forget device” also removes the contact pin.

### Release gates

Verify two Windows machines on LAN, separate NATs and blocked UDP. Check DERP fallback, resource use, relay outage, expired/replayed invitations, wrong or changed device, rejected grants, malformed data, plugin crash, helper exit and revocation during a send. Confirm no background peer traffic before opt-in, no exposed local TCP services, and no recorded address material. Direct paths may disclose public and local IP addresses to the peer. Relay operators can see connection metadata. Avoid promising anonymity or relay-only privacy. Require an independent security review before widening the preview.

Keep **Iroh** as the Rust-native alternative if maintaining a Go helper or tracking an unstable API is too costly. If evaluated, configure discovery and relays explicitly: its [minimal preset](https://docs.iroh.computer/connecting/dns-address-lookup) omits both, while the default N0 preset publishes discovery records.
