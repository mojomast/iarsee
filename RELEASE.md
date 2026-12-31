## iarsee 0.1.4 · Ritz

[Download the desktop preview](https://github.com/mojomast/iarsee/releases/tag/v0.1.4) for Windows x64, Linux x86_64 and macOS (Apple silicon and Intel). See the [Ritz release notes](https://github.com/mojomast/iarsee/blob/v0.1.4/RELEASE.md) for installation, changes since Vermont and verification details.

## iarsee 0.1.3 · Vermont

[Windows x64 preview and release notes](https://github.com/mojomast/iarsee/releases/tag/v0.1.3-windows.1)

## iarsee 0.1.2 · Supernintendo Chalmers

Press **F1** for a pixel-art space flight through the changelog and credits. **Space** pauses the reel, **Left/Right** jump between sections, and **Replay** starts over. Turn off motion in `/effects` for a scrollable reader.

![About reel](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.2-windows.1/docs/screenshots/chalmers.png)

### Start here

1. Download `iarsee-0.1.2-Supernintendo-Chalmers.zip` from **Assets**. The Windows x64 executable is unsigned. Compare `Get-FileHash .\iarsee-0.1.2-Supernintendo-Chalmers.zip` with the attached SHA-256 file.
2. Extract the complete ZIP to a new writable folder and run `iarsee.exe`. Keep your earlier folder and data as a backup. Startup is offline in **iarsee Lab**.
3. Try `/start`, then `/demos studio` in **#lounge**. Review the permissions, dock the app and send a line to move the meter. Open `/channel` to practice ban, mode and topic changes. Use **Ctrl+N** when you’re ready to connect.

### New since Genesis

- Saved server profiles, optional Windows Credential Manager logins, workspace restoration and live IRCv3 capability changes.
- Configurable nickname menus, highlights, ignores, taskbar alerts, aliases, timers and local text scripting.
- Ten bundled demos, including Studio, Quiz, Traffic and FAQ. Apps can use tables, forms, progress meters and pixel art, save a small snapshot, and pop out into a separate window.
- Wasm compilation in limited worker processes, Windows jobs, optional AppContainer isolation, signed local package updates and developer reload. Review grants in `/plugin`.
- Automatic public replies require a separate grant. FAQ answers only addressed `!faq` requests in the selected channel, at most once every ten seconds. Stop channel apps together from `/plugin`.

### Preview limits

Native apps start locked. `--isolated-app` requires a compatible executable and Windows file permissions. `--native-app` grants full Windows user access. Read the [trust guide](https://github.com/mojomast/iarsee/blob/v0.1.2-windows.1/plugins/README.md) first. Scripts support bounded local text operations; full `.mrc` execution is future work. Beacon uses a loopback Tailcat relay. Duet is source-only. Public relay and cross-network behavior remain unverified. Never send pairing information over IRC.

[User guide](https://github.com/mojomast/iarsee/blob/v0.1.2-windows.1/GUIDE.md) · [Roadmap](https://github.com/mojomast/iarsee/blob/v0.1.2-windows.1/PLAN.md) · [Genesis](https://github.com/mojomast/iarsee/releases/tag/v0.1.0-preview) · [Report a bug](https://github.com/mojomast/iarsee/issues)
