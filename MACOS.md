# macOS: Ritz 0.1.4

These scripts assemble a native `iarsee.app`, DMG and ZIP on macOS. The port
and its Ritz runtime must be built and tested on a Mac; this document is not
evidence that a macOS binary has been built or verified.

## Prerequisites and build

Use Python 3.11 or newer, Git, Rust and Cargo with the desired Apple Darwin
targets installed, and Xcode command-line tools (including clang, `lipo`,
`sips`, `iconutil`, `codesign`, `ditto` and `hdiutil`). AWS-LC, used by
Tailcat in the host as well as Beacon, requires its native build dependencies:
CMake, a C compiler and a compatible build tool; install any additional
AWS-LC prerequisites reported by Cargo. Install both Rust targets for a
universal build:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
python3 build_macos.py --arch universal
python3 package_macos.py --arch universal
```

Alternatively select `arm64` or `x86_64` in both commands. Run from the
repository root with all release resources present. Cargo builds with lockfiles;
the packaging notice generator runs `cargo metadata --locked --offline` for
the host, SDK and Beacon, so fetch the dependencies for the selected targets
before packaging. It includes dependency notices for the host's Tailcat and
AWS-LC dependencies as well as the SDK and Beacon. Review generated notices
for completeness before distribution.

The app is staged under `dist/macos`, with architecture-labelled archives and
SHA-256 files. Resources include seven themes, ten bundled demos, SDK and docs,
and the signed local `catalog/maple` package. Native poll, spark and beacon
manifests are copied from the SDK and their Windows `.exe` component names
are rewritten only in the staged bundle. The packager runs `check_desktop.py`
on the assembled app before signing. The checker requires Ritz and Vermont and compares
the staged Maple files byte for byte with the source checkout.

## Signing and verification

The default signature is ad hoc and is intended for local testing, not
notarized distribution. CI uses this default without signing secrets; Gatekeeper
may block its downloaded artifacts on another Mac. For a Developer ID build
provide the identity:

```sh
python3 package_macos.py --arch universal --sign-identity "Developer ID Application: Example"
python3 check_desktop.py macos dist/macos/iarsee.app
codesign --verify --deep --strict --verbose=2 dist/macos/iarsee.app
codesign -d --entitlements :- dist/macos/iarsee.app
lipo -archs dist/macos/iarsee.app/Contents/MacOS/iarsee
(cd dist/macos && shasum -a 256 -c iarsee-0.1.4-Ritz-macos-universal-SHA256SUMS.txt)
```

The checksum entries are relative to `dist/macos`. Verify the native plugin
architectures too, inspect the extracted ZIP and mounted DMG, and test
launching from Finder and from a different working directory with a fresh user
profile. Exercise themes, the local catalog, Wasm and native plugins, networking
and permissions. `check_desktop.py` checks structure and executable magic, not
actual architecture, code-signing, notarization or behavior.

Developer ID signing is not notarization: submit and staple artifacts using
Apple's current notarization workflow, then assess them with Gatekeeper on a
clean Mac before distribution. The bundle uses an entitlement for Wasmtime JIT;
review entitlements and hardened-runtime behavior for the target system.
