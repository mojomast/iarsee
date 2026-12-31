# Unix plugin workers and launchers

The client starts a separate copy of its executable per enabled Wasm guest.
Keep the `wasm_worker::maybe_run()` dispatch before desktop initialization
on all platforms, including inside the macOS bundle. The worker needs neither
a display nor a staged copy of the component on disk.

## Integration

- `Cargo.toml` needs `libc = "0.2"` in `[target.'cfg(unix)'.dependencies]`.
- In `src/plugins.rs`, call `wasm_worker::configure_engine` before
  `Engine::new(&config)` so all three worker protocol versions use a small
  linear-memory reservation. The default multi-GiB Wasmtime reservations
  exceed the Unix worker budget:

  ```rust
  #[cfg(unix)]
  wasm_worker::configure_engine(&mut config);
  ```

## Supervision

- The worker validates frame lengths before reading payloads: up to 4 MiB for
  the component and 32 KiB per event or reply. The host allows 10 seconds for
  the startup exchange and 3 seconds per event exchange. I/O failure, timeout,
  or cancelling an in-flight exchange tears down the transport.
- On Linux and macOS, the helper applies hard resource limits before reading
  any stdin. It preserves stricter inherited limits. The budget is 60
  cumulative CPU seconds, 64 open file descriptors, no core dumps or regular
  file writes, and 512 MiB of virtual address space on Linux. On macOS the 512 MiB budget is
  added to its measured post-exec virtual size to account for the image and
  dyld shared cache. These limits are per worker. Setup failure closes the
  streams before the startup acknowledgement.
- Unix teardown sends `SIGKILL` to the worker's private process group
  before handing the direct child back to Tokio for reaping. Linux also
  sets `no_new_privs` and a parent-death signal before exec. On macOS an
  idle worker sees stdin EOF if the host is killed without running teardown;
  an in-flight operation may run until I/O fails or the CPU budget is reached.
- The Unix process and resource boundary complements Wasmtime's existing
  fuel, stack, store and empty-linker controls. The helper runs as the current
  user; there is no separate filesystem or network sandbox for native code
  executing in the helper. Wasm has no WASI or other host imports.
- On Windows, the Wasm worker still requires its kill-on-close job with a
  one-process and 512 MiB job-memory cap.

## Native app authorization and UI

Native v3 apps require the exact absolute executable path in `--isolated-app`
or `--native-app`, plus in-app approval. If both flags name the same image,
isolation takes precedence. Discover the platform executable before matching
the argument: keep Windows `.exe` support and resolve extensionless Unix
components to executable ELF (Linux) or Mach-O (macOS) files. The Unix launcher
rejects setuid/setgid images. Keep the package in a dedicated plugin directory
under your control: the Unix digest check verifies the image read from disk,
but holding it open does not lock the pathname or any adjacent libraries.

Use `Windows AppContainer`, `Linux bubblewrap`, or `macOS Seatbelt` as the
isolated label. Describe `--native-app` as ordinary execution with current-user
access. The locked hint should show both flags and require the exact absolute
path to the trusted platform executable. A missing sandbox or failed setup is a
launch error; the UI should not offer an automatic retry with ordinary access.

- **Linux:** Requires system bubblewrap (`/usr/bin/bwrap` or `/bin/bwrap`),
  unprivileged user namespaces allowed by the kernel and distribution policy,
  and Linux 5.11+ for close-on-exec descriptor filtering. There is a private
  network and PID namespace, read-only system libraries and plugin directory,
  and a fresh `/tmp`. The package is mounted at `/plugin`; use relative paths
  for package assets. Keep host data and IPC sockets out of the mounted plugin
  directory. Bubblewrap terminates the PID namespace on teardown, including
  descendants that leave the original process group.
- **macOS:** Requires `/usr/bin/sandbox-exec`. The default-deny Seatbelt
  profile allows read access to the package and selected system libraries,
  allows execution of the approved image, and denies forks, network access,
  and file writes. Seatbelt uses the resolved executable path.
- **Ordinary Unix execution:** The child starts in a private session without a
  controlling terminal. On disable, process exit, or a failed/cancelled
  exchange, the host kills that process group. Ordinary execution trusts the
  app: descendants that deliberately leave that group can outlive it. Linux
  also sets `no_new_privs` and a parent-death signal on the direct child.

## Wasm checks

From the repository root on each platform, with the desktop binary built,
the existing helper smoke check can exercise all source `.wat` plugins without
opening a window. Pass the native binary path as the first argument:

```sh
python3 -c '
from pathlib import Path
import sys
from verify_portable import wasm
wasm(Path(sys.argv[1]).resolve(), Path.cwd())
' /absolute/path/to/iarsee
```

For a supervisor check, enable a Wasm plugin in the client, invoke one
command or open one app, then disable it and verify its helper PID exits.
Check that a failed startup or a timed-out exchange leaves no running helper.
On macOS run the protocol smoke check against the final signed bundle
executable too; its signing policy must allow Wasmtime's JIT.

## Native checks

1. Launch with `--isolated-app /absolute/path/to/poll`, approve Poll, and open
   its app view. Repeat with `--native-app` and confirm the label changes.
   Also check both flags together, a wrong path, and a changed binary.
2. With a trusted test plugin, probe reading a file outside the mounted
   package, writing beside its executable, and connecting to a host loopback
   listener. All should fail under isolation. Linux should permit writing
   under `/tmp` in its own namespace. On macOS, check that child creation is
   denied. Apps that need host loopback or IPC, such as Beacon and Duet, are
   unsuitable for this isolated mode.
3. Verify disable and an exchange timeout kill the app and any subprocesses
   in its group. On Linux also check a sandboxed descendant that creates
   its own process group. Repeat with the direct app exiting first.
4. On a test system without the platform sandbox (or with Linux user
   namespaces denied), launch with `--isolated-app` and confirm the app reports
   an error and its code does not run, even when both flags are supplied.
