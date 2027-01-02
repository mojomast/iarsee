# iarsee studio

Use `crates/studio` in an Independence source checkout for these commands.
Desktop packages include this guide only. The standalone CLI requires Rust
and a populated Cargo cache for offline builds. It runs separately from
the desktop's Script Studio.

Standalone offline prototype for bounded, version 2 declarative projects. The
editable starting project is the `bundled_project()` data in `src/lib.rs`, not
an externally downloaded project. Its synthetic metadata lists the author
`iarsee Studio contributors`,
license `CC0-1.0`, and source identifier
`bundled:community-poll-v1`. These are metadata claims, not verified evidence of
authorship, license grant, or publisher identity.

## Build a local application

From this directory, start a builder session with a new filename:

```text
cargo run --offline --locked -j1 -- build club.json
```

Review the bundled starter and type `yes` if you accept its terms for your
remix. The builder shows the initial layout and redraws it after every
successful change, including `undo` and `redo`. It shows each counter at zero,
its step, and the unselected choices for each poll. **Requested capabilities:
none** applies to all supported controls. The schema rejects capability fields
and scripts. This preview starts no simulation and reads no external data.

Try these commands at `Studio>`:

| Command | What to enter next or expect |
| --- | --- |
| `remove poll` | The starter poll disappears. |
| `add text note` | Enter `Bring a book`. |
| `add counter seats` | Enter `Seats`. The initial step is 1. |
| `step seats` | Enter `2`. |
| `add poll day` | Enter `Meeting day?`, then `Mon \| Thu`. |
| `move day 1` | The poll moves to the top. |
| `undo` then `redo` | Watch the poll return to the bottom and then the top. |
| `save` | Review attribution, layout and filename. Type `yes` to create `club.json` and exit. |

`quit` discards the draft. Declining a save keeps the editor open. Saving
never replaces an existing file. `studio` is an alias for `build`, and `export`
is an alias for `save`. The same builder opens after a successful `edit`
review. Only the current project is saved. The last 32 changes stay in memory
during editing, including changes to the new contribution's license claim.
A new change clears redo; invalid or identical edits preserve it. Undo cannot
cross the start of the remix or change the source attribution.

Use 1–12 controls with unique IDs of 1–48 ASCII letters, digits, hyphens or
underscores. Titles, labels and individual options allow up to 160 UTF-8 bytes.
Polls need 2–8 distinct options. Positions start at 1. The project must fit
32 KiB. Each input line is limited to 1,024 bytes including its line ending;
oversized lines, invalid UTF-8 or EOF stop editing without saving.

Run the automated journey with visible previews:

```text
cargo test --offline --locked -j1 --test cli live_builder_walkthrough -- --nocapture
```

## Offline remix and recipient journey

From this directory with Rust and cached dependencies, run a self-contained
demo using the real CLI in two fresh directories under `target/cli-tests`:

```text
cargo test --offline --locked -j1 --test cli offline_remix_walkthrough -- --nocapture
```

The demo uses synthetic answers for a book club. It inspects the first project,
checks that skipping either review blocks editing, changes the meeting options,
then copies the remix back for an independent review. Expect `Friday: 0,
Saturday: 0` in the clean preview and one vote each in the simulation.

To try it yourself, inspect the bundled starter and open a new local copy:

```text
cargo run --offline --locked -j1 -- inspect
cargo run --offline --locked -j1 -- studio my-poll.json
```

Read the printed source and license claims. Enter `yes` to accept them for this
local remix. At the menu, choose `title` and enter a poll question, then choose
`options` and enter, for example, `Cats | Dogs`. Use `appearance` for the app
title and accent, `label hello` for the welcome text and `step counter` for
the increment (1–100). `inspect` shows the controls and their IDs. For other
projects, use `label <id>`, `step <id>`, `title <id>` and `options <id>`; the
two poll commands default to ID `poll`. Choose `preview` to see a
fresh empty session, `demo` and `yes` for a fresh synthetic run, and `preview`
again to see that demo state did not persist. Invalid edits leave the previous
project unchanged.

The new author claim is `Local creator` and the license defaults to
`Unspecified`. This allows inspection and local simulation but blocks further
editing from the file. **Only if you own the rights and intend to dedicate
your contribution under CC0**, choose `license` and type `CC0-1.0` before
export. This sets a claim for the new contribution alone. Choose `export`,
review the finished project, then type `yes` to write an inert package;
`quit` exits without export.

```text
cargo run --offline --locked -j1 -- inspect my-poll.json
cargo run --offline --locked -j1 -- edit my-poll.json another-poll.json
```

`inspect` validates and displays the controls, behavior and attribution without
starting a session or prompting for consent. `edit` makes a fresh local copy
only after separate `yes` answers for **every** source and license in the
displayed snapshot. Verify the claims independently first. The prototype
supports only `CC0-1.0` for reuse. An unsupported license anywhere in the
chain, a conflicting bundled starter claim, a declined review or end of input
stops the remix. `Editor::remix` still checks the exact bundled starter;
`Editor::reviewed_remix` provides the separate per-claim review for files.

Each remix receives a new identity using 128 bits
from the OS secure random source (collisions are possible but extremely
unlikely); random-source failure aborts. It records the immediate source ID,
revision and schema version and appends one attribution to the unchanged chain.
Validation requires distinct project IDs, the current ID and revision last,
and the immediate source ID and revision immediately before it for remixes.
The chain has room for 16 contributions including the original.

### Compare two files before remixing

Put both files in the current directory. For example, to review a proposed
replacement for `my-poll.json`:

```text
cargo run --offline --locked -j1 -- compare my-poll.json proposed.json
```

Both files must pass the same filename, regular-file, 32 KiB and schema checks
as `inspect` before any report appears. `-` shows the first file's values and
`+` the second's. JSON formatting differences are ignored. The report compares
identity, revision, immediate source, title and accent. It matches controls by
ID and attribution claims by project ID. Positions and poll options start at
1; changing an ID appears as a removal and an addition. Look for changes to
control kinds, labels, steps, choices and the author, license or source claims.
Each changed text value is quoted on its own line. The schema bounds each file
to 12 controls, 8 options per poll, 16 claims and 160 bytes per text value.

**Provenance is unverified**, even when the files match. Use `inspect` to read
unchanged claims and check all terms independently. `compare` runs no project,
writes no files, imports no grants and records no consent. `edit` still requires
its own review. A completed comparison exits successfully whether or not the
projects differ.

### Receive a project

To simulate a recipient on Windows PowerShell, from the crate directory use a
new directory and copy the package without overwriting. These commands assume
Cargo's default `target` directory and the build from the command above:

```powershell
New-Item -ItemType Directory target/recipient
[System.IO.File]::Copy('my-poll.json', 'target/recipient/my-poll.json', $false)
Push-Location target/recipient
../debug/iarsee-studio.exe receive my-poll.json
Pop-Location
```

Use another new directory if `target/recipient` already exists. The recipient
sees the validated package and its **unverified** claims
before being asked to type `yes` for a fresh local synthetic run; any other
answer declines. Nothing runs merely from review. `inspect`, `compare`, `build`,
`studio`, `edit` and `receive` accept only simple `.json` filenames in their
current directory.
Export writes and syncs a same-directory temporary file, then publishes it with
a no-overwrite hard link. A write or link failure cannot expose a partial
destination; unsupported filesystems fail closed. Temporary cleanup failures are
reported and may leave a temporary file. This is not a guarantee against a
process crash or power loss. Use a
working directory you control: filenames can still resolve through filesystem
links. Do not enter sensitive information as titles, options or metadata: these
fields are exported as plain text.

The older scripted `remix <new-file>`, `review <file>`, and `run <file>`
commands remain available; unlike the interactive commands, they accept paths.
`remix` asks for source/license review before exporting a fixed demonstration.
`review` shows the static inspection. **`run` now requires fresh confirmation**
just like `receive`; neither remembers any previous acceptance. Both simulate
the reviewed in-memory snapshot. No network or AI provider is used.

The library exposes `Project`, `Control`, `Editor`, `Session`, `View`, `Action`,
`decode`, `export`, `check_source`, `new_identity`, and an optional provider-independent
`SyntheticBuilder` trait. Controls are text, counter, and poll. Votes are one
choice per synthetic participant per poll; later votes replace earlier ones.
Each session starts empty and has a fixed action limit. Preview state is never
exported. Validation limits package bytes, text, lineage, controls, poll options,
counter steps and actions. Unknown fields, control kinds and schema versions
are rejected. Version 2 is intentionally incompatible with earlier version 1
packages; no automatic migration is performed. `revision` identifies the
project revision (currently 1 for created projects), while `version` identifies
the schema. No input is evaluated as code.

Attribution is preserved by the editor API, not cryptographically authenticated:
JSON can be forged or modified outside it. Source/license checking compares
claims only; recipients must independently verify provenance and license terms.
Only reuse material whose license you have reviewed. This prototype does not
establish publisher trust or import grants, paths, private data, or live
participants. A caller can construct a `Project` directly, so validate it before
use; the provided import, export and session entry points do so. The package is
inert data, not a sandbox for arbitrary programs. There is no persistence of
session state or real collaboration.
