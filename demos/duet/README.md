# Duet signal lights

Duet is an experimental Windows native iarsee plugin for two people who
already know and trust each other. Each sets their own light to **Ready** or
**Waiting**. **Open** and **Refresh** read the current lights. **Draft** previews
a summary for optional insertion into the composer. The manifest
asks only for `channel.draft`.

The plugin's default process handles iarsee JSON and reads a current-user-only
Windows named pipe on demand. A separately started pairing process owns all
networking. The pipe carries only button requests, connection status and the
two light states. The panel can be opened without a helper or Internet access.

## Build and test

Use Go 1.27.4 or later (automatic Go toolchain download also works). Tailcat
is pinned to `github.com/tailscale/tailcat v0.8.0`. From the workspace root:

```powershell
$root = (Get-Location).Path
$env:GOPATH = Join-Path $root 'target/duet-go'
$env:GOCACHE = Join-Path $root 'target/duet-cache'
$env:GOTMPDIR = Join-Path $root 'target/duet'
New-Item -ItemType Directory -Force $env:GOTMPDIR | Out-Null
$tags = 'ts_omit_captiveportal,ts_omit_portmapper'
go -C demos/duet build -tags $tags -trimpath -o (Join-Path $env:GOTMPDIR 'duet.exe') .
go -C demos/duet test -tags $tags -count=1 -v ./...
```

The build tags disable captive-portal and port-mapping probes. The tests
simulate both lights over an in-memory connection and exercise the Windows
pipe and panel JSON. The tagged Tailcat test also runs the real library
against an in-process loopback relay and checks peer admission. Neither test
requires a public relay. After fetching the dependencies and toolchain once,
you can set `$env:GOPROXY = 'off'` for a subsequent test run.

## Pair in person, then open the panel

1. Each person builds a copy on their own Windows PC. In separate private,
   unrecorded PowerShell terminals in the directory containing the executable,
   one runs `.\duet.exe pair host` and the other runs `.\duet.exe pair join`.
   Do not redirect output or use a recorder, transcript, or shared screen.
2. The joiner reads the displayed one-time join code to the verified host.
   The host types it in the host prompt. Both should confirm in person who
   is at the other terminal; an IRC nick does not verify anyone's identity.
   Prompts hide input. Type manually, without the clipboard. Escape or
   Ctrl+C cancels a prompt.
3. The host types `CONNECT` to approve network access. The host reads the
   private invitation to the same verified joiner, who types it and then
   types `CONNECT` to approve their own connection. Keep this exchange out
   of IRC, including private messages. The host's pairing window is two
   minutes, including relay setup. On timeout, start a new pairing on both
   PCs.
4. Once both terminals report a connection, leave the helpers running.
   Copy `target/duet/duet.exe` and `demos/duet/plugin.toml` to `plugins/duet/`
   on each PC. Launch iarsee with `--native-app` and the absolute path to the
    installed `duet.exe`. In the intended channel, use `/demos duet` and
    choose **Trust & run**. Reopen the panel with `/app duet`.
5. Use **Ready** or **Wait**, and **Refresh** to see partner changes. Only
    **Draft** offers a summary for review. Use **End** or Ctrl+C in the
   helper terminal to stop. Each helper also stops after ten minutes of
   connected time. Run a new pairing for another session.

## Scope and limitations

Tailcat uses fresh keys, its default WireGuard pre-shared key, and the
selected region from its default public DERP map. The host allowlists the
joiner's ephemeral key and verifies it again on accept. The joiner gets
the host's identity in the private invitation; no contact keys or
invitations are saved. One dedicated stream uses a fixed app/version
handshake and single-byte light changes, with at most 120 updates per
direction. Buttons are locally rate-limited. There is no shell, file
transfer, proxy, or generic forwarding.

Public infrastructure sees connection metadata, and Tailcat's direct-path
discovery can share network endpoints with your partner. Relay availability
and connection setup depend on network conditions; the public relay path
has not been exercised here. The helper is intentionally independent of
iarsee: closing the panel, disabling the plugin, or exiting iarsee does
not stop it. Use the terminal to cancel in those cases. A silent network
failure may only become visible on the next update or at expiry. Keep the
helper and plugin in the same Windows user account and use only where you
trust that account and the PC. There is one helper per Windows user and no
binding between an IRC channel and the outside-IRC contact.
