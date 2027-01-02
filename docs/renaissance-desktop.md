# Renaissance roadmap: desktop, profiles and app connections

**Status: QUEUED** for every row. Dependencies identify prerequisites for acceptance.
Verification describes future checks. Use synthetic profiles and local fixtures.

## C23 — Desktop and personal spaces

Use all ten themes for preview, readability and round-trip checks: Millennium,
Electric Dreams, Personal Space, Workbench, Green Machine, Candy, After Hours,
Treehouse, Mainframe and Arcade.

| ID | Capability | Dependencies | Acceptance | Verification |
| --- | --- | --- | --- | --- |
| C23.01 | Advanced theme editor | Local appearance settings | Preview, undo and save named variants without changing the ten presets. | Edit each preset, cancel, then save a copy and reopen it after restart. |
| C23.02 | Animated backgrounds | C23.01 | Pause hidden scenes and show a still frame under reduced motion. | Hide and restore a scene; check frame counts with reduced motion enabled. |
| C23.03 | Window chrome | C23.01 | Custom borders and controls preserve focus cues and resize targets. | Tab through controls and resize from each edge at two display scales. |
| C23.04 | Title bars | C23.03 | Active and inactive titles remain distinct; long titles leave controls accessible. | Alternate focus between narrow windows with long titles and use each control. |
| C23.05 | Type and typography | C23.01 | Set font, size and line spacing with fallback for missing glyphs. | Reopen mixed-script text with an unavailable font and check wrapping at 200% zoom. |
| C23.06 | Pixel environments | C23.02 | Pixel scenes retain crisp edges at integer scales and offer a static view. | Compare a checkerboard at 1× and 3× and toggle motion off. |
| C23.07 | Desktop shortcuts | Workspace launcher | Pin, rename and remove shortcuts independently of their targets. | Relaunch a pinned app after restart; remove its shortcut and open it from the launcher. |
| C23.08 | Widget placement | Workspace layout storage | Move, resize and restore widgets within the visible desktop. | Save a corner placement, shrink the display and confirm the widget remains reachable. |
| C23.09 | Window animation | C23.03 | Opening, minimizing and restoring respect reduced motion and preserve focus. | Interrupt a transition with restore and repeat with animations disabled. |
| C23.10 | Custom notification sounds | Notification preferences | Preview and assign local clips per event while honoring mute and quiet hours. | Trigger two mapped events, mute them and test a missing clip. |
| C23.11 | Switchbars | C23.03, C23.07 | Reorder open windows and switch by keyboard with a visible active indicator. | Reorder three entries, cycle focus and close the active window. |
| C23.12 | CRT and phosphor effects | C23.01, C23.05 | Adjust scanlines and phosphor tint independently; one reset removes both. | Compare text and focus visibility before, during and after reset. |
| C23.13 | Seasonal themes | C23.01 | Opt in to a dated theme and restore the prior selection on expiry unless manually overridden. | Advance a test clock across both boundaries with and without a manual change. |
| C23.14 | Personal profiles | Account identity | Keep drafts private and publish selected fields to a chosen audience. | Compare owner, allowed visitor and excluded visitor views before and after publication. |
| C23.15 | Profile layout | C23.14 | Order and hide sections with a visitor preview and a reset option. | Rearrange sections, publish and compare a narrow visitor view with the preview. |
| C23.16 | Profile widgets | C23.08, C23.15 | Place widgets on a profile and enforce each source's visibility rules. | View a public widget backed by private data as an excluded visitor; check for leaks. |
| C23.17 | Pixel portraits | C23.14 | Draw, undo and publish a pixel portrait with a text description. | Save a small grid and compare pixels and description after reopening. |
| C23.18 | Animated avatars | C23.17 | Select a poster frame and honor the viewer's motion preference. | Open the same avatar with motion enabled and disabled; compare the still to the poster. |
| C23.19 | Guestbook | C23.14 | Owners can moderate entries, block authors and disable posting. | Approve one entry, remove another and verify blocked submissions stay unpublished. |
| C23.20 | Galleries | C23.15 | Publish ordered, captioned media with item-level visibility. | Reorder mixed-visibility items and check thumbnails and originals as a visitor. |
| C23.21 | Favorites | C23.14 | Pin and unpin references while respecting changes in source access. | Restrict a favorited item and confirm its title and preview disappear for excluded viewers. |
| C23.22 | Personal miniapps | C23.16, C24.07 | Launch embedded apps only with explicit visitor grants scoped to the requested data. | Deny a request, then grant one resource and confirm a second stays inaccessible. |
| C23.23 | Status panels | C23.16 | Show an audience-limited status with optional expiry and manual clear. | Check two audiences before expiry, after expiry and after an early clear. |
| C23.24 | Theme suggestions | C23.01, C23.14 | Preview a suggested theme locally and require confirmation to apply it. | Visit a themed profile, dismiss the suggestion and verify settings survive restart unchanged. |
| C23.25 | Import/export | C23.01, C23.15, C23.16 | Round-trip versioned appearance and layout bundles without private content, credentials or grants. | Inspect exports, import into a fresh profile and reject malformed bundles without partial changes. |

## C24 — App interoperability

| ID | Capability | Dependencies | Acceptance | Verification |
| --- | --- | --- | --- | --- |
| C24.01 | App interfaces | App manifests | Declare named input and output ports with types and supported operations. | Load matching and mismatched port pairs and compare compatibility results. |
| C24.02 | Resource IDs | C24.01 | Stable, scoped identifiers survive renames and cannot alias deleted resources. | Rename, restart, delete and recreate a resource; resolve both IDs. |
| C24.03 | Ownership | C24.02 | Record the controlling principal and require its approval for ownership changes. | Attempt reassignment as a viewer, then approve as owner and check the new record. |
| C24.04 | Versioned events | C24.01, C24.02 | Include event ID, source resource, type and schema version; reject unsupported versions. | Replay compatible and unknown versions and inspect the rejection reason. |
| C24.05 | Producers | C24.03, C24.04 | Emit declared events for committed changes to owned resources. | Compare successful, rolled-back and foreign-resource writes against captured events. |
| C24.06 | Consumers | C24.04 | Accept compatible inputs and apply each event ID once per subscription. | Deliver a duplicate across restart and check for a single state change. |
| C24.07 | Authentication and authorization | C17.10, C24.03 | Authenticate callers and deny operations outside explicit app, resource and action grants. | Exercise anonymous, wrong-app, read-only and authorized write requests. |
| C24.08 | Subscriptions | C24.05, C24.06, C24.07 | Bind approved ports with filters, pause and resume controls. | Send matching and unrelated events before, during and after pause; inspect deliveries. |
| C24.09 | Revocation | C24.08 | Recheck grants at delivery and stop queued and future transfers after revocation. | Revoke while paused, restart and resume; confirm zero deliveries. |
| C24.10 | Transfer review | C24.07 | Show source, destination, fields and one-time or ongoing scope before approval. | Cancel a transfer, then approve once and verify a repeat needs fresh consent. |
| C24.11 | Quotas | C24.08 | Bound event rates, payload bytes and queue depth per app with visible refusal reasons. | Test each limit and one unit over; confirm an unrelated app still receives events. |
| C24.12 | Loop prevention | C24.08, C24.11 | Track causal chains, suppress repeated routes and enforce a hop limit. | Exercise a two-app cycle and an overlong chain alongside an independent event. |
| C24.13 | Payload validation | C24.04, C24.11 | Validate types, required fields and nesting bounds before consumer state changes. | Submit malformed, deeply nested and valid fixtures; compare destination snapshots. |
| C24.14 | Provenance | C24.03, C24.04, C24.13 | Preserve source identity and transformation history without exposing restricted payloads. | Trace a two-step conversion and inspect the history as a restricted viewer. |
| C24.15 | Visible links | C24.09, C24.14 | Both endpoints show direction, scope and active, paused or revoked state. | Change link state and compare both endpoint views with the grant record. |
| C24.16 | Connection editor | C24.10, C24.12, C24.15 | Create, inspect, edit and remove compatible links; review expanded scope before saving. | Reject a cycle, cancel a scope increase and remove a working link. |
| C24.17 | Drag transfers | C24.10, C24.13, C24.14 | Highlight compatible drop targets and offer equivalent keyboard transfers through the same review. | Compare pointer and keyboard results; cancel a drop and check both resources remain unchanged. |
| C24.18 | Integration examples | C24.16, C24.17 | Demonstrate sprite to game, sequencer pattern to another sequencer, poll to dashboard, score to leaderboard and aggregate task counts to widget. | Run all five with local fixtures; compare outputs, exclude task details, then revoke access and retry each route. |
