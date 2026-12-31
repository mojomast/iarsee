# IRC power tools

## Channel browser and WHOIS

- `/list` asks the selected network for its public channel list. Filter by
  channel name or topic, page through the results, and choose **Join**. The
  browser keeps up to 1,024 channels and indicates when results were capped.
  **Join by name** is available for unlisted or keyed channels.
- `/whois` opens a nickname field. `/whois Fern` and the **WHOIS** action in
  the nickname menu look up a specific nickname. Cards show the details the
  server returns, such as user and host, account, channels, and idle time.
  The selected IRC network receives each lookup; filtering a list is local.
- Keep the dialog open while replies arrive. An unfinished request is held
  until its end reply or a disconnect, so late replies cannot populate a new
  request for the same channel list or nickname. Closing the dialog clears
  its results; channel lists and WHOIS cards are not saved to disk.

## Channel manager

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
- **Members:** Enter `kick nick` (optionally followed by a reason), `op nick`,
  `deop nick`, `voice nick`, or `devoice nick`. The member must be in the
  current roster. Nickname and supported mode are checked again before sending.

Every edit shows the exact IRC command for review. Choose **Send command** to
send it or **Back** to return to the editor. A read-only refresh requests the
topic, channel modes, and ban list. The live panel reflects replies and
broadcasts from the server; channel operator permissions are enforced by the
server. If the server denies a command because you lack operator privileges,
aren't in the channel, or can't send there, the error appears in both the
open channel and Status. If you switch channel, leave, lose the connection,
or change nickname, open the manager again before submitting a change.

## Offline Lab

Type `/demo`, then `/channel` from `#lounge`. The **LAB // LOCAL ONLY** badge
identifies the offline model. Try reviewing and removing a sample mask,
replacing the topic, or toggling a mode, then select **Apply in Lab**. No IRC
connection is opened, and Lab changes are local to the preview.

Also try `/list` and filter for `rust`, or run `/whois fern`. Open
`#lounge` → `/channel` → **Members** and review `voice ada` to test a member
change.

![The Lab ban list with sample masks and a review field](docs/screenshots/channel.png)

## Bouncers and reconnecting

Connect manually to your server or bouncer as usual. The client negotiates
IRCv3 batch and timestamp support when offered and gives the bouncer a brief
chance to restore channels before sending its own paced joins. It retries
configured channels and confirmed manual joins without storing channel keys;
parting or being kicked removes the channel from this session's retry list.

Recognized chat history and ZNC playback batches render chat with supplied
timestamps when available. Replay does not trigger highlights, unread counts,
automation, or changes to channel membership, nicknames, topics, or modes.
Unknown or incomplete batches cannot be mistaken for live activity.

## Related guides

[Getting started](GUIDE.md) · [Layout](LAYOUT.md) ·
[Saved logins](CREDENTIALS.md) · [Automation](AUTOMATION.md) ·
[Signed packages](PACKAGES.md) · [App widgets](WIDGETS.md) ·
[Plugins](plugins/README.md)
