# Renaissance: media and marketplace

**Status: QUEUED for every row.** IDs give roadmap order. Dependencies name
prerequisites; verification describes future evidence required for acceptance.
Start with simulated devices, synthetic frames and local catalog fixtures.
Live capture and connected trials require separate, explicit authorization.

## C21 — Voice and sharing

| ID | Capability | Dependencies | Acceptance | Verification |
| --- | --- | --- | --- | --- |
| C21.01 | Audio enumeration | Platform audio adapter | List inputs, outputs and defaults without opening streams; handle an empty list. | Simulate duplicate names, unplug and default changes; count stream opens. |
| C21.02 | Microphone permission | C21.01, OS consent API | Ask only on user action; denial prevents capture and revocation closes the stream. | Replay grant, deny and revoke; assert handle and frame counts. |
| C21.03 | Output selection | C21.01 | Route playback to the chosen sink; pause and prompt if it disappears. | Switch two fake sinks mid-tone and remove the active one. |
| C21.04 | Synthetic audio | C21.03, virtual clock | Send deterministic silence, tones and bursts through the audio pipeline without hardware. | Compare sample counts, timestamps and decoded levels against fixtures. |
| C21.05 | Encrypted one-to-one voice | C21.02–04, authenticated signaling, reviewed media stack | Bind both endpoints to the accepted identities; transmit only after consent and secure negotiation; end on identity change. | Pair simulated peers; check decoded tone, rejected identity mismatch and zero media on negotiation failure. |
| C21.06 | Call controls | C21.05 | Mute stops outgoing audio, deafen silences playback and hang-up releases all tracks. | Toggle during reconnect; inspect both frame counters and remaining handles. |
| C21.07 | Push-to-talk | C21.06, input events | Transmit only while held; mute, focus loss and disconnect close the gate. | Replay key repeats, lost key-up and reconnect while held. |
| C21.08 | Input sensitivity | C21.04, C21.07 | Preview the voice threshold locally; automatic activation respects mute and push-to-talk. | Sweep levels across threshold and measure gate opening and release times. |
| C21.09 | Noise suppression | C21.04, processing adapter | Optional filtering reduces steady noise while preserving voiced bursts; bypass restores raw samples. | Compare noise RMS and voiced attenuation to preset limits, then check bypass equality. |
| C21.10 | Echo cancellation | C21.03–04, playback reference | Suppress delayed playback at the microphone while retaining simultaneous near-end speech. | Measure echo reduction and near-end loss across synthetic delays and output switches. |
| C21.11 | Group voice | C21.05–06, room membership | Admit authorized members only; remove departed peers from subsequent media delivery. | Run three simulated peers through join, removal and stale rejoin; inspect recipient sets. |
| C21.12 | Persistent voice rooms | C21.11, room storage | Preserve the room across restarts; require explicit rejoin before capture or playback. | Restart with an empty room and a previously joined user; check idle streams. |
| C21.13 | Speaking indicators | C21.08, C21.11 | Attribute activity to the correct participant; clear on silence, mute or leave. | Alternate and overlap two sources; advance the clock through expiry. |
| C21.14 | Participant volume | C21.11, local mixer | Adjust one peer locally without changing other listeners or unrelated tracks. | Compare separate tone levels at two listeners before and after adjustment. |
| C21.15 | Screen selection | C21.05–06, OS picker, video codec | Preview the selected display; require confirmation, show active sharing and stop on revocation. | Simulate two displays, cancel, disconnect and revoke; check frame origin and cutoff. |
| C21.16 | Window sharing | C21.15, window capture API | Share only the chosen window; closing it ends sharing without desktop fallback. | Overlap patterned windows, close the target and reuse its title; compare frames. |
| C21.17 | Webcam | C21.05–06, camera consent, video codec | Preview locally before sending; camera off releases capture independently of voice. | Exercise denial, switch and revoke with virtual cameras; inspect remote tracks. |
| C21.18 | Application audio | C21.16, per-application loopback | Require separate opt-in for the selected app; disable where isolation is unavailable. | Mix two tagged applications and a microphone; verify only the chosen signal on the share track. |
| C21.19 | Spatial voice | C21.14, stereo renderer | Offer local positioning with a centered mono fallback; preserve participant gain and mute. | Compare channel energy for left, center and right sources, then downmix. |
| C21.20 | Performance | C21.04–19, reference profiles | Meet predeclared CPU, memory, latency, dropout and frame-time budgets for voice and combined sharing. | Record baseline and p95 values during a 30-minute scripted load; repeat join/leave and check resource recovery. |

### Media library review

Shortlist for maintenance and license review; license families below are
starting points pending checks against the selected releases.

| Candidate | Role | Review focus |
| --- | --- | --- |
| CPAL | Rust audio enumeration and streams | Apache-2.0; check platform backend redistribution and hot-plug support. |
| libopus | Voice encoding and decoding | BSD-3-Clause; retain notices and review patent grants and wrapper terms. |
| libwebrtc | Secure media transport, echo cancellation and noise suppression | BSD-style core; inventory bundled codecs, third-party notices, bindings and native update cadence. |
| GStreamer | Alternative capture and media pipeline | LGPL core; assess linking obligations and allowlist individual plugins by license and codec rights. |

Before adoption, record the exact revision, upstream release and security
maintenance history, supported platforms, binding compatibility and owner for
updates. Compare native integration cost, latency and device recovery against
the same fixtures. Reject unsupported components. Inventory transitive and
bundled code per shipping configuration; obtain redistribution, attribution,
source-offer and patent review, archive notices and repeat on upgrades.

## C22 — Marketplace

| ID | Capability | Dependencies | Acceptance | Verification |
| --- | --- | --- | --- | --- |
| C22.01 | Marketplace home | Local catalog model | Show available and installed items with distinct empty and error states. | Render populated, empty and invalid fixtures; check keyboard navigation. |
| C22.02 | Categories | C22.01, taxonomy | Filter by category and retain an uncategorized path. | Compare counts for overlapping, unknown and missing tags. |
| C22.03 | Search | C22.02, local index | Match title, publisher and tags within active filters; clear restores results. | Run mixed-case, Unicode and zero-match queries against known IDs. |
| C22.04 | Featured items | C22.01, curated metadata | Label curator and show only eligible, unexpired entries. | Advance fixture time and remove one referenced package. |
| C22.05 | Package details | C22.01, manifest reader | Show kind, identity, compatibility and install state; block incompatible installs. | Compare supported and future-schema detail views. |
| C22.06 | Screenshots | C22.05, bounded image decoder | Show captioned previews with accessible descriptions and safe failure placeholders. | Supply missing, oversized and valid images; check navigation and memory limits. |
| C22.07 | Publisher | C22.05, identity verifier | Distinguish verified publisher identities from self-asserted display names. | Compare same-name publishers with trusted, unknown and invalid signatures. |
| C22.08 | Source | C22.05, provenance metadata | Expose repository and revision when provided; label unavailable source and require action to open links. | Render absent, malformed and valid references; assert no automatic launches. |
| C22.09 | License | C22.05, attribution records | Show package and component terms before install; flag missing terms and restrict remix eligibility. | Compare mixed-license, unspecified and all-CC0 fixtures. |
| C22.10 | Permissions | C22.05, capability policy | Explain each request; deny by default and prevent activation when required access is refused. | Decline optional and required requests separately; revoke a grant and verify enforcement. |
| C22.11 | Versions | C22.05, version policy | List compatible releases in deterministic order with prereleases opt-in. | Sort shuffled releases including prerelease and incompatible versions. |
| C22.12 | Dependencies | C22.10–11, resolver | Preview pinned transitive versions and permissions; block cycles and conflicts before writing. | Resolve diamond, cyclic, missing and incompatible graphs; compare installation state. |
| C22.13 | Update | C22.07–12, staged installer | Review changes and new requests; verify artifacts and activate the full set atomically. | Interrupt staging, decline expanded access and complete a valid update; compare active versions. |
| C22.14 | Rollback | C22.13, retained versions | Restore a compatible verified set without restoring revoked grants; block unsafe data downgrades. | Undo a multi-package update after revocation and try an incompatible data schema. |
| C22.15 | Catalogs | C22.07, C22.11, signed index | Enable sources independently, retain origin and reject invalid or stale replacements. | Merge colliding IDs, disable one source and submit an older index. |
| C22.16 | Self-hosting | C22.15, catalog publishing specification | Produce a portable catalog with relative artifact paths and explicit trust enrollment. | Generate a local directory fixture; resolve paths after relocation and reject unknown signing identity. |
| C22.17 | Offline use | C22.12–15, verified cache | Browse cached entries and install complete verified sets offline; list missing artifacts. | Disable transport, remove one dependency and confirm zero fetches and no partial writes. |
| C22.18 | Collections | C22.12, C22.15 | Save and share ordered package references without grants or automatic installs. | Round-trip duplicates and unavailable entries; compare order and unchanged grants. |
| C22.19 | Themes | C22.05, C22.10, theme validator | Preview declarative themes locally; cancel restores prior appearance and invalid themes stay inactive. | Preview valid, low-contrast and unsupported tokens; check restoration. |
| C22.20 | Workspaces | C22.10, C22.12, C22.19, template importer | Review layout, theme and app requests; apply as a separate copy with fresh decisions. | Decline then import a template with a missing app; verify original state and absence of inherited grants. |

### Common package architecture to evaluate

Prototype a shared versioned manifest and verification layer with separate
payload validators. This keeps identity, provenance, dependency resolution
and updates consistent while allowing each editor to enforce its own limits.
The trade-off is a larger shared parser and migration burden. Compare with
catalog records pointing to unchanged files before adopting a container.

| Proposed extension | Payload and boundary |
| --- | --- |
| `.iarapp` | Reviewed app definition; retain attribution and exclude runtime state. |
| `.iarspace` | Workspace template and package references; exclude personal data and grants. |
| `.iartheme` | Validated appearance tokens and bounded assets; no executable content. |
| `.iarwidget` | UI component with declared host interfaces and scoped requests. |
| `.iarscript` | Source plus runtime requirements; remain inert until sandbox and permission review pass. |
| `.iarassets` | Size-limited resources with per-file type, digest and attribution. |
| `.iarproject` | Editable sources and pinned dependencies; opening never installs or runs the project. |

Bind kind, schema, publisher, package ID, version, host compatibility, source,
licenses, requests, dependencies and payload digests in the signed manifest.
Use the extension as a picker hint. Reject mismatched kinds, unknown required
fields, duplicate paths, traversal and excessive expanded sizes before staging.
Keep trust decisions and local grants outside the artifact.

Preserve `.iarsee-app`, `.iarsee-workspace`, `.iarsee-sprite` and existing
clipboard JSON routes with their current readers, writers and limits.
Offer explicit conversion to a new copy. Keep [Studio](app-studio.md)
read-only review and all-contributor CC0 remix checks, and retain
[workspace](workspace-manager.md) template exclusions and separate sprite
pixels. Keep unencrypted export warnings. Gate adoption on legacy round trips,
equivalent review decisions, rejection of lossy conversions and unchanged
original files after cancellation or failure.
