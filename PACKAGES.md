# Signed local plugin packages in iarsee

iarsee can install and update signed plugins from local folders. There is no
registry, download, background update, or automatic publisher trust. Ordinary
unsigned folders under `plugins/` are supported for local development.

## Install or update

### In-app local catalog

Open `/catalog` or **iarsee → Plugin browser**, enter a local folder containing one subfolder per
signed package, and select **Refresh**. Select an entry to inspect its runtime,
requested permissions, claimed publisher and installed state. Invalid folders
are reported and skipped. The catalog never downloads packages.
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
Updates must match the existing publisher pin. There is no release ordering:
an older signed package can be installed over a newer one.

Installation or an attempted installation stops running apps and expires
session grants. Nothing is automatically enabled; review permissions and
enable the app separately in the plugin manager. Refresh the catalog to see
the current installed state.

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
`plugins/` before retrying; its pin persists. There is no automatic key rotation
or release ordering; installing an older valid release from the same publisher
is possible.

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

The local pin lives at `plugins/.packages/<id>/publisher.key`, separately
from the signed folder. iarsee checks a managed package at discovery and checks
its component again before loading it. The short publisher fingerprint shown
in iarsee is the first 16 hexadecimal digits of SHA-256 of the raw public key.
Use the full key for trust decisions. These checks assume your local
`plugins/.packages/` trust state is under your control.
