# Iarsee Studio

Standalone offline prototype for bounded, version 1 declarative projects. The
editable starting project is the `bundled_project()` data in `src/lib.rs`, not
an externally downloaded project. Its embedded attribution claims the author
“Iarsee Studio contributors”, license `CC0-1.0`, and source identifier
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
previous project unchanged. The example uses identity `my-poll` and author
claim `Local creator`; the appended remix license is `Unspecified`, not a grant.
The editor compares the bundled source/license strings, but does not verify
them. It preserves existing lineage and appends the remix claim.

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
Export uses exclusive creation and will not overwrite an existing file. Use a
working directory you control: filenames can still resolve through filesystem
links. Do not enter sensitive information as titles, options or metadata: these
fields are exported as plain text.

The older scripted `remix <new-file>`, `review <file>`, and `run <file>`
commands remain available; unlike the interactive commands, they accept paths.
`remix` exports a fixed demonstration and `run` explicitly starts a synthetic
session. No network or AI provider is used.

The library exposes `Project`, `Control`, `Editor`, `Session`, `View`, `Action`,
`decode`, `export`, `check_source`, and an optional provider-independent
`SyntheticBuilder` trait. Controls are text, counter, and poll. Votes are one
choice per synthetic participant per poll; later votes replace earlier ones.
Each session starts empty and has a fixed action limit. Preview state is never
exported. Validation limits package bytes, text, lineage, controls, poll options,
counter steps and actions. Unknown fields, control kinds and schema versions
are rejected. No input is evaluated as code.

Attribution is preserved by the editor API, not cryptographically authenticated:
JSON can be forged or modified outside it. Source/license checking compares
claims only; recipients must independently verify provenance and license terms.
Only reuse material whose license you have reviewed. This prototype does not
establish publisher trust or import grants, paths, private data, or live
participants. A caller can construct a `Project` directly, so validate it before
use; the provided import, export and session entry points do so. The package is
inert data, not a sandbox for arbitrary programs. There is no persistence of
session state or real collaboration.
