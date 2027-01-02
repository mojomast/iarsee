# Renaissance roadmap: assisted creation and communities

All 40 tasks are **QUEUED**. Dependencies are prerequisite tasks in this plan.
Acceptance describes the proposed behavior; verification describes checks to run
before claiming it works. No row establishes current support.

## C19 — Assisted creation

Start with a private [App Studio](app-studio.md) draft. The creator selects the
provider and reviews exactly which inputs may leave the device. Exclude room
history, member lists, private app state and secrets by default. A remote
request needs explicit consent for its destination and payload. Treat generated
output as untrusted. Saving, executing, granting access and sharing are separate
decisions; sharing a definition never transfers live state or grants.

Use these requests as repeatable examples with synthetic data:

- “Make a fishing game where two players take turns and compare catches.” Check turn order and tied scores.
- “Add deadlines to my board.” Preserve cards and assignees; leave existing deadlines unset when absent.
- “Make a drawing game where only the artist sees the word.” Inspect each player's view and event stream.
- “Give each person a track in a shared step sequencer.” Allow everyone to listen and each person to edit only their track.
- “Build a dashboard of open tasks by channel.” Exclude hidden channels from labels, totals and drill-downs.

| ID | Status | Capability | Dependencies | Acceptance | Verification |
| --- | --- | --- | --- | --- | --- |
| C19.01 | QUEUED | Provider abstraction | None | One interface exposes model features, request limits, cancellation and typed failures. | Run two fake adapters through success, unsupported input, timeout and cancellation cases. |
| C19.02 | QUEUED | Local inference | C19.01 | A selected local model works offline; a missing model stops generation without remote fallback. | Disable transport, generate a draft, remove the model and check for zero outbound attempts. |
| C19.03 | QUEUED | OpenAI-compatible provider | C19.01 | Show endpoint, model and outgoing fields before consent; support streamed replies and cancellation. Keep authenticated use disabled until C19.04. | Use a mock endpoint to check declined consent, fragmented replies, cancellation and rate limits. |
| C19.04 | QUEUED | Credentials | C19.03 | Store only a reference to a device vault entry bound to the approved endpoint. Removal disables future use. | Use a fake vault; change endpoint, revoke access and inspect logs, drafts and exports for a sentinel value. |
| C19.05 | QUEUED | App specification | C19.01 | A versioned schema describes views, state ownership, events, assets and required capabilities. Reject unknown privileges. | Round-trip the five examples and reject invalid references, versions and access rules. |
| C19.06 | QUEUED | Natural-language creation | C19.05, C19.02 | Turn a request into an editable specification; ask about missing rules before saving. | Request the fishing game, clarify scoring and compare the saved draft with the answers. |
| C19.07 | QUEUED | Natural-language editing | C19.06 | Propose a revision against a named base, preserving unrelated fields and identifying migrations. | Add board deadlines, cancel once, then apply to a copy and compare card IDs and assignees. |
| C19.08 | QUEUED | Declarative generation | C17.17, C19.05, C19.06 | Emit deterministic, validated definitions using supported widgets and actions; report unsupported behavior. | Generate twice from one spec, compare normalized output and reject an unknown action. |
| C19.09 | QUEUED | SDK code generation | C19.05 | Export reviewable source, tests and a manifest pinned to a supported SDK without running generated code. | Compare a fixture export with the SDK contract and confirm export invokes no scripts. |
| C19.10 | QUEUED | Isolated preview | C19.08, C19.09 | Preview supported artifacts with disposable storage, resource limits and no host files, network or live room access. Refuse unsupported runtimes. | Check denied operations, terminate an over-budget preview and reopen with clean state. |
| C19.11 | QUEUED | Diagnostics | C19.10 | Map validation and preview failures to a field or source location with a suggested correction and redacted context. | Feed malformed specs and runtime errors; verify locations and absence of private fixture values. |
| C19.12 | QUEUED | Synthetic participants | C19.10 | Simulate distinct roles, joins, departures and concurrent actions without contacting real members. | Replay drawing and sequencer sessions; check hidden words, track ownership and reproducible outcomes. |
| C19.13 | QUEUED | Permission review | C19.05, C19.10 | Show requested data, actions, audience and duration before installation. Deny undeclared access and pause on expanded scope. | Decline a required grant, then upgrade a limited app and verify new access stays blocked. |
| C19.14 | QUEUED | Revision diff | C19.07, C19.13 | Compare source, assets, schema, migrations and grants with the reviewed base. Block stale approvals. | Edit the board between review and apply; require a fresh comparison and decision. |
| C19.15 | QUEUED | Rollback | C19.14 | Restore a compatible checkpoint atomically after review; retain current revocations and refuse unsafe state downgrades. | Interrupt a restore, retry and compare state, version and denied grants with expected values. |
| C19.16 | QUEUED | Theme generation | C19.08, C19.10 | Produce editable theme tokens with contrast and focus checks; keep changes in preview until accepted. | Preview the dashboard in light and dark modes, flag low contrast and discard changes. |
| C19.17 | QUEUED | Asset adapters | C19.01, C19.13 | Require authorized inputs and record source, reuse terms, type and size. Gate external processing separately. | Import a permitted fixture; reject oversized, unsupported and unlicensed assets and verify refusal prevents upload. |
| C19.18 | QUEUED | Documentation generation | C19.05, C19.13 | Generate versioned setup, controls, permissions and limitations from the reviewed artifact using synthetic examples. | Compare documented controls and grants with the manifest after a revision; check for private data. |
| C19.19 | QUEUED | Room assistants | C19.13, C20.06 | Give each assistant a visible identity, explicit room enrollment and an approved context window. Require separate consent for provider disclosure. | Ask for the dashboard across two rooms; verify excluded data stays out of requests and replies, then remove the assistant. |
| C19.20 | QUEUED | Agent capabilities | C19.19, C19.14 | Bind each tool grant to actor, action, target, expiry and budget. Confirm consequential writes, log decisions and support immediate stop. | Simulate approval, denial, expiry and a queued write after stop; verify only the approved in-scope action commits. |

## C20 — Communities

### Membership and content boundaries

- **Identity and admission.** A device, profile, contact, invitation, IRC presence
  or [workspace](workspace-manager.md) layout confers no community membership.
  Outsiders see only explicitly public discovery fields. Invitees see the
  intended community, offered scope and expiry. Pending requests grant no access.
  Acceptance binds membership to one identity in one community.
- **Audience.** Community-wide material requires active membership. Each channel
  declares community-wide or restricted access. A private subgroup requires
  separate admission; its channels can narrow that audience further. Categories
  organize visible channels. Hide restricted names, rosters, presence, counts,
  activity and links from everyone outside the audience. Direct messages remain
  confined to their participants, independent of community roles.
- **Authority.** Require current membership at every enclosing scope and an
  explicit capability for each operation. Denial wins; unknown or stale authority
  blocks access. Ownership, administration, moderation, hosting and relay duties
  grant no implicit private reading rights. Limit reports to submitted evidence
  and assigned reviewers. Apps and agents also need their own grants and cannot
  exceed the delegating actor's authority.
- **Content.** Messages, files, app state, event attendance and derived results
  retain source restrictions. Personal drafts and per-user fields stay private
  unless explicitly shared. Cross-posting or exporting requires separate
  permission and audience review. Recheck reads, writes, indexing, delivery,
  restore and synchronization; filter before computing snippets or aggregates.
- **Time.** Default to content from admission onward. Earlier history needs a
  separate authorized release. Leaving, removal or a ban ends inherited access,
  pending deliveries and grants; invalidate caches and renew protected group
  access before further delivery. Rejoining starts a new admission. Previously
  received copies cannot be recalled. Offline peers must refresh authority
  before resuming exchange.

| ID | Status | Capability | Dependencies | Acceptance | Verification |
| --- | --- | --- | --- | --- | --- |
| C20.01 | QUEUED | Community identity lifecycle | None | Create a stable community ID, rename, transfer ownership with acceptance, archive read-only and confirm deletion with retention terms. | Exercise each transition, reject an ownerless transfer and verify a reused name cannot revive a deleted ID. |
| C20.02 | QUEUED | Channels | C20.01 | Create, rename and archive channels with explicit audiences and independent read and post rights. | Compare member, read-only and outsider views; reject writes to archived channels. |
| C20.03 | QUEUED | Categories | C20.02 | Reorder and move channels without changing grants; hide empty restricted categories and hidden child counts. | Move a restricted channel into a visible category and compare navigation for two audiences. |
| C20.04 | QUEUED | Private subgroups | C20.02 | Maintain separate admission, roster and history for each subgroup; removal also closes nested channels. | Compare sibling groups, remove a participant and check direct links, roster and queued delivery. |
| C20.05 | QUEUED | Roles | C20.04 | Define scoped roles with explicit assignment limits; forbid self-promotion and delegation beyond the assigner's authority. | Assign overlapping roles, remove one and compare effective rights in sibling channels. |
| C20.06 | QUEUED | Capability administration | C20.05 | Explain effective permissions by subject, resource and action; audit changes and enforce revocations at use time. | Check an allow/deny matrix for people and apps, including conflicting roles and stale decisions. |
| C20.07 | QUEUED | Invitations | C20.06 | Limit invitations by audience, expiry and use count. Recheck issuer authority on redemption and allow cancellation. | Redeem the last use concurrently, then test expired, revoked and wrong-recipient invitations. |
| C20.08 | QUEUED | Member management | C20.07 | Support admission, scoped roster views, leave, removal and fresh reentry; protect the last owner. | Remove an offline member, reconnect and rejoin; verify no old grants, backlog or subgroup access returns. |
| C20.09 | QUEUED | Moderation | C20.08 | Scope reports, timeouts, removals, bans and appeals to authorized reviewers with reason, duration and audit history. | Test timeout expiry, banned reentry and appeal review without revealing unrelated channel history. |
| C20.10 | QUEUED | Announcements | C20.06, C20.08 | Restrict publishing and pinning to designated roles; preserve audience on edits, reposts and acknowledgments. | Publish to a subgroup, change membership and check visibility and acknowledgment counts. |
| C20.11 | QUEUED | Calendars | C20.08 | Scope events, RSVPs and reminders to eligible participants; display local time and propagate cancellations. | Schedule across a daylight-saving change, remove an attendee and cancel before reminder delivery. |
| C20.12 | QUEUED | App collections | C20.06, C19.13 | Curate versioned app definitions for a chosen audience. Require independent installation and grant review per destination. | Copy a collection between rooms and verify no runtime state, personal settings or approvals transfer. |
| C20.13 | QUEUED | Shared library | C20.06, C20.08 | Publish versioned resources with attribution, reuse terms and separate read, edit and export rights. | Check a read-only member, a contributor and a removed member against current and older versions. |
| C20.14 | QUEUED | Emoji and stickers | C20.13 | Approve bounded media packs by scope; prevent restricted assets from appearing in external pickers or previews. | Add and withdraw a pack; compare picker, cached thumbnails and fallback text across groups. |
| C20.15 | QUEUED | Profiles | C20.08 | Let members choose community-specific names, avatars and visible fields while retaining stable identity for moderation. | Set different profiles in two communities and compare roster, mentions and outsider views. |
| C20.16 | QUEUED | Search | C20.13, C20.15 | Filter documents and profiles by current audience and history window before ranking, counting or suggesting. | Seed a unique private term, revoke membership and check results, autocomplete, counts and cached snippets. |
| C20.17 | QUEUED | Notifications | C20.10, C20.11 | Respect per-scope preferences, quiet hours and private preview settings. Revalidate recipients at dispatch and open. | Queue a mention and reminder, revoke access and verify no preview, badge or deep link discloses content. |
| C20.18 | QUEUED | Backup and restore | C20.06, C20.08, C20.13 | Protect authorized exports, list exclusions and omit device secrets. Reconcile current bans, deletion records and grants before releasing restored content. | Restore an older snapshot after removal and deletion; verify exclusions and refuse release without current authority. |
| C20.19 | QUEUED | Self-hosting | C20.18 | Document operator-visible metadata, retention, upgrades and recovery. Keep operator privileges separate from member content access. | Rehearse migration and recovery with two communities; compare operator and member visibility before and after. |
| C20.20 | QUEUED | Peer and hybrid operation | C20.19 | Keep audience rules consistent on direct, relayed and mixed routes. Deduplicate events and suspend exchange when membership is uncertain. | Partition peers, revoke one member, switch routes and reconnect; verify convergence, single delivery and no post-revocation disclosure. |
