## iarsee 0.1.0 preview · Genesis

The first Windows x64 preview pairs a two-pane IRC workspace with pixel typography and a small app platform. It opens in **iarsee Lab** with fictional conversations. No account, server or installed fonts are needed to try it.

### Start here

1. Download `iarsee-0.1.0-preview-Genesis.zip` from **Assets**. The GitHub source archives do not include executables.
2. Extract the whole folder to a writable location and open `iarsee.exe`. This preview is unsigned. Compare `Get-FileHash .\iarsee-0.1.0-preview-Genesis.zip` with the attached SHA-256 file.
3. Try `/split`, `/float`, `/effects`, **Ctrl+K** and **F1**. Open `/demos pulse` in **#lounge** for a Wasm app that counts new messages. Use **Ctrl+N** when you’re ready to connect.

### Included

- TLS, optional SASL PLAIN over TLS, reconnect, aliases, channel and private chat, and optional local channel history.
- Five theme packs, two original fonts, selectable pixel effects and the animated Genesis skyline.
- Three Wasm examples: Pulse, Quick tally and Message counter.
- Three locked native Rust examples: Poll, Spark and Beacon. Native programs run with your Windows account’s privileges. Read the [setup and trust guide](https://github.com/mojomast/iarsee/blob/v0.1.0-preview/plugins/README.md) before granting access.

### Preview limits

The second pane floats inside the main window. Full `.mrc` support and built-in peer pairing are planned. Beacon is a local Tailcat round trip. Duet is a separate, source-only experiment for trusted contacts. Public relay and cross-network behavior remain unverified. Never send pairing information over IRC.

[User guide](https://github.com/mojomast/iarsee/blob/v0.1.0-preview/GUIDE.md) · [Roadmap](https://github.com/mojomast/iarsee/blob/v0.1.0-preview/PLAN.md) · [Report a bug](https://github.com/mojomast/iarsee/issues)
