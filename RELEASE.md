## iarsee 0.1.3 · Vermont — Windows x64 preview

Press **F1** for Vermont’s animated changelog and credits. **Space** pauses the reel, **Left/Right** jump between sections, and **Replay** starts over. Turn off motion in `/effects` for a scrollable reader.

![Vermont release reel](https://raw.githubusercontent.com/mojomast/iarsee/v0.1.3-windows.1/docs/screenshots/vermont.png)

### Start here

1. Download `iarsee-0.1.3-Vermont-Windows-x64.zip` from **Assets**. The Windows x64 executable is unsigned. Compare `Get-FileHash .\iarsee-0.1.3-Vermont-Windows-x64.zip` with the attached SHA-256 file.
2. Extract the complete ZIP to a new writable folder and run `iarsee.exe`. Keep your earlier folder and data as a backup. Startup is offline in **iarsee Lab**.
3. Try `/start` and `/detach` in **#lounge**. Use **Ctrl+N** when you’re ready to connect. Logging and plugins start disabled.

### New since Supernintendo Chalmers

- **Signed plugin browser.** Review local packages in `/catalog`. Try Maple, a separately installable tea-or-cider vote. Install and update expire grants. Approve access separately with `/demos maple`.
- **Local scripting.** Define counters, conditions and channel routines. Use `/script help` and test events in the Lab.
- **Independent chat windows.** Move a channel or private conversation to another monitor with `/detach`. Each window has its own composer and scroll position.
- **Trusted contacts.** Use `/peers` for temporary encrypted Tailcat chat and consent-based file transfers up to 16 MiB.
- **Vermont artwork.** Five new channel scenes change with the seasons. Use `/theme Vermont` if your profile has another palette saved.

### Preview limits

Contacts is experimental. Verify keys over a separate secure channel and keep invitations out of IRC. The relay sees IP addresses. Private-relay tests cover pairing, messaging, consent and overwrite prevention. Public-relay and cross-network use still need two-device testing. [Read the limits](https://github.com/mojomast/iarsee/blob/v0.1.3-windows.1/PEERS.md).

Native apps start locked. `--isolated-app` requires a compatible executable and Windows file permissions. `--native-app` grants full user access. The browser uses local folders only. Scripts do not run arbitrary `.mrc` files.

This preview contains Windows binaries. [Linux and macOS](https://github.com/mojomast/iarsee/blob/v0.1.3-windows.1/PORTING.md) have separate native packaging and verification steps.

[User guide](https://github.com/mojomast/iarsee/blob/v0.1.3-windows.1/GUIDE.md) · [Plugin permissions](https://github.com/mojomast/iarsee/blob/v0.1.3-windows.1/plugins/README.md) · [0.1.2](https://github.com/mojomast/iarsee/releases/tag/v0.1.2-windows.1) · [Genesis](https://github.com/mojomast/iarsee/releases/tag/v0.1.0-preview) · [Report a bug](https://github.com/mojomast/iarsee/issues)
