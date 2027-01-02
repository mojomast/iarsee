# Renaissance ecosystem: interchange options

Public documentation reviewed **2027-01-01**. Links below reflect that review;
`main` can change. No runtime compatibility or end-to-end transfer was tested.

## Documented formats and limits

| Project and sources | Documented exchange | License and gaps |
| --- | --- | --- |
| Orbit Desktop: [documents](https://github.com/mojomast/orbitdesktop/blob/main/docs/DOCUMENTS.md), [canvas](https://github.com/mojomast/orbitdesktop/blob/main/docs/CANVAS.md), [cards](https://github.com/mojomast/orbitdesktop/blob/main/docs/INTERACTIVE_RESULTS.md) | Imports text, limited Markdown, Lexical JSON and supported `.excalidraw` JSON. Exports Markdown and editor/scene JSON. A2UI v0.9 accepts JSON/NDJSON and exports the producer stream as JSON. | No repository-wide license found. [Third-party notices](https://github.com/mojomast/orbitdesktop/blob/main/docs/THIRD_PARTY.md) cover dependencies. Document review changes a draft; saving is separate. No canvas PNG export. |
| [AssetRizz](https://github.com/mojomast/assetrizz#readme) and [Hermes plugin](https://github.com/mojomast/assetrizz-hermes#readme) | PNG sprites, WebP rig parts, rig JSON, SQLite and JSONL catalogs. Studio exports PNG frames. The plugin renders JSON scenes to PNG and exports WAV effects and MIDI; OGG/MP3/FLAC require FFmpeg. | [MIT](https://github.com/mojomast/assetrizz/blob/main/LICENSE) explicitly includes library assets and database per README. Check [asset provenance](https://github.com/mojomast/assetrizz/blob/main/pipeline/LICENSE.txt) and [plugin notices](https://github.com/mojomast/assetrizz-hermes/blob/main/THIRD_PARTY_NOTICES.md). The MIT plugin pins an older catalog; audio belongs to the plugin. |
| RizzDAW: [spec](https://github.com/mojomast/rizzdaw/blob/main/docs/SPEC.md), [Studio](https://github.com/mojomast/rizzdaw/blob/main/docs/studio.md), [status](https://github.com/mojomast/rizzdaw/blob/main/docs/STATUS.md) | Opens `.rizz` and `.rizz.json`; saves `.rizz` with debug JSON export. Decodes WAV/FLAC; MP3/OGG lack real-file fixture coverage. Exports WAV mix/stems. MIDI imports metrical types 0/1 up to 2 MiB and exports type 0. | [MIT or Apache-2.0](https://github.com/mojomast/rizzdaw#license); bundled fonts/icons have separate terms. MIDI import merges note tracks at project tempo and loses controllers, programs and tempo maps. |
| [Rizzstack](https://github.com/mojomast/rizzstack#readme): [protocol registry](https://github.com/mojomast/rizzstack/blob/main/docs/protocol.md) | Versioned observability snapshots, separate redacted chat cards, activity events, owner decisions and provisioning records. The demo produces evidence and Markdown acceptance reports. | No umbrella license found. Check component terms separately. The memory contract is documented as disabled. |
| [Tailcat v0.6.0](https://github.com/tailscale/tailcat/tree/v0.6.0) and [Hermes Tailcat Link](https://github.com/mojomast/hermes-tailcat-link#readme) | Tailscale provides byte streams and out-of-band connection metadata. The mojomast adapter handles invitations, JSON status and polling for A2A messages/tasks. | Upstream [BSD-3-Clause](https://github.com/tailscale/tailcat/blob/v0.6.0/LICENSE); adapter [MIT](https://github.com/mojomast/hermes-tailcat-link/blob/main/LICENSE) with [notices](https://github.com/mojomast/hermes-tailcat-link/blob/main/NOTICE). Preview requires a pinned Hermes base. No streaming, push or application file schema documented for the adapter. |
| [GameDevRizz](https://github.com/mojomast/gamedevrizz#readme): [tickets](https://github.com/mojomast/gamedevrizz/blob/main/docs/tickets.md), [board](https://github.com/mojomast/gamedevrizz/blob/main/docs/board.md) | Imports JSON tickets and accepts Git patches as worker results. Stores JSON board state and exports Markdown board views. | [MIT](https://github.com/mojomast/gamedevrizz/blob/main/LICENSE). No dedicated counts-only export or general game-project interchange documented. |

Public access alone grants no reuse permission. Resolve missing license grants
before copying or distributing upstream material. Retain applicable notices.

## Proposed iarsee routes

- Start with AssetRizz PNG to a bounded palette sprite, GameDevRizz board to
  open/done counts, and iarsee summaries to Orbit Markdown or A2UI drafts.
- Consider RizzDAW MIDI/WAV exchange with explicit conversion limits and loss
  previews. Keep Boolean grids inert. Use a read-only, redacted Rizzstack
  projection for dashboards; exclude decisions, patches and raw evidence.
- Evaluate Tailcat separately as optional transport. No shared application
  transfer protocol was identified across these projects.

## Authority and privacy requirements

Show the exact outgoing data, producer, consumer, room, resource and revision
before approval. Independently authorize export and import at review and again
at delivery. Recheck both grant generations, source revision and payload. Reject
changes; consume approval on every attempt and charge count/byte quotas only
on success. Bound input and decoded size before rendering.

Aggregate locally. Exclude task labels, voter identities, private paths, peer
invitations and credentials. Preserve required attribution separately. A signature,
transport connection or imported value grants no execution, delegation or
forwarding rights. Require fresh approval for each onward transfer.
