# iarsee 0.2.1-alpha.1 · Renaissance

**Distribution HOLD.** This is a development branch stacked on Independence.
The 217 acceptance tasks below remain QUEUED until their complete criteria
are demonstrated. The implementation column records narrower work separately.

| Milestone | Tasks | Integrated work and open boundary |
| --- | --- | --- |
| A · Platform | [C17](renaissance-platform.md) · 20 | SDK lifecycle, event sequence and grant rotation models. Host integration and a timed first project remain open. |
| B · Creation | [C18](renaissance-platform.md) · 25 | Validated control explorer and draft hints. Full source and graphical editing parity remains open. |
| C · Community | [C20](renaissance-communities.md) · 20 | Channel editing and bounded name search use supplied current membership. Profile and document search and autonomous group authority remain open. |
| D · Communication | [C21](renaissance-media.md) · 20 | Synthetic [Opus RTP over TLS](renaissance-media-assessment.md) on loopback. Independent devices and signaling remain open. |
| E · Intelligence | [C19](renaissance-communities.md) · 20 | Offline templates and optional [reviewed Studio suggestions](renaissance-providers.md). Live provider compatibility remains unverified. |
| F · Creative ecosystem | [C22](renaissance-media.md) · 20 | Local catalog filters and unsigned `.iarspace` import/export through workspace review. Publisher verification, native picker qualification and remote publication remain open. |
| F | [C23](renaissance-desktop.md) · 25 | Ten palettes with static contrast checks. Native rendering and accessibility review remain open. |
| F | [C24](renaissance-desktop.md) · 18 | SDK tests review poll totals, sprites, inert grids, scores and task counts. [External formats and licenses](renaissance-ecosystem.md) reviewed. Host mediation and live interchange remain open. |
| F | [C25](renaissance-library.md) · 24 | Boards and Decisions examples use scripted participants. Decisions replays withdrawals across three replicas. No durable host. |
| RC · Qualification | [C26](renaissance-library.md) · 25 | Synthetic archive, platform metadata and SDK inventory checks. Native qualification and independent review remain open. |

Each milestone can proceed with fixtures for missing prerequisites. A fixture
cannot satisfy the corresponding host, physical device or integrated review gate.
Keep the original SDK and package readers available through migration testing.

## Local demonstrations

The current integration wave adds a reviewed SDK host (`2d24d5b`), separate
export/import consent lifetimes (`f3ca8e8`) and packaged host sources
(`4174784`). The examples use controlled data. Desktop transfer acceptance
and a timed onboarding session are outstanding.

The Studio preview and catalog review changes (`9ca563f`) await graphical
verification. The community directory (`5b85a1a`) requires a current host
policy and dedicated protected store. The voice lab retains manual frame
controls alongside a same-process loopback pair. Three native `voice_call`
tests passed on Windows with synthetic PCM, a measuring sink and disposable
identities. No capture or playback hardware was used.

Run from the repository root with a populated Cargo cache:

```sh
cargo run --locked --offline --manifest-path sdk/Cargo.toml --example shared_boards
cargo run --locked --offline --manifest-path sdk/Cargo.toml --example shared_decisions
cargo test --locked --offline --manifest-path sdk/Cargo.toml --lib transfer::tests
cargo run --locked --offline --manifest-path crates/studio/Cargo.toml --example assistant_preview
python -I -S -B scripts/test_renaissance_themes.py
```

The preview prints editable JSON and simulated activity. Review it before
importing. No example grants access to a live room. In the desktop, compare
similar poll labels in Studio, try the local catalog filters and change the
palette in Themes. Ritz remains the default.

## Integrated acceptance run · pending

Use synthetic profiles, no live capture and no external accounts. Record
revisions, timings, platform, screenshots, consent decisions and failures at
each step. Repeat with a fresh identity and confirm no inherited privileges.

1. Start offline with a clean profile and verify IRC still opens independently.
2. Choose a theme and configure a workspace.
3. Create a community and a private channel.
4. Invite two independently verified participants.
5. Check a restricted member cannot read the channel.
6. Start the clock and create a collaborative project in Studio.
7. Arrange controls, shared variables and local preferences.
8. Inspect a diagnostic and undo a mistaken change.
9. Simulate three users and compare their views.
10. Review the project source, license and permission requests.
11. Share it in the channel and record the time to the first joint edit.
12. Revoke a participant's app permission and verify pending effects stop.
13. Remix under a fresh identity and share the variation back.
14. Review an optional offline assistant suggestion and roll it back.
15. Approve a sprite transfer to a game and reject an unrequested transfer.
16. Connect a poll to a dashboard and revoke the connection.
17. Exercise a synthetic call, mute, lose focus and disconnect.
18. Interrupt collaboration, restart independently and inspect catch-up.
19. Remove a member and confirm future content stays private.
20. Export, inspect and reimport a portable workspace on a fresh profile.
21. Re-export the customized copy and verify privacy, rollback and IRC isolation.

This run requires complete integrations. The current unit, process and
synthetic demonstrations cover only individual steps.
