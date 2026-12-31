# Beacon · a local Tailcat round trip in Rust

**Ping** creates two ephemeral peer identities and a TLS relay bound to
`127.0.0.1`. The server admits only the generated client key. Both stream
endpoints check the remote key before exchanging `iarsee:ping` and
`iarsee:pong`. **Share** previews the reply count and last round-trip time.
The timer starts after connection setup. **Clear** resets the panel.

The plugin requests `channel.draft` only. It never reads the channel, dials
another machine or accepts user-supplied addresses. UDP is disabled. The
embedded relay configuration is approved only because this process just
created it. The two-second timeout leaves room for the host's reply deadline.

![Two verified local replies and the optional draft preview](../../docs/screenshots/beacon.png)

## Try the portable build

```powershell
.\iarsee.exe --native-app (Resolve-Path .\plugins\beacon\beacon.exe).Path
```

Choose a channel, run `/demos beacon`, review the full-trust warning, select
**Trust & run**, then **Ping**. This is an optional native executable.

## Build from source

Use Rust 1.100.1 or later, MSVC, the Windows SDK, CMake and NASM. Run from
the repository root:

```powershell
cargo test --locked --release --manifest-path sdk/beacon/Cargo.toml --target-dir target/beacon
cargo build --locked --release --manifest-path sdk/beacon/Cargo.toml --target-dir target/beacon
New-Item -ItemType Directory -Force plugins/beacon | Out-Null
Copy-Item target/beacon/release/beacon.exe,sdk/beacon/plugin.toml plugins/beacon/
.\target\release\iarsee.exe --native-app (Resolve-Path .\plugins\beacon\beacon.exe).Path
```

The [independent Rust implementation](https://docs.rs/tailcat-rust/0.2.2/)
targets classic TCP interoperability with Go Tailcat v0.8.0. Hybrid invites
are outside this example. This test covers a local stream on Windows;
NAT traversal, public relay fallback and two-device interoperability require
separate testing. See [Duet](../../demos/duet/README.md) for the Go prototype.

`src/relay.rs` and `src/wire.rs` come from the upstream
[test relay](https://github.com/rcanoff/tailcat-rust/blob/d8fb26641548a72446966c00a903aaa8b30830c1/tests/support/relay.rs)
and [wire module](https://github.com/rcanoff/tailcat-rust/blob/d8fb26641548a72446966c00a903aaa8b30830c1/src/wire.rs).
See [license](LICENSE), [upstream notices](THIRD_PARTY_NOTICES.md) and
[dependency notices](DEPENDENCY_LICENSES.txt).
