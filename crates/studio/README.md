# iarsee studio

Standalone offline prototype for bounded, version 2 declarative projects. The
editable starting project is the `bundled_project()` data in `src/lib.rs`, not
an externally downloaded project. Its synthetic metadata lists the author
`iarsee Studio contributors`,
license `CC0-1.0`, and source identifier
`bundled:community-poll-v1`. These are metadata claims, not verified evidence of
authorship, license grant, or publisher identity.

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
answer declines. Nothing runs merely from review. `inspect`, `studio`, `edit` and `receive`
accept only simple `.json` filenames in their current directory, never paths.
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
