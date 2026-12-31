# Signed plugin packages in iarsee

iarsee can install and update signed plugins from local folders or the official
Ritz marketplace. Startup and reopening the browser make no marketplace
requests. Ordinary unsigned folders under `plugins/` are supported for local
development.

## Install or update

### In-app local catalog

Open `/catalog` or **iarsee → Plugin marketplace**, enter a local folder containing one subfolder per
signed package, and select **Refresh**. Select an entry to inspect its runtime,
requested permissions, claimed publisher and installed state. Invalid folders
are reported and skipped. The local browser works offline.
The Windows portable default is `catalog/` in iarsee's working directory.
Linux and macOS also look in their packaged resources. Signed installs go into
the writable plugin directory. On Unix, bundled package IDs are reserved.

**Try Maple.** Select **Maple tea break**. iarsee compares its signed publisher
with a dedicated demo key embedded in the executable. Choose **Install / update**,
then close the browser and enter `/demos maple` in `#lounge`. Allow the app,
select **Open**, and dock it. Send `!maple tea` and `!maple cider`. Each request
counts, including repeats, up to nine per choice. **Close** stops the vote and
**Reset** clears the counts. The app cannot reply to IRC.

The built-in demo key is `caaSP0FeG17HSX11i8xH9wofHz6x5bdZzBlYIgTEX08=`.
The temporary private key was discarded; this is a single demonstration
package. Use your own independently verified key for development and updates.

![Maple publisher and channel permission review](docs/screenshots/maple-review.png)

The key inside a package is only a claim: obtain the full publisher public key
independently through a trusted channel, compare it with the displayed claim,
and enter it before explicitly choosing **Install / update**. iarsee verifies
the signature and refuses an installation if the reviewed content changed.
Updates must match the existing publisher pin. The local installer permits
intentionally installing an older package from that publisher.

Installation or an attempted installation stops running apps and expires
session grants. Nothing is automatically enabled; review permissions and
enable the app separately in the plugin manager. Refresh the catalog to see
the current installed state.

### Online marketplace

From the plugin browser, select **Browse online** to request the official Ritz
catalog from GitHub. **Check releases** repeats that request and compares the
available signed releases with locally installed packages. Checking fetches
the index and small review files, but does not download a component. Select a
release to see its version, publisher and permissions. **Load screenshot**
fetches the optional preview separately, and **Download & install** fetches and
verifies the component before changing the installed package. **Local browser**
switches back to the offline catalog.

For a first install, paste a complete independently obtained publisher key.
An existing publisher pin or the built-in Maple demo key can supply that
independent verification. The app checks the downloaded bytes against the
signature and the exact review, and only offers an online update when both
packages have publisher-signed release numbers and the offered release is
strictly newer. Use the local installer to migrate an older unversioned
installation or to intentionally roll back. Maple is an unversioned demo
available for first-time installation; its original signing key was discarded.
Screenshots are marketplace previews, not signed package content.

Marketplace requests are confined to the official repository over HTTPS,
with no redirects and no background checks. Installation still expires
grants. Review and enable the package in the plugin manager after installing.

### Command line

Get the publisher's **full base64 Ed25519 public key** through a trusted channel.
Check it independently of the folder you received; the key listed in the
folder's `package.toml` is not proof of the publisher's identity.

From the iarsee working directory, where the `plugins/` folder lives:

```powershell
$PublisherKey = '<verified full base64 publisher key>'
cargo run -- --plugin-package install 'path\to\received-folder' $PublisherKey
```

The same command updates an existing package. The package ID comes from
`plugin.toml`; the source folder can have a different name. iarsee verifies the
signature, stages a local copy, and installs it under `plugins/<id>`. It
refuses to replace an unsigned developer plugin or use a different publisher
key for a pinned ID. If the install is interrupted, retry with the same trusted
key. If an installed package fails verification, move its folder out of
`plugins/` before retrying; its pin persists. There is no automatic key
rotation. The CLI permits installing an older valid release from the same
publisher.

In a running iarsee, run `/plugin reload` after installation, update or local
edits. The rescan stops running apps and expires all grants. Review and
enable the app again; the manager labels a verified publisher. A managed
package whose files were edited must be signed again and installed with its
pinned publisher key. Use a separate unsigned ID for local development.

Publisher verification does not enable an app or grant channel access.
A signed native program still needs an absolute path at host launch via
`--isolated-app` (AppContainer, bubblewrap or Seatbelt) or `--native-app` (full user access),
followed by review. See the [launcher limits](sdk/README.md#native-launch-modes).

## Publish a folder

Create an Ed25519 signing key once. `keygen` prints its public key and writes a
private PKCS#8 DER file at the path you choose. Store that file in a private
directory outside any package folder and keep it out of version control.

```powershell
cargo run -- --plugin-package keygen 'path\to\private\publisher.der'
cargo run -- --plugin-package sign 'path\to\release-folder' 'path\to\private\publisher.der'
```

The folder needs a valid `plugin.toml` and its declared component. Signing
creates `package.toml`. Use a fresh release folder for each update; `sign`
and `keygen` refuse to overwrite an existing output file. Share the manifest,
component and `package.toml`; publish the public key through a trusted channel.
Installation copies only those three files. Signed packages cannot bundle
additional runtime files.

For a versioned release, append a positive, increasing integer to `sign`:

```powershell
cargo run -- --plugin-package sign 'path\to\release-folder' 'path\to\private\publisher.der' 1
```

Each new online release of a package should use a number greater than the
previous release. For the official index (`marketplace/releases.json` on
`feature/ritz`), a format-1 listing names the package `id`, a full lowercase
Git commit `revision`, the lowercase `component_sha256`, and an optional
lowercase `screenshot_sha256`. At that revision the package files must be
under `catalog/<id>/`; the optional PNG is `docs/screenshots/<id>.png`.
Publish the referenced commit before publishing the index. Listing authors
cannot override hosts, branches, or individual download paths. The online
index is at most 32 KiB with 16 entries, component downloads are also capped
at 16 MiB, and PNG previews are capped at 512 KiB and 2048 by 2048 pixels.

Inputs must be regular files and local directories; the package CLI rejects
linked/reparse paths and Windows network drives. The manifest is limited to
4 KiB, `package.toml` to 1 KiB, and the component to 256 KiB for v1/v2 Wasm,
4 MiB for v3 Wasm or 128 MiB for v3 native.

An executable also accepts the same `--plugin-package` arguments. On Windows,
when using a GUI-subsystem release build from PowerShell, use `Start-Process`
with `-Wait`, `-RedirectStandardOutput`, and `-RedirectStandardError` to
capture command output.

## Package format

Version 1 `package.toml` has three fields: `version = 1`, `publisher` (the
32-byte raw Ed25519 public key in standard padded base64), and `signature`
(the 64-byte Ed25519 signature in the same encoding). The signed message is
the concatenation of:

1. The ASCII string `iarsee plugin package v1` followed by one NUL byte.
2. The 32 raw SHA-256 bytes of the exact `plugin.toml` file.
3. The 32 raw SHA-256 bytes of the exact component named by that manifest.

Version 2 adds `release` (a positive integer, up to `2^63 - 1`). It signs the
same two hashes, with `iarsee plugin package v2` and a NUL as the domain
prefix, immediately followed by the unsigned eight-byte big-endian release
number and then both hashes. The `version` in `plugin.toml` still identifies
the plugin interface; it is separate from the publisher's release number.

The local pin lives at `plugins/.packages/<id>/publisher.key`, separately
from the signed folder. iarsee checks a managed package at discovery and checks
its component again before loading it. The short publisher fingerprint shown
in iarsee is the first 16 hexadecimal digits of SHA-256 of the raw public key.
Use the full key for trust decisions. These checks assume your local
`plugins/.packages/` trust state is under your control.
