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

## Local file CLI example

```text
cargo run --locked -j 1 --example workspace_cli -- export creative-studio
cargo run --locked -j 1 --example workspace_cli -- import workspace-creative-studio.json
cargo run --locked -j 1 --release --example workspace_cli -- bench
```

`export` also accepts `classic` and `developer`. It writes the fixed name
`workspace-<preset>.json` in the current directory, refusing any existing
destination. `import` reads a regular file with an 8 KiB limit and rejects
directories, special files, and final-component symlinks. It shows the
validated suggestions and permission requests on stderr before prompting
for `apply`. Approval creates a fresh, randomly generated workspace ID and
prints its revision-1 manifest to stdout. Cancellation produces no manifest.
The CLI does not store the manifest, install components, or grant permissions.

Templates are shared suggestions for workspace presentation. The new
workspace starts with default personal preferences and empty app state.
Keep local preferences (such as a theme override or compact mode) separate
from files you share. Export shares a template; the manifest printed after
import is identified host metadata.

`bench` reports average load time for each bundled preset over 10,000 loads.
It measures JSON decoding, validation, and workspace initialization from
in-memory bytes; disk I/O and interactive review are outside the timed loop.
