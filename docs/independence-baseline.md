# Windows desktop independence baseline

Baseline artifact: preserved locally as `target/iarsee-tailcat-baseline.zip`,
identified as Tailcat at commit `b1c48f06e6acc64f7f8739baf714e9c3ee940183`.
The ZIP is 29,093,036 bytes (27.74 MiB); its 131 entries total 72,175,321
uncompressed bytes (68.83 MiB). SHA-256:
`1206f71638b6ac2990520b06523df7a9d53a473923ed46c35e8304291b259f8c`.
Sizes are archive and ZIP entry sizes, not installed disk usage.

## Runtime status

On 2027-01-01, a single trusted-build **local-lab** trial ran on a Windows
64-bit host (build 26300, Intel Core i7-14650HX, 68,413,153,280 bytes RAM).
Wi-Fi and Tailscale were active. The build was trusted to start offline with a
fresh profile; network access was **not blocked or monitored**, so the trial
does not establish that no network traffic occurred. No network settings were
changed, and no Rust build was performed.

| Metric | Result |
| --- | ---: |
| Visible responsive window | 0.963 s |
| First `WM_NULL` | 6.221 ms |
| Idle CPU, percent of one core | 5.937% over 10.000 s |
| Working set | 125,259,776 bytes |
| Private bytes | 95,346,688 bytes |
| Ten subsequent `WM_NULL` calls | 0.0108–0.0612 ms |

The application process was PID 93468; cleanup used its retained process handle.
These are one-run proxy measurements, not a benchmark distribution or an
independently isolated offline result.

## Independence preview · d3d4ffc

The first verified Windows development ZIP contained 138 entries,
29,520,104 bytes compressed and 73,396,030 bytes unpacked. SHA-256:
`337d95def487a6aba2fcabf4a2a9ad3f037acec29be5213871e2b5c24e58b53d`.
One fresh-profile `--local-lab` run on the same host measured 0.865 s to a
responsive window, 10.467 ms first `WM_NULL`, 0.937% of one core over
10 seconds, 132,280,320 bytes working set and 102,449,152 private bytes.
The subsequent ten pings ranged from 0.0116 to 0.0887 ms. Networking
was neither blocked nor monitored. The development archive name is reused;
identify this measurement by hash. Single trials cannot establish a speedup.

## Independence preview · 26df915

Five sequential fresh-profile trials on private Windows desktops used
`python -B scripts/windows_preview.py target/iarsee-26df915.zip` in
`local-lab` mode. Each run produced a measurement and 13 caption and
scrolling captures. ZIP SHA-256:
`958f5542164673a6ab6b43c6e304a5c8210859c9d2f75985587d3c13762382e5`.
The separate single smoke trial in the [ledger](independence.md) is
excluded. The network was neither blocked nor monitored.

| Metric | Minimum | Median | Maximum |
| --- | ---: | ---: | ---: |
| Visible responsive window (s) | 0.734 | 0.782 | 1.238 |
| First `WM_NULL` (ms) | 0.040 | 1.631 | 25.051 |
| Idle CPU (% of one logical core over 10 s) | 0.781 | 0.937 | 1.406 |
| Working set (bytes) | 126,861,312 | 126,996,480 | 127,152,128 |
| Private bytes | 100,347,904 | 100,442,112 | 100,532,224 |

Across 50 subsequent `WM_NULL` round trips, median latency was 0.0174 ms,
inclusive 95th percentile 0.1843 ms and maximum 0.3201 ms. Startup times
in run order were 1.238, 0.756, 0.798, 0.734 and 0.782 seconds. Local
evidence directories under `target/` in the same order:

- `iarsee-qa-f8b97843bb9640ebb5ef12e85106f81f`
- `iarsee-qa-a2085afa6ddd4f69a8f3d6c95203dd56`
- `iarsee-qa-363842f882a74b69a809ce6222a45283`
- `iarsee-qa-e16800523ac24f12b5bb76673b17f4ef`
- `iarsee-qa-632a8182d10e4191b2a57f1b99283aa1`

## Paired Windows loopback · fixture 4364c7f

The instrumented fixture used source `d9a2a8c`, private desktops and a
synthetic vault. Three fresh pairs ran sequentially. The parent timestamped
Enter dispatch and complete event lines from the child pipes with a monotonic
clock. The intervals include automation, UI polling and scheduling. The
endpoint is a UI state change; visible rendering and human action were
outside the measurement. No physical LAN was involved.

| Interval, milliseconds | Trial 1 | Trial 2 | Trial 3 | Median |
| --- | ---: | ---: | ---: | ---: |
| Host confirmation to both connected | 896.6 | 1078.5 | 791.5 | 896.6 |
| Guest confirmation to both connected | 351.8 | 440.5 | 305.5 | 351.8 |
| Host send to guest transcript | 65.9 | 52.1 | 56.4 | 56.4 |
| Host send to device receipt | 85.1 | 69.1 | 84.4 | 84.4 |
| Guest send to host transcript | 64.7 | 66.4 | 51.7 | 64.7 |
| Guest send to device receipt | 84.2 | 80.2 | 73.3 | 80.2 |
| First board edit to guest snapshot | 41.9 | 26.0 | 51.3 | 41.9 |

Host confirmation includes invitation creation, automated transfer and
guest review. The coordinator recomputed all 21 intervals from `timing.json`
in `target/team-pair/target/` under `pair-timing-i54e39ve`,
`pair-timing-bn7m3uh6` and `pair-timing-76igp11q`. The initial incomplete
trial `pair-timing-x125xks8` was excluded.

## Offline creator workflow · ff0746c

The Studio worker used release CLI `5dc992c` on Windows, integrated at
`ff0746c`. Each of five runs used two fresh working directories and scripted
answers. The first creator built a synthetic meeting poll with a CC0 claim.
The second inspected it, reviewed both source claims, changed the poll from
Mon/Tue to Fri/Sat, moved it, set the counter step to three and added a note.
The first creator compared both files and approved a local simulation.
Each run preserved attribution, issued fresh project IDs and produced one
vote per option and a counter value of three after approval.

Measured wall times in milliseconds: 66.43, 49.04, 51.55, 68.27 and 64.82
(median **64.82**). These include five process launches, two file copies,
validation, synced saves and simulation. Compilation, profile creation,
post-run assertions, human reading and typing were excluded. These figures
cannot establish how quickly a new creator can learn the tools.

## Repeatable procedure

Use Windows with Python 3.11+ and an interactive desktop, preferably a disposable
VM with its network adapters disconnected or a separately enforced outbound
block. Confirm isolation independently for the *entire run*, including child
processes. The flag below is an operator attestation, **not** a network sandbox
or a connectivity test. Do not use it on a connected host without such a block.
From the parent workspace, for the baseline:

```powershell
python -B scripts/measure_desktop.py target/iarsee-tailcat-baseline.zip --offline-isolated
```

For the integrated build, supply its ZIP instead, keeping the same host, display,
power state, isolation, durations and procedure. Record the complete JSON and
artifact identity; run multiple fresh trials and compare distributions rather
than treating a single trial as representative. A nonzero exit means no valid
measurement; investigate rather than filling in missing values.

The tool extracts to a temporary directory inside the worktree and creates an
empty disposable profile there. It redirects `IARSEE_DATA_DIR`, common profile
and temporary environment variables, and sets the working directory to that
profile. The packaged resources are disposable copies. It never targets an
installed application by name; cleanup terminates only its own launched process
using the retained process handle. It does not enumerate or kill children.
Windows APIs, credential stores, or software not honoring environment overrides
could still access other user state; use a disposable OS account or VM for
stronger isolation. This is not an OS-level filesystem or network sandbox.

`visible_responsive_seconds` runs from launch to the first visible top-level
window owned by the launched PID that responds to `WM_NULL`; this is a readiness
**proxy**, not proof that the UI finished rendering or is usable. After five
seconds settling, CPU is sampled over ten seconds by default as percentage of
one logical core; working set and private bytes are a single end-of-sample
process snapshot. Ten synchronous `WM_NULL` round trips measure Windows message
queue responsiveness, not actual input-to-paint latency. Values exclude child
processes. Window enumeration and timer scheduling introduce measurement noise;
an unresponsive window times out rather than producing a latency. No pass/fail
performance thresholds are implied.

To repeat the less-isolated local-lab trial on a trusted build known to start
offline with a fresh profile, use `--local-lab` instead of `--offline-isolated`.
It is an explicit operator trust decision and does not verify, prevent, or
observe network traffic. Never use it for an untrusted or unknown build.

```powershell
python -B scripts/measure_desktop.py target/iarsee-windows-dev.zip --local-lab
```

The C4 measurement runner requests `SW_SHOWNOACTIVATE` so the trial can
open a visible window without taking keyboard focus. Use the same launch
mode for both builds when making a comparison.
