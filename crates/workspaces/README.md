# Workspace templates v1

`iarsee-workspaces` is a standalone, headless crate. `BundledTemplate`
uses the same v1 schema as imports. Classic offers chat with channel and
member lists. Friends pairs chat and members with a planning checklist.
Creative Studio puts Pixel Board beside chat and a checklist beside the
channel list. Developer opens chat and a checklist with a terminal theme.
Older v1 files retain their original tool selection and order.

## Choosing a format

| Purpose | API | What the reader receives |
| --- | --- | --- |
| Remember one profile's presentation | `PersonalLayout::encode` / `PersonalLayout::decode` | A starting preset and optional Pixel Board and Checklist companion rectangles. |
| Resume a private workspace | `Launcher::seal` / `Launcher::open` | The same workspace ID, revision, arrangement, preferences and local app contents. App reviews restart as pending. |
| Share suggestions | `Template::export_json` or `Launcher::export_json` / `Template::import_json` | Validated shared suggestions and optional permission requests. Creating a launcher from them starts a fresh workspace. |

Personal layout v1 is a fixed 40-byte binary record (`IRPL`, version 1).
`WindowRect` uses logical pixels: origins range from −1,000,000 to 1,000,000
and dimensions from 1 to 65,535. Check `valid()` before saving. Decode the
whole record; unknown versions, nonzero padding, invalid bounds and trailing
bytes are rejected. The codec provides no encryption or profile binding.
The host owns protection and storage in a separate per-profile slot.

Transfer only template JSON between profiles. Keep the recipient's existing
personal layout, or use `PersonalLayout::default()` (Classic, both rectangles
absent) for a new profile. A preset can differ from the imported template.
Fit saved rectangles to available displays when the user opens a companion.
The record contains no app data, identities, peers, reviews or grants.
Neither a permission request nor local app approval authorizes shared edits.
The host must obtain fresh bilateral consent for a new sharing instance.

## Native launcher

1. Preview `Template::import_json(bytes)?` and its `shared()` suggestions,
   including each `permission_request`. After confirmation call
   `Launcher::new(&template)?`. `Launcher::import_json` combines validation
   and creation when the host has already reviewed the same bytes.
2. Render `launcher.entries()` in order. `launch(panel)` returns host
   chat/widget targets, or requires a decision for the selected app.
   Use `review(app, AppReview::Enabled)` only after a separate local
   choice for that app. `Declined` closes access; `Pending` asks again.
   Enabled tools expose mutable local `Surface::PixelBoard` or
   `Surface::Checklist` models. The host must separately authorize any
   shared edits. No component is installed, connected or synchronized.
3. Use `preferences_mut()` for compact mode and the personal theme override.
   Use `place(panel, Placement::Primary(index))`, `Secondary(index)` or
   `Detached(WindowBounds { x, y, width, height })` for moves, resizing
   and docking. Indices are zero-based after removal. Bounds use logical
   pixels; clamp windows to available screens in the host. `reset_layout()`
   restores the suggested arrangement. These edits leave the shared revision
   and `export_json()` unchanged.
4. To edit shared defaults, clone `manifest().shared()`, change the draft,
   validate with `Template::new`, then `update_shared(&template)`. Changes
   clear reviews and retain personal preferences and app data, including
   hidden apps. A customized arrangement survives while the panel set stays
   the same. `duplicate()` and imports each generate a new random identity,
   revision 1, default personal settings, empty models and pending reviews.

### Protected local state

Give each saved workspace a dedicated random 32-byte key held in the OS
vault. `launcher.seal(&key)` returns a fixed-size `SEALED_BYTES` blob with
a fresh random nonce, XChaCha20-Poly1305 ciphertext and authentication tag.
The manifest, revision, local layout, preferences and app contents are all
inside the ciphertext. Reviews and grants are absent. The host owns vault
access, private opaque filenames, locking, atomic replacement and deletion.
Keep keys, manifests and plaintext out of files, logs and backups. Limit
reads to `SEALED_BYTES + 1` and pass the complete result to
`Launcher::open(&key, &bytes)`. On failure preserve the existing slot.
Opening validates the snapshot and starts fresh app reviews. A previously
valid snapshot can be replayed; the API provides no rollback detection.

## Portable schema and low-level models

- Use `Template::import_json` to validate up to 8 KiB of input. The schema
  rejects unknown versions, fields and enum values, duplicate fields or
  components, and permission requests for absent apps. Layout order is
  preserved. Use `Template::new` to validate edits to shared suggestions.
- The original `Workspace` API gives direct model access without review.
  Use `Workspace::create` after choosing a fresh nonzero `WorkspaceId`.
  `duplicate` copies shared suggestions into another fresh workspace at
  revision 1. `reset` replaces shared suggestions from the chosen template,
  advancing the revision if changed; preferences and local app contents
  stay with the original workspace. The host ensures IDs are unique.
- Use `WorkspaceManifest::template().export_json()` to share only layout,
  theme, bundled resources, and optional permission requests. The template
  has no fields for IDs, revisions, custom text, paths, URLs, contacts,
  app contents, personal preferences, credentials, or grants. A manifest
  contains private host metadata.

From this crate's directory, run `cargo test --locked -j 1 --all-targets` and
`cargo run --locked -j 1 --example round_trip`.

## Local file CLI example

```text
cargo run --locked -j 1 --example workspace_cli -- demo friends
cargo run --locked -j 1 --example workspace_cli -- demo creative-studio
cargo run --locked -j 1 --example workspace_cli -- export creative-studio
cargo run --locked -j 1 --example workspace_cli -- import workspace-creative-studio.json
cargo run --locked -j 1 --release --example workspace_cli -- bench
```

`demo` asks separately for each tool: type `enable` to perform a sample
edit, or type `decline` or press Enter to skip it. It moves and detaches
chat, saves ciphertext in a temporary file, restores it, docks chat and
exercises duplication and import. The demo discards its in-memory key and
temporary file on exit.

`export` also accepts `classic`, `friends` and `developer`. It writes the fixed name
`workspace-<preset>.json` in the current directory, refusing any existing
destination. `import` reads a regular file with an 8 KiB limit and rejects
directories, special files, and final-component symlinks. It shows the
validated suggestions and permission requests on stderr before prompting
for `apply`. Approval creates a fresh, randomly generated workspace ID and
prints its revision-1 manifest to stdout. Cancellation produces no manifest.
The CLI does not store the manifest, install components, or grant permissions.

By default, `import` leaves all apps pending. Add `--review-apps` after the
filename to try each app in the imported workspace. For Creative Studio,
enter `apply`, `enable`, then `decline` on separate lines to edit a local
Pixel Board sample and block Checklist. Each app needs a complete response;
an invalid or missing answer stops the review without printing a manifest.
The sample edits and decisions last only for that process.

Templates are shared suggestions for workspace presentation. The new
workspace starts with default personal preferences and empty app state.
Keep local preferences (such as a theme override or compact mode) separate
from files you share. Export shares a template; the manifest printed after
import is identified host metadata. Avoid redirecting it into a file or log.

`bench` reports average load time for each bundled preset over 10,000 loads.
It measures JSON decoding, validation, and workspace initialization from
in-memory bytes; disk I/O and interactive review are outside the timed loop.

### Automated offline handoff

With dependencies cached, run this from the crate directory:

```text
cargo test --offline --locked -j 1 --example workspace_cli separate_process_template_handoff
```

The test builds the CLI in `target/cli-process` and runs `export creative-studio`
in a temporary sender directory. It moves only the exported JSON out, removes
the sender, and runs `import` with `--review-apps` in an empty recipient
directory. Two processes make opposite app choices and verify local edits,
blocked launches, distinct revision-1 identities and unchanged suggestions.
The test captures manifests in memory and checks that the recipient stays
empty. Adding a personal `preset`, `board` or `checklist` field to the JSON
must fail before any prompt or manifest. No network, vault or UI is involved.

## Local sprite editor and viewer

From this directory run `cargo run --offline --locked -j 1 --example sprite_studio`.
Try this small diamond, entering one command per line:

```text
edit
row 5 0000000FF0000000
row 6 000000F99F000000
row 7 00000F9999F00000
row 8 000000F99F000000
row 9 0000000FF0000000
paint 7 7 15
offer
approve export
approve import
deliver
```

`edit` enables the launcher's local Pixel Board. Coordinates and individual
paint colors are decimal 0–15. A row takes 16 hexadecimal palette digits;
zero displays as a dot. `show` displays the editor, `clear` resets it and
`view` displays the last delivered image. `close` disables editing and
cancels any offer; `quit` discards the whole session.

`offer` freezes the image and shows which apps will send and receive it.
You play both reviewers in one terminal. Only after both decisions does
the host copy the 256 pixels into a temporary local `RoomApp` and call
`SpriteBroker::prepare`. `cancel` discards the offer. To test stale consent,
make a second offer, approve both sides, then enter `revoke import`,
`approve import`, `deliver`. The viewer rejects the old snapshot and keeps
the first image. Revoking export works the same way. Start a new offer to
try again; each delivery attempt consumes its offer.

This synthetic example runs in memory with a fresh room and viewer per
session. There is no network, disk access, account data or forwarding
command. The broker retains up to 1,024 prepared transfer IDs per run.
The host controls all grants; the demo provides no authentication between
people or persistent replay protection. `iarsee-room-apps` is a dev
dependency. Run `cargo test --offline --locked -j 1 --example sprite_studio`
for the handoff and isolation tests.
