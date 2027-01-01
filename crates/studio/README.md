# iarsee studio

Standalone offline prototype for bounded, version 2 declarative projects. The
editable starting project is the `bundled_project()` data in `src/lib.rs`, not
an externally downloaded project. Its embedded attribution claims the author
original author string `Iarsee Studio contributors` (preserved verbatim),
license `CC0-1.0`, and source identifier
`bundled:community-poll-v1`. These are metadata claims, not verified evidence of
authorship, license grant, or publisher identity.

## Offline remix and recipient journey

From this directory, using installed Rust and cached dependencies, create a
package in the current directory:

```text
cargo run --offline -j 1 -- studio my-poll.json
```

Read the printed source and license claims. Enter `yes` to accept them for this
local remix. At the menu, choose `title` and enter a poll question, then choose
`options` and enter, for example, `Cats | Dogs`. Choose `preview` to see a
fresh empty session, `demo` and `yes` for a fresh synthetic run, and `preview`
again to see that demo state did not persist. Choose `export` and `yes` to
write an inert package; `quit` exits without export. Invalid edits leave the
previous project unchanged. Each remix receives a new identity using 128 bits
from the OS secure random source (collisions are possible but extremely
unlikely); random-source failure aborts. The author claim is `Local creator`;
the appended remix license is `Unspecified`, not a grant. The UI only edits the
exact bundled starter, never imported packages. The library also rejects any
source other than the exact bundled starter, including remixes with unreviewed
additional license claims. A user must review and explicitly accept the
displayed claims; matching them does not authenticate them or review their
legal terms. The original attribution is preserved verbatim. Each remix records
the immediate source identity, project revision and schema version separately,
and appends attribution for the new identity and its revision.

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
answer declines. Nothing runs merely from review. Both interactive commands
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
`remix` asks for source/license review before exporting a fixed demonstration
and `run` explicitly starts a synthetic
session. No network or AI provider is used.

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
