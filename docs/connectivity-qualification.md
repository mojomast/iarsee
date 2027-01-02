# C32 · Native connectivity qualification

**No operator evidence supplied. All 25 cells start MISSING.** This plan
extends the [platform worksheet](platform-qualification.md). The coordinator
owns the separate 26-step journey. A cell is one scenario on one configuration.
Do not add these counts to journey steps, Rust tests, hosted jobs, vault probes,
or individual checks and timings from a LAN worksheet.

## Run the offline tools

Use Python 3.11+ at the source checkout root. These commands only process
synthetic fixtures or an empty ledger. They do not launch the product.

```sh
python -I -S -B scripts/test_connectivity.py
python -I -S -B scripts/test_lan_evidence.py
python -I -S -B scripts/check_connectivity.py matrix
python -I -S -B scripts/check_connectivity.py row C32-ux:W
```

Use the **reviewed full source commit** for the candidate. The following
examples assume HEAD is that commit. Check it independently before recording
results. Keep ledgers private and outside version control.

POSIX shell, in a checkout with an existing private `target` directory:

```sh
rev=$(git rev-parse HEAD)
python3 -I -S -B scripts/check_connectivity.py template "$rev" > target/connectivity-empty.json
python3 -I -S -B scripts/check_connectivity.py validate "$rev" < target/connectivity-empty.json
```

PowerShell:

```powershell
$rev = git rev-parse HEAD
python -I -S -B scripts/check_connectivity.py template $rev |
  Set-Content -Encoding ascii target/connectivity-empty.json
Get-Content -Raw target/connectivity-empty.json |
  python -I -S -B scripts/check_connectivity.py validate $rev
$LASTEXITCODE
```

The empty example intentionally exits **1**. Never redirect `template` over
an active ledger. Copy the empty example to a new private ledger and append
completed `row` objects inside `runs`. Validate the updated copy using the
same input redirection and original revision. A template or blank row is
only a form; null placeholders cannot qualify.

## Selected configurations

These are representative combinations, not every possible OS pairing.
W = Windows x64, LX = Linux x64 X11, LW = Linux x64 Wayland, MI = macOS
Intel, MA = macOS Apple silicon. Keep display sessions and architectures
distinct. A single-device cell requires an operator on that native desktop.
Pairs and trios require independent physical machines and operators in the
order shown. One machine with multiple windows or virtual guests cannot qualify.

| Scenario | Configurations | Cells | Evidence boundary |
| --- | --- | ---: | --- |
| C27-group | W-LW-MA | 1 | Group membership and creator absence |
| C28-mail | W-LW-MA | 1 | Nonoverlapping clients and a separate service |
| C29-storage | W, LX, LW, MI, MA | 5 | Interactive native custody |
| C30-sync | W-LW-MA | 1 | Shared changes and recovery |
| C31-server | W-LW-MA | 1 | Private service lifecycle |
| C32-ux | W, LX, LW, MI, MA | 5 | Native first-use and accessibility |
| C32-lan | W-LX, W-MA, LW-MI | 3 | One existing physical LAN worksheet per pair |
| C33-assistant | W, LX, LW, MI, MA | 5 | Offline assistant controls |
| C34-controls | W-LX, W-MA, LW-MI | 3 | Consent controls with inert input only |

Keep separate ledgers for different candidate revisions, including Independence
and Renaissance. If only one branch has a feature, leave it blocked on the
other. Never assemble a passing candidate from multiple revisions. Features
with only a CLI, experiment, injected backend or loopback implementation stay
blocked for native product qualification. The matrix does not qualify real
audio, live capture, public service deployment, internet reachability, or
distribution.

## Authorized operators only

1. Obtain lab-owner and participant consent for each planned action, including
   any persistent storage, link interruption, service restart, reboot or
   cleanup. Use disposable OS users, fresh lab profiles and invented content.
   Keep the [private manifest](platform-qualification.md#evidence-manifest)
   for OS version, scale, storage backend and role assignment. No personal
   accounts, public endpoints, real messages, provider keys or paid services.
2. Require the [isolation and clock checks](physical-lan.md#1-prepare-and-isolate)
   before starting and after every interruption. Use a preapproved offline
   lab with no uplink. Keep only the named machines present. Stop on uncertain
   isolation, lost consent, unexpected participants, disclosure or data loss.
   If prerequisites are absent, record a blocker without starting a session.
3. Verify the full source revision, feature set and each local package against
   the independently reviewed SHA-256. Use the normal packaged desktop.
   For a previously extracted, approved candidate, run the applicable command
   from the package root (on macOS, from the parent of the approved bundle):

   | Platform | Launch command |
   | --- | --- |
   | Windows PowerShell | `.\iarsee.exe` |
   | Linux shell | `./bin/iarsee` |
   | macOS shell | `open ./iarsee.app` |

   Start in offline Lab. Keep IRC disconnected. Follow the
   [desktop guide](../GUIDE.md) and only approved feature-specific procedures.
   Never bypass an OS prompt or substitute an experiment for a missing UI.
4. For each row, request its exact fields with
   `python -I -S -B scripts/check_connectivity.py row C27-group:W-LW-MA`
   (substitute the ID printed by `matrix`). Apply the checks below. Mark only
   observed successes `pass`, wrong behavior `fail`, inconclusive or unrun
   work `skip`. After any stop, retain earlier failures and unobserved marks.
5. Close sessions, stop authorized lab services, and have the owner confirm
   retirement of disposable data, credentials, profiles, clipboard contents
   and transfer media. A deleted file alone cannot prove credential cleanup.
   Mark unresolved cleanup `skip` or `fail` on the attempted row. Keep the
   lab isolated until the owner resolves it.

### What to observe

- **C32-ux:** From a fresh Lab screen ask a first-time operator to open
  `/rooms`, find the room setup choices, then cancel back to Lab without
  creating an invitation. Use keyboard only. Start at the task cue and stop
  when keyboard focus returns to the original buffer. Record elapsed whole
  seconds rounded up (1–3600) and corrections (0–100; each wrong turn needing
  a reversal counts once). Record `fail` for an abandoned task or an exceeded
  range, `skip` if unmeasured. These measurements describe the task; there is
  no inferred speed target. Repeat navigation with the approved screen reader
  and at 200% scale. Check accessible names, focus order, status announcements,
  unclipped controls and Escape. Check Windows captions and mixed-DPI placement,
  Linux focus and dialogs under the named session, or macOS menus and Dock
  reopen. In `/appstudio` or `/workspaces`, cancel the native picker; then
  export a synthetic example and review on a fresh profile. Verify no inherited
  grants, no unintended writes after cancel and no IRC connection or leakage.
- **C32-lan:** Follow the [physical LAN run](physical-lan.md) in full with
  only that pair. Collect via `python -I -S -B scripts/lan_evidence.py collect physical`
  only after actual observations. Keep the original JSON and its separate
  `lan_evidence.py validate` summary privately. Insert the original object in
  `lan` exactly once. The validator calls the existing LAN validator and
  summarizer for all 19 checks, first ten setups and recovery cutoffs. Do not
  pool attempts, copy a worksheet across pairs, or enter a summary as evidence.
- **C27-group:** W creates, LW goes offline, W and MA continue. Return LW,
  then close W completely and continue on LW and MA. Restore W with current
  approval. Compare roster and ordered history locally. Check removal excludes
  future content and restored apps require fresh approvals.
- **C28-mail:** W sends, LW receives later, MA is the approved private service.
  Review the route, keep client sessions nonoverlapping and distinguish queue
  acceptance from recipient commit. Under the approved interruption procedure,
  restart the service and retry the same item after a lost acknowledgement.
  Require one durable copy and a reply in reverse. Without an approved way to
  observe receipt loss, leave that check unobserved.
- **C29-storage:** With separate persistent-storage authorization follow the
  [native storage procedure](platform-qualification.md). Check Credential
  Manager, persistent Secret Service or Keychain as applicable. Observe denial
  without plaintext fallback, deliberate restore after approved reboot, wrong
  identity rejection and reviewed clearing. A hosted disposable vault probe
  cannot fill this row.
- **C30-sync:** Review the exact shared scope on all three clients. Make
  independent edits, interrupt one client, restart and catch up. Compare the
  final shared state; revoke one participant and check pending edits stop.
- **C31-server:** Two clients W/LW, service MA. Require a separately approved
  local service procedure. Review and cancel a mismatched destination before
  connection, observe a visible outage, controlled restart and recovery with
  no public fallback. Confirm service shutdown. No service provisioning is
  performed by this tool.
- **C33-assistant:** In the integrated offline assistant, cancel a synthetic
  request, review a second proposed change, apply and undo it. Check no new
  authority or remote provider requirement. Block if offline operation is
  unavailable.
- **C34-controls:** Require a reviewed inert source with hardware input and
  recording unavailable. Decline once, then test separate consent, mute,
  focus loss and disconnect. Each interruption must stop the active indicator
  and require deliberate resumption. Stop before any live-device prompt.
  A passing row only covers the controls.

## Ledger and verdict

`iarsee-connectivity-1` accepts one ASCII JSON object through EOF, at most
256 KiB and 256 runs. Use only the fields produced by `template` and `row`
plus the optional package fields below.
No names, addresses, pins, invitation text, service locations, device IDs,
keys, message contents, screenshots, recordings, paths, raw logs or comments.

- For an unstarted run use, for example, `"blocked":{"C31-server:W-LW-MA":"feature"}`.
  Allowed reasons: `consent`, `equipment`, `isolation`, `build`, `feature`,
  `procedure`, `cleanup`. A blocked cell cannot simultaneously claim an
  operator run. Absence of both leaves `MISSING`.
- Use a unique neutral integer `attempt` (1–999999) and `utc_date` in
  `YYYY-MM-DD`. Use the exact `source` printed by `matrix` for an actual run.
  `synthetic`, `loopback`, `process`, `vm` and `hosted_ci` remain `PRACTICE`
  and earn no credit. Practice LAN records must use the synthetic LAN source.
- Provide the full lowercase 40-hex revision and 64-hex package SHA-256 for
  every listed role. The same target must retain the same package throughout
  the operator ledger. Confirm all prerequisite booleans, including that each
  required device was independently present. False prevents a pass.
- Retries get fresh attempt numbers. One cell earns at most one credit.
  A failure or incomplete attempt remains visible across retries. Identical
  physical LAN records are rejected as ambiguous even if collected separately;
  retain them for manual review and never alter timings to bypass the check.
- `validate` exits **0** only when every cell passes, **1** for valid but
  incomplete coverage, **2** for invalid input or revision mismatch. For
  invalid submissions retain only exit 2. The report lists fixed cell names,
  states and gaps. Keep the original sanitized ledger with the summary.
  The validator cannot authenticate a declaration, prove hardware independence
  or establish that operators submitted every attempt.

## Optional native package provenance

**Initial package status: INCOMPLETE, 0/15.** `validate` retains the existing
25-cell behavior verdict and adds a separate `package_status` report. The
15 single-device native cells are a subset of those 25. Never add the two
counts. An older ledger can pass the behavioral checks with zero package
credit. Conversely, package identity alone cannot establish UI behavior.
Use `validate-packages` with the same revision and ledger to gate package
status separately (0 all 15 qualified, 1 incomplete, 2 invalid).

```powershell
Get-Content -Raw target/connectivity-empty.json |
  python -I -S -B scripts/check_connectivity.py validate-packages $rev
```

### Offline fixture exercise

Use two distinct, inert local test files only. Set `$archiveFixture` and
`$executableFixture` to their respective paths. The synthetic test suite
creates its own temporary pair automatically.

```powershell
python -I -S -B scripts/check_connectivity.py hash-fixture $rev W $archiveFixture $executableFixture
python -I -S -B scripts/test_connectivity.py
```

`hash-fixture` reads only the two explicitly named files, in order. It
accepts stationary, nonempty regular files up to 16 MiB each, rejects links,
UNC paths and equal digests, and prints a `provenance` object without paths.
Use a trusted local directory, never a network mount or mapped drive. No
archive enumeration, extraction, executable launch or device detection
occurs. Target and revision come from the arguments. Exit 0 only indicates
successful hashing. Output always has `source: "fixture"` and
`clean_setup: false`. Keep both unchanged. Fixture hashes cannot qualify
a package. For practice use a synthetic row with the corresponding archive
digest in `packages`. Do not use this command for real packages.

### Recording a separately authorized native observation

Only after an actual operator run, attach these optional fields to the
private ledger. The validators never read a path from JSON.

1. At ledger level, `reviewed_packages` maps each reviewed target code to
   exactly `archive_sha256` and `executable_sha256`. Obtain these expected
   digests independently for the ledger revision and target from the reviewed
   release inventory. Never populate them from the observation itself.
2. On the corresponding `source: "native"` run add `provenance` with exactly
   the following fields. Pair and trio rows cannot carry it.

   | Field | Required value |
   | --- | --- |
   | `source` | `genuine_native` only when the operator actually used the genuine reviewed package on that native machine |
   | `target` | Exact cell target code |
   | `platform`, `architecture` | W: `windows`, `x86_64`; LX/LW: `linux`, `x86_64`; MI: `macos`, `x86_64`; MA: `macos`, `aarch64` |
   | `revision` | Same full lowercase 40-hex source commit as the ledger and validator argument |
   | `archive_sha256` | Observed original archive digest, identical to the row's `packages` value for this target |
   | `executable_sha256` | Observed digest of the exact extracted desktop executable used for the run |
   | `clean_setup` | Boolean true only for a fresh installation or extraction, disposable user and clean profile without inherited state |

   Both digests must be distinct, nonzero lowercase 64-hex SHA-256 values.
   For a universal macOS executable, record the full binary digest and the
   actual native architecture of the run. Keep the two architecture cells
   separate.
3. All prerequisites and cleanup must be confirmed. `MISSING` means no
   qualifying observation or missing provenance, `PRACTICE` identifies a
   fixture attached to a native row, `UNREVIEWED` means absent reference
   digests, `MISMATCH` means disagreement with a reference, and `INCOMPLETE`
   means a setup or prerequisite gap. A repeated native attempt cannot hide
   earlier gaps. Practice runs earn no credit. The report counts each cell
   once and prints fixed identifiers and verdicts only.

The tool compares supplied evidence. It cannot authenticate an operator,
verify the independence of the inventory, establish an executable's origin
inside an archive, or confirm a clean installation. Keep package status open
whenever that supporting evidence is unavailable.
