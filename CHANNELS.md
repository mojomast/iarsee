# Channel manager

In the Windows client, select a joined channel and type `/channel` or `/bans`.
Both commands open the channel manager on **Bans**. The header identifies the
channel, network, and nickname the editor is bound to.

- **Bans:** Enter one mask, such as `*!*@host.example`, and select **Review**
  or press Enter. To take off a ban, use **Remove** beside its exact mask.
  The list shows the setter and local time when the server provides them.
  Use **Refresh** to query the server again. Lists are paged and display up to
  128 masks; the panel indicates when the server returned more.
- **Topic:** Edit the current topic and review the replacement. An empty
  replacement clears it.
- **Modes:** Use the On/Off controls for common channel flags or enter one
  signed channel mode and its parameter, when needed. For example, `+m`
  enables moderation, `+l 40` sets a 40-member limit, and `-l` clears that
  limit. The server's `CHANMODES` and `PREFIX` announcements determine which
  settings and parameters are accepted. Ban masks use the Bans tab.

Every edit shows the exact IRC command for review. Choose **Send command** to
send it or **Back** to return to the editor. A read-only refresh requests the
topic, channel modes, and ban list. The live panel reflects replies and
broadcasts from the server; channel operator permissions are enforced by the
server. If you switch channel, leave, lose the connection, or change nickname,
open the manager again before submitting a change.

## Offline Lab

Type `/demo`, then `/channel` from `#lounge`. The **LAB // LOCAL ONLY** badge
identifies the offline model. Try reviewing and removing a sample mask,
replacing the topic, or toggling a mode, then select **Apply in Lab**. No IRC
connection is opened, and Lab changes are local to the preview.

![The Lab ban list with sample masks and a review field](docs/screenshots/channel.png)

## Related guides

[Getting started](GUIDE.md) · [Layout](LAYOUT.md) ·
[Saved logins](CREDENTIALS.md) · [Automation](AUTOMATION.md) ·
[Signed packages](PACKAGES.md) · [App widgets](WIDGETS.md) ·
[Plugins](plugins/README.md)
