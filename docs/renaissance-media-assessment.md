# C34 — Synthetic voice over pinned loopback TLS

**Decision, 2027-01-02, base `352a667`.** Exercise the actual Opus encode,
transport and decode path on synthetic input. Keep the C21 deployment
assessment below as a separate decision. No device access or discovery is
needed for this trial.

* Use [`opus-rs` 0.1.42](https://docs.rs/crate/opus-rs/0.1.42) with the
  default `std` and `heap` features. Its [manifest](https://docs.rs/crate/opus-rs/0.1.42/source/Cargo.toml)
  declares BSD-3-Clause. The pure Rust port avoids per-platform native Opus
  builds. It is younger than the [reference codec](https://opus-codec.org/);
  its release history records interoperability differences, stack pressure
  and fixes for malformed input. Keep codec work on a separate worker.
  Cross-decode against libopus 1.6.1, run conformance vectors, review notices,
  fuzz packet handling and measure stack use before expanding scope.
  [`opus` 0.4.0](https://docs.rs/crate/opus/0.4.0) remains the reference
  binding alternative where CMake and a C compiler are available.
* Bind purpose locally with a private, typed `voice::Invitation` issued by
  the live offering endpoint. The guest checks that the offer is current,
  both device pins match and the address is 127.0.0.1. The existing direct
  transport authenticates the exact unmodified invitation through its
  [ALPN](https://www.rfc-editor.org/rfc/rfc7301) check and mutual TLS pins.
  ALPN here identifies the invitation; the voice purpose and payload map
  depend on the same-process capability. There is no portable invitation
  text or registered Opus ALPN identifier. A cross-process design needs
  authenticated signaling for purpose and media parameters.
* Use [WebRTC.rs `rtp` 0.17.5](https://docs.rs/crate/rtp/0.17.5) (2026-12-25,
  MIT OR Apache-2.0) for [RTP v2](https://www.rfc-editor.org/rfc/rfc3550#section-5.1)
  serialization and parsing. The fixed out-of-band assignment is
  `a=rtpmap:111 opus/48000/2`, `a=ptime:20`. PT 111 is dynamic. The
  [RFC 7587](https://www.rfc-editor.org/rfc/rfc7587#section-7) mapping uses
  two channels even for mono. Each 320-sample 16 kHz source frame advances
  the 48 kHz clock by 960, including skipped periods. Only sent packets
  consume sequence numbers. Randomize SSRC, initial timestamp and sequence,
  handle wrap, and mark the first packet of each
  [talkspurt](https://www.rfc-editor.org/rfc/rfc3551#section-4.1).
* [RFC 4571 §2](https://www.rfc-editor.org/rfc/rfc4571#section-2) adds
  a two-octet big-endian length before each RTP packet on the TLS stream.
  Idle sends nothing. Ignore incoming null packets. Orderly termination
  uses [TLS close_notify](https://www.rfc-editor.org/rfc/rfc8446#section-6.1);
  EOF inside a frame fails. The test implements the RTP data path only.
  It omits RTCP, SDP exchange, SRTP and clock synchronization. TCP can stall
  subsequent packets behind a delayed segment.
* For networked calls, [WebRTC](https://www.w3.org/TR/webrtc/) supports
  media negotiation and real-time transport. [ICE](https://www.rfc-editor.org/rfc/rfc8445)
  checks candidate paths; authenticated signaling and relay provisioning
  remain separate obligations. Follow [RFC 8827](https://www.rfc-editor.org/rfc/rfc8827)
  for consent and DTLS-SRTP. This test requires neither candidates nor relays.
* For later devices, [CPAL](https://docs.rs/cpal/0.18.2/cpal/) exposes
  host/device/stream selection. Recheck consent and invalidate routes on
  replacement; browser equivalents are documented in [Media Capture and
  Streams](https://www.w3.org/TR/mediacapture-streams/). For independent
  clocks evaluate [Rubato asynchronous resampling](https://docs.rs/rubato/5.2.0/rubato/)
  with preallocated buffers and bounded drift correction. The [WebRTC
  Audio Processing Module](https://webrtc.googlesource.com/src/+/refs/heads/main/modules/audio_processing/g3doc/audio_processing_module.md)
  offers echo cancellation, noise suppression and gain control. Echo
  cancellation requires a synchronized playback reference. Qualify delay,
  double-talk and noise distortion separately. None of these adapters run here.

### Native test controls

In the synthetic voice lab, choose **Start loopback** and accept the guest
separately. Unmute one endpoint and hold **Hold to send tone**. Check that
the other endpoint counts decoded frames. Release, deafen, hold and end
the pair. The sink measures the signal silently. The separate manual demo
does not establish a connection.

`iarsee_native::voice` uses these dependencies:

```toml
opus-rs = "=0.1.42"
rtp = "=0.17.5"
webrtc-util = { version = "=0.17.5", default-features = false, features = ["marshal"] }
getrandom = "=0.3.4"
```

[`webrtc-util`](https://docs.rs/webrtc-util/0.17.5/webrtc_util/marshal/)
supplies the packet traits. [`getrandom`](https://docs.rs/getrandom/0.3.4/getrandom/fn.fill.html)
initializes the RTP counters and source identifier.

Create two `voice::Endpoint::new()` values only after explicit local test
selection. Exchange their `card()` strings privately. Call `host(&guest_card)`
and poll `snapshot().invitation` (`Option<voice::Invitation>`). Pass it
directly between the two local controls. After local acceptance, call
`answer(&invitation, &host_card)` on the guest. Both start muted. Forward
`set_focused`, `set_muted`, `set_deafened` and `push_to_talk` transitions,
including key-up. `hold` and `resume` are local. Display `phase`, `sent`,
`played`, `peak`, `transmitting` and `error` from the snapshot. `hang_up`
or drop ends the session. Discard ended endpoints and their invitations.

Each endpoint reserves an 8 MiB worker stack. Setup expires in 60 seconds.
The media budget is 3,000 source periods (60 seconds nominal), at most
3,000 inbound frames including nulls and a 90-second overall deadline.
Each write and partial frame has a two-second deadline. The receiver
accepts one SSRC, contiguous sequence numbers and 20 ms timestamp multiples
with marked gaps. It limits RTP to a fixed 12-byte header and a single
2–256 byte mono [Opus frame](https://www.rfc-editor.org/rfc/rfc6716#section-3.1).
The measuring sink discards PCM after each frame. An in-flight write can
finish after mute. Timing and sizes can reveal activity. Run native voice
unit tests, the `voice_call` integration test and the invitation compile-fail
doctest with dependencies available offline. Scope is software loopback only.

## C21 — One-to-one voice integration assessment

**Reviewed 2027-01-01 against `da36c80`.** All links below are public upstream
documentation consulted on that date. Release dates indicate recent maintenance;
they do not establish ongoing support or security clearance. This is a desk
review. No packages, devices, builds, calls or services were used.

## Recommendation

Evaluate **str0m plus `opus` backed by bundled libopus** in an optional host
adapter, starting with synthetic frames and a virtual clock. Keep `room-core`
independent of the runtime, native libraries and platform permissions. Its
`VoiceCall` decides consent; `levels` and `timing` provide observations only.
Keep voice disabled by default. If relay-only connectivity is required for
the first deployment, compare WebRTC.rs before committing to str0m: obtaining
and maintaining relay allocations would otherwise fall to the host.

## Options and dependencies

| Candidate and release evidence | Integration consequences |
| --- | --- |
| [str0m 0.26.0](https://docs.rs/crate/str0m/0.26.0), 2026-11-22; MIT OR Apache-2.0; [Rust 1.89](https://docs.rs/crate/str0m/0.26.0/source/Cargo.toml) | The host supplies time and packets and drains events and deadlines. This supports deterministic tests but makes scheduling, interface selection, candidate gathering and TURN allocation host responsibilities. Encoding, decoding and capture are separate. Default provider `aws-lc-rs` adds native build inputs; Windows CNG and Apple CryptoKit backends are platform-specific alternatives. Qualify one provider and its toolchain per target. |
| [WebRTC.rs `webrtc` 0.21.5 and 0.22.0-alpha.2](https://docs.rs/crate/webrtc/0.22.0-alpha.2), 2026-12-22 and 2026-12-24; MIT OR Apache-2.0 | The alpha documents Rust 1.89, a background driver, Tokio and `ring` defaults, optional smol, TURN over TLS and a mock runtime. It reduces host scheduling work but adds task cancellation and runtime lifecycle obligations. The mock API lacks stability guarantees. Verify features on the exact non-alpha version before selecting it. |
| [`opus` 0.4.0](https://docs.rs/crate/opus/0.4.0), 2026-08-23; MIT OR Apache-2.0 | Safe Rust interface to native libopus. Its `opusic-sys` dependency is a version range. Lock and inspect the actual resolution. The wrapper [exposes no feature switches](https://docs.rs/crate/opus/0.4.0/features) for a system-library build. |
| [`opusic-sys` 0.7.9](https://docs.rs/crate/opusic-sys/0.7.9), 2026-11-29; [BSD-3-Clause](https://docs.rs/crate/opusic-sys/0.7.9/source/Cargo.toml) | Bundles C sources targeting [libopus 1.6.1](https://opus-codec.org/downloads/) (2026-01-14), with a documented patch. Requires CMake and a target C compiler. System linking via `pkg-config` or `OPUS_LIB_DIR` needs a binding configuration that disables bundling throughout the dependency graph. That shifts version and ABI checks to packaging. Avoid direct unsafe bindings in room-core. |

The [Opus licensing page](https://opus-codec.org/license/) describes the
reference implementation's three-clause BSD terms and separate royalty-free
patent grants with conditions. Preserve notices, review the bundled patch,
patent terms and all transitive licenses for the chosen distribution. Assign
an owner to track native codec and provider fixes and rebuild bundled copies.

For a later desktop adapter, [CPAL 0.18.2](https://docs.rs/crate/cpal/0.18.2)
(2026-08-16, Apache-2.0) documents WASAPI on Windows, CoreAudio on macOS and
ALSA on Linux. Linux needs ALSA development files even with optional backends.
Stage matching SDKs and linkers; omit optional ASIO and JACK initially.
OS permission prompts, packaging declarations, sandbox access, sample-rate
conversion and device replacement still need per-platform qualification.

## Offline preparation and connectivity

1. For a separately approved evaluation, pin the Rust toolchain, targets,
   dependency lockfile and features. Prepare a reviewed source bundle with
   [Cargo vendor](https://doc.rust-lang.org/cargo/commands/cargo-vendor.html)
   and its source-replacement configuration. Include checksums, notices,
   native sources, patches, CMake, compilers, SDKs and provider prerequisites.
2. On a clean offline runner, require Cargo's
   [`--frozen`](https://doc.rust-lang.org/cargo/commands/cargo-build.html)
   mode and block egress for build scripts and native tools as well. Verify
   each architecture and runtime library closure without a warm cache.
3. Synthetic evaluation needs no discovery or relay. A later LAN-only mode
   needs authenticated signaling and a reachable peer on an allowed interface.
   Disable public STUN/TURN defaults and external discovery. Direct paths can
   fail across NATs or firewalls. Report that failure locally; never silently
   switch to a third party. A separately configured self-hosted TURN service
   would require capacity limits, expiring credentials and operator disclosure.

## Consent, privacy and security

- Show the verified peer and route implications before sharing candidates.
  Require local initiation and explicit remote acceptance, or explicit local
  answer for incoming calls. Request OS microphone permission only following
  a local action. A prior OS grant cannot answer a call. Denial, cancellation
  or stale session events must leave input closed. Show persistent input and
  transmission indicators and an immediate stop control.
- Recheck `may_transmit` before accepting input and sending queued frames;
  check `may_play` before output. Flush pending work on revocation. Hold and
  deafen block both directions; input mute and focus loss stop transmission.
  Device change revokes permission and holds an answered call. Require explicit
  resume and a fresh press after interruption. End on peer loss and discard
  late callbacks. Silence detection must never start transmission.
- Direct ICE candidates can reveal local or public addresses. Relay-only
  operation can hide direct addresses from the peer but exposes connection
  metadata to the operator. Fail closed if a required relay is unavailable.
  Keep PCM, encoded media, SDP, addresses, credentials and fine-grained timing
  out of persistence, logs and crash reports. No recording or analytics by
  default. See [RFC 8828](https://www.rfc-editor.org/rfc/rfc8828) (2021-01).
- Bind offers, answers, ICE updates and certificate fingerprints to the
  authenticated room member and fresh session. Reject mismatches and stale
  updates; require the stack's DTLS-SRTP protection. Authenticate signaling
  independently of transport establishment. See
  [RFC 8827](https://www.rfc-editor.org/rfc/rfc8827) (2021-01).

## Resource bounds and unresolved evidence

Start with one mono stream, 20 ms at 48 kHz: 960 signed 16-bit samples,
1,920 bytes per PCM frame, 50 frames/s. A proposed five-frame queue costs
9,600 bytes and up to 100 ms per direction before codec and driver buffers.
Drop stale frames on overload. Measure latency before accepting that cap.
Bound signaling bytes, candidate counts, negotiation time, packet rate,
decoder output and worker queues. Keep allocation, blocking and codec work
off audio callbacks. Reject unsupported packet durations before decoding.

[RFC 7587](https://www.rfc-editor.org/rfc/rfc7587) (2015-06) specifies the
48 kHz Opus RTP clock and permits packets up to 120 ms. At 48 kHz that can
mean 5,760 samples per channel, twice the current `levels` limit. Negotiate
and enforce the supported subset. `PacketTiming` assumes increasing `u64`
sequences and monotonic microseconds. Real RTP requires sequence and timestamp
wrap handling, reordering policy and a bounded playout buffer. Its current
mean interval variation alone cannot determine playout delay.

**Decision before integration:** demonstrate synthetic interoperability,
permission revocation with queued work, malformed input rejection, bounded
memory under overload and clean shutdown. Then separately qualify offline
packaging, platform permissions, relay privacy, CPU, battery, echo control,
latency and loss recovery. No measured costs, platform results or production
readiness claims follow from this review.
