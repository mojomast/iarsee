# Saved SASL logins

On Windows, save a TLS server profile first, enter its SASL password, then choose
**Save login** to opt in to Windows Credential Manager. **Load login** explicitly
fills the password for the matching saved profile; selecting a profile never
loads a password automatically. **Forget login** removes that credential and
clears the session password. Saving again for the same identity replaces the
old password.

Credentials are bound to the TLS host, port, nickname, and SASL account (or the
nickname when the account is blank). Changing an identity creates a different
credential; forget the old login before changing the saved account or TLS mode.
Credentials are stored for the current Windows user and persist on this computer,
not in the profile or its exports. Windows account access and Credential Manager
security still apply.

To connect, open **Ctrl+N** or `/profiles`, select and review the saved TLS
profile, explicitly load the login if desired, then choose **Connect**. Saving a
profile or login does not connect. SASL PLAIN is only offered over TLS; turning
off TLS sends IRC traffic unencrypted. Confirming **Remove** on a TLS profile
also deletes the matching Windows login. Other identities are unaffected.

## Related guides

[Getting started](GUIDE.md) · [Layout](LAYOUT.md) ·
[Automation](AUTOMATION.md) · [Channel manager](CHANNELS.md) ·
[Signed packages](PACKAGES.md) · [App widgets](WIDGETS.md) ·
[Plugins](plugins/README.md)
