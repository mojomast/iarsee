# Workspace templates v1

`iarsee-workspaces` is a standalone, headless crate. Classic offers chat
with channel and member lists, Creative Studio adds a local pixel board,
and Developer adds a local checklist. All three are `BundledTemplate`
values using the same versioned `Template` schema as imports.

- Use `Template::import_json` to validate up to 8 KiB of input. The schema
  rejects unknown versions, fields and enum values, duplicate fields or
  components, and permission requests for absent apps. Layout order is
  preserved. Use `Template::new` to validate edits to shared suggestions.
- Use `Workspace::create` after choosing a fresh nonzero `WorkspaceId`.
  `duplicate` copies shared suggestions into another fresh workspace at
  revision 1. `reset` replaces shared suggestions from the chosen template,
  advancing the revision if changed; preferences and local app contents
  stay with the original workspace. The host ensures IDs are unique.
- Use `WorkspaceManifest::template().export_json()` to share only layout,
  theme, bundled resources, and optional permission requests. The template
  has no fields for IDs, revisions, custom text, paths, URLs, contacts,
  app contents, personal preferences, credentials, or grants. A manifest
  has its workspace ID and revision and is for host metadata storage.
- Imports describe bundled components; the crate performs no I/O or
  installation. Requests carry no authorization. A host handles user
  review, rendering, consent, persistence and any collaboration separately.
  The local board and checklist are in-memory models.

From this crate's directory, run `cargo test --locked -j 1` and
`cargo run --locked -j 1 --example round_trip`.
