# Ritz desktop port handoff

Use `feature/ritz` for 0.1.4 testing; `feature/vermont` remains the 0.1.3
testing branch. Vermont combines work from the 0.1.2
[macOS PR #1](https://github.com/mojomast/iarsee/pull/1) and
[Linux PR #2](https://github.com/mojomast/iarsee/pull/2). Keep those reviews
separate. Base Ritz fixes on the same candidate commit and report its SHA
with each result. Leave shared release tags to the release owner.

## Native verification

1. Follow [Linux](LINUX.md) or [macOS](MACOS.md). Run formatting, locked
   tests, strict Clippy and native packaging. The Desktop checks workflow
   covers the host, real Wasm worker, SDK and Beacon on both runners.
2. Launch the extracted build from outside the checkout with a fresh test
   profile. Check Lab startup, seven themes, all ten example manifests, and
   `/catalog` → Maple → install → `/demos maple`. Confirm grants expire on
   update and no plugin starts on restart. See [worker checks](UNIX-WORKERS.md).
3. Test `/detach` across displays, keyboard focus and independent drafts.
   Try the [script example](AUTOMATION.md), `/effects`, the F1 reel and
   reduced motion. Exercise `/list`, `/whois fern`, `/studio`, `/keys`,
   `/links`, and `/desktop`. Test saved logins with disposable credentials only.
4. With two consenting testers, follow [Contacts](PEERS.md) over different
   networks. Check key comparison, expiry, End, decline, a successful file,
   and a destination that already exists. With three testers, check `/friends`
   group roster confirmation and disconnects. Keep invitations out of reports.
5. On Linux check X11, Wayland, XDG data permissions, desktop metadata and
   bubblewrap failure. On macOS verify both architectures, menus, Dock reopen,
   Keychain, JIT entitlements and Seatbelt. Report signing and notarization
   separately. Include checksums and redacted screenshots with the results.

`src/platform.rs` resolves Windows portable folders, XDG locations and macOS
Application Support and bundle resources. `IARSEE_DATA_DIR` redirects state
and Unix user plugins for test runs. Package scripts rewrite native component
names only in the stage. Preserve the signed Maple files byte for byte.

## Read-only staged-payload preflight

Requires Python 3.11+; no third-party Python packages. Run on a fresh extracted
or assembled stage, **not** a live installation or user profile:

```text
python check_desktop.py linux <prefix-containing-bin-and-share>
python check_desktop.py macos <path-to-iarsee.app>
```

The default expected version is `0.1.4`; `--version 0.1.3` selects Vermont for an
explicitly selected test version. On Linux the first AppStream release version
must match exactly, so update metadata or specify the intended version label.
On macOS the check uses `CFBundleShortVersionString`. The checker requires the
seven themes (six for Vermont), the separate Maple catalog, seven bundled Wasm manifests/components, three native
manifests and matching extensionless binaries, notices, platform metadata,
and ELF/Mach-O magic. It rejects symlinks and common user-data names. It checks
execute permission bits on Unix hosts, but cannot reliably inspect Unix modes
on Windows. Failure exits 1; success exits 0.

This is a structural preflight, not proof that an executable is complete,
correct architecture, safe, signed, notarized, or runnable. It does not execute
the app or validate signatures, package checksums, plugin behavior, all metadata
semantics, or exhaustively detect secrets/user data. Review staged contents and
run platform-native verification separately. It deliberately rejects symlinks,
so check the Linux prefix inside an AppDir rather than its symlinked AppDir
wrapper; use clean extracted stages rather than archives.
