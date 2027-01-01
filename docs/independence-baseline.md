# Windows desktop independence baseline

Baseline artifact: `target/iarsee-windows-dev.zip` from the parent workspace,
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

## Repeatable procedure

Use Windows with Python 3.11+ and an interactive desktop, preferably a disposable
VM with its network adapters disconnected or a separately enforced outbound
block. Confirm isolation independently for the *entire run*, including child
processes. The flag below is an operator attestation, **not** a network sandbox
or a connectivity test. Do not use it on a connected host without such a block.
From the parent workspace, for the baseline:

```powershell
python -B target/team-i/scripts/measure_desktop.py target/iarsee-windows-dev.zip --offline-isolated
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
python -B target/team-i/scripts/measure_desktop.py target/iarsee-windows-dev.zip --local-lab
```
