# Iarsee Studio

Standalone offline prototype for bounded, version 1 declarative projects. The bundled
original “Community poll” is dedicated to the public domain under CC0-1.0 by
Iarsee Studio contributors. Its source identifier is `bundled:community-poll-v1`.

## Offline remix and recipient journey

From this directory, using installed Rust and cached dependencies:

```text
cargo run --offline -- remix my-poll.json
cargo run --offline -- review my-poll.json
cargo run --offline -- run my-poll.json
```

Remix explicitly compares the bundled source and license claims, creates a new
identity, appends attribution, edits appearance, counter behavior and poll
options, previews isolated synthetic state, and exports without overwriting.
Review validates and displays all claims and controls; it does not execute a
session. Run is a separate explicit action and performs fixed synthetic local
actions. No network or AI provider is used.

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
