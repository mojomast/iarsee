# C21.01 — One-to-one voice integration assessment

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
