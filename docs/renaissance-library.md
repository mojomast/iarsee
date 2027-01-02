# Renaissance library and ongoing review

Every row is **QUEUED**. Acceptance describes the proposed outcome; verification
describes evidence to collect. No row records a test result or an audit.

## C25 · App library

Use only the [existing SDK](../sdk/README.md). `View` means the native event
and response protocol. `Replica` means an in-memory `shared::SharedApp` with
synthetic actors, scoped grants and ordered commits. Use local fixtures for
external inputs. Compare state after replay and check that refused actions
leave it unchanged. Keep `app.storage` snapshots within 1,024 UTF-8 bytes.

**Gap** marks work outside the demonstrated SDK path. Record the missing
contract and leave that part queued. Do not add host APIs, bypass grants or
switch to full trust. Desktop collaboration, authenticated transport and
durable shared storage are common gaps for every replica below.

| ID | Status | Capability | Dependencies | Acceptance | Verification |
| --- | --- | --- | --- | --- | --- |
| C25.01 | QUEUED | Pixel Studio | PixelBoard replica | Paint and erase individual cells within the board. | Replay two edits to one cell; compare boards and reject an invalid coordinate. |
| C25.02 | QUEUED | Sprite Studio | PixelBoard states; gap: animated preview | Step through a bounded frame list without changing earlier frames. | Duplicate a frame, edit the copy and compare both grids after stepping back. |
| C25.03 | QUEUED | Canvas | Replica; gap: freehand input | Store bounded strokes as ordered points and undo the last stroke. | Replay intersecting strokes and undo; compare remaining points. |
| C25.04 | QUEUED | Pattern | Sequencer replica | Edit a silent 8 × 16 pattern and restore it from a checkpoint. | Toggle opposite corners and compare all cells after restore. |
| C25.05 | QUEUED | Drum Room | Sequencer replica; gap: clock and audio | Two writers edit separate drum lanes; a viewer follows silently. | Reconnect the viewer and compare lane states; reject viewer edits. |
| C25.06 | QUEUED | Tileworks | Replica, tile ID fixtures; gap: atlas rendering | Place and replace valid tiles on a bounded map. | Replay replacements at an edge and reject unknown tile IDs. |
| C25.07 | QUEUED | Boards | Replica, Checklist example | Move a card between columns while retaining its ID. | Retry a move and count one occurrence across all columns. |
| C25.08 | QUEUED | Notebook | View, `app.storage` | Save and reopen a small local text note with a visible size limit. | Restore multibyte text at the limit; reject overflow and retain the prior note. |
| C25.09 | QUEUED | Tables | View, table selection commands | Sort a bounded table and select rows by stable ID. | Sort duplicate labels in both directions and check the selected ID. |
| C25.10 | QUEUED | Calendar | View, dated fixtures; gap: reminders | List events in UTC order with explicit dates. | Check midnight, leap day and an invalid date. |
| C25.11 | QUEUED | Decisions | Poll replica | Show one current vote per actor and allow withdrawal. | Change a vote, retry withdrawal and reconcile totals on three replicas. |
| C25.12 | QUEUED | Vault | View, synthetic metadata; gap: protected secret storage | Browse dummy entry labels only; disable secret entry and retrieval. | Inspect responses and snapshots for label-only data and disabled secret actions. |
| C25.13 | QUEUED | Arcade | View, local game fixtures | Pick a game, finish a round and return to the menu. | Start a second game and check that scores and actions reset. |
| C25.14 | QUEUED | Chess | Replica, legal position fixtures | Enforce turn order and legal moves through checkmate. | Replay a mating sequence; reject self-check and moves after mate. |
| C25.15 | QUEUED | Draw Together | PixelBoard replica | Writers share a board while spectators follow committed edits. | Deliver conflicting edits out of order, catch up and compare all boards. |
| C25.16 | QUEUED | Fishing Club | Replica, fixed catch fixtures | Credit each catch once to the participating actor. | Replay a duplicate catch and compare both actors' totals. |
| C25.17 | QUEUED | Trivia | Replica, local questions; gap: private answer delivery | Accept one response per actor per round and score at close. | Submit duplicate and late responses; compare scores after replay. |
| C25.18 | QUEUED | Garden | Replica, explicit turn events | Advance planted plots by committed turns only. | Replay a turn twice and check growth against a single application. |
| C25.19 | QUEUED | Workshop | View, recipe fixtures | Craft an item only when all ingredients are available. | Compare inventory before and after a valid craft and a failed repeat. |
| C25.20 | QUEUED | Repository | View, local revision fixtures; gap: optional GitHub connection | Browse revisions and changed paths offline without credentials. | Select two revisions and verify their paths with GitHub absent. |
| C25.21 | QUEUED | Agent Room | View, scripted responses; gap: model and tool execution | Preview selected context and allow cancellation before a simulated request. | Exclude a marked note and check the preview; cancel and count zero requests. |
| C25.22 | QUEUED | Observatory | View, `channel.activity`, `gap` | Count anonymous activity by kind and flag missing observations. | Feed joins, messages and a gap; inspect counts and absence of nicknames. |
| C25.23 | QUEUED | Automation | View, `channel.draft`; gap: background scheduling | An explicit local action proposes a draft for manual sending. | Check grant denial, an occupied composer and cancellation; verify zero automatic sends. |
| C25.24 | QUEUED | Playground | SDK examples, synthetic events; gap: arbitrary code execution | Choose a bundled scenario, inspect its state and reset locally. | Run two scenarios in sequence and compare reset state with a fresh run. |

## C26 · Ongoing review

Repeat affected checks when a dependency changes and at release candidates.
Record revision, platform, fixture, expected and observed results, evidence
location, owner and unresolved limits. Set performance budgets before measuring.
Keep untested configurations explicit in the [qualification record](platform-qualification.md).

| ID | Status | Capability | Dependencies | Acceptance | Verification |
| --- | --- | --- | --- | --- | --- |
| C26.01 | QUEUED | Threat model | Data flows, trust boundaries | Each changed flow names assets, controls, residual risk and an owner. | Trace one local and one shared workflow against the current diagram. |
| C26.02 | QUEUED | Advisory review | Lockfiles, dated advisory snapshot | Each applicable notice has a disposition, owner and review date. | Match locked versions to the snapshot and record coverage and freshness. |
| C26.03 | QUEUED | Permissions | Manifest, grant lifecycle | Denial, revocation and scope changes stop affected deliveries. | Compare event logs before and after revoke and reconnect. |
| C26.04 | QUEUED | Identity | Device binding, invitation history | A changed binding requires renewed confirmation. | Replace a fixture device and check trust prompts and prior grants. |
| C26.05 | QUEUED | Protected storage | Platform credential store, lock state | Locked or unavailable storage prevents sensitive writes. | Simulate unavailable storage and inspect errors and files for a synthetic marker. |
| C26.06 | QUEUED | Messaging recovery | Outbox, acknowledgements | Interrupted sends retain accurate pending, failed or confirmed status. | Restart around acknowledgement and reconcile message IDs with receipts. |
| C26.07 | QUEUED | App isolation | Platform launch modes | Isolation failure stops launch; full trust needs explicit approval. | Disable an isolation prerequisite and inspect launch outcome and UI. |
| C26.08 | QUEUED | Workspace privacy | Workspace switch, recents, previews | Private content stays within its selected workspace. | Switch profiles and reopen windows; check previews and search for marked text. |
| C26.09 | QUEUED | AI boundary | Context selection, provider consent | Only approved context reaches the selected provider. | Capture mock requests for approve, cancel and provider change. |
| C26.10 | QUEUED | Media privacy | Device consent, capture lifecycle | Capture requires consent and ends on leave or revoke. | Inspect mock device handles and indicators across denial, join and exit. |
| C26.11 | QUEUED | Startup | Reference machine, fixed profiles | Cold and warm time to usable input meet recorded budgets. | Repeat launches for empty and populated profiles; report median and p95. |
| C26.12 | QUEUED | Memory | Process counters, workload | Retained memory after repeated open and close cycles stays within budget. | Sample baseline, peak and settled memory over a fixed cycle count. |
| C26.13 | QUEUED | App scaling | App fixtures, worker limits | Input latency and worker count stay bounded at planned concurrency. | Increase active apps to the limit; record latency and behavior at one above it. |
| C26.14 | QUEUED | Message sync | History cursor, replay fixtures | Catch-up preserves order and surfaces unrecoverable gaps. | Replay overlapping pages and a missing range; compare IDs and gap indicators. |
| C26.15 | QUEUED | Multiwindow | Window ownership, saved layout | Focus, drafts and destinations survive detach and restore. | Move two conversations, close one and verify the remaining send target. |
| C26.16 | QUEUED | Accessibility | Platform accessibility tree, display settings | Primary controls expose names and state and remain usable at enlarged scale. | Inspect the tree and complete a screen reader walkthrough at 200% scale. |
| C26.17 | QUEUED | Keyboard | Focus order, shortcuts | Main workflows support keyboard completion and predictable focus return. | Traverse dialogs with Tab and Shift+Tab; cancel and check focus. |
| C26.18 | QUEUED | Onboarding | Clean profile, offline mode | A new user can reach a first local task and recover from canceled setup. | Walk through first launch offline, cancel, resume and restart. |
| C26.19 | QUEUED | IRC | Protocol transcripts, reconnect state | Registration, join, chat and reconnect preserve channel routing. | Replay two channel transcripts and check destinations and duplicate lines. |
| C26.20 | QUEUED | Package | Artifact inventory, clean install environment | Each supported package installs, starts and removes cleanly. | Compare installed files to the manifest and document retained user data. |
| C26.21 | QUEUED | Notices | Shipped dependencies and assets, license records | Notices cover every distributed component and required attribution. | Reconcile artifact contents with notices and flag missing terms. |
| C26.22 | QUEUED | Reproducibility | Pinned inputs, toolchain, build recipe | Independent clean builds match or have documented, reviewed differences. | Compare hashes and inspect differing archive entries and metadata. |
| C26.23 | QUEUED | Migration and rollback | Prior profiles, backups, schema versions | Upgrade preserves supported data and failed migration has a tested restore path. | Interrupt a fixture migration, restore backup and compare records on the prior version. |
| C26.24 | QUEUED | Cross-platform | Windows, Linux and macOS qualification matrix | Each supported configuration has results or an explicit blocker. | Repeat the same core journey per platform and record feature differences. |
| C26.25 | QUEUED | Independent integrated review | Candidate revision, preceding evidence, independent reviewer | A reviewer outside implementation records findings, exclusions and unresolved risks. | Repeat a workflow spanning identity, messaging, app grants and restart; reconcile observations with evidence and assign follow-up. |
