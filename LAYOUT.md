# Remembering the workspace layout

Layout restoration is off by default. Turn **Restore workspace** on in Settings, or enter `/layout` to toggle it. Toggling it off removes the saved layout and leaves the current panes in place.

The layout remembers the active and secondary panes, pane order, split width, and the floating panel's size and position. It also remembers the normal Windows window size and position. A window saved on a disconnected monitor opens centered on the primary monitor, sized to fit. A floating panel that no longer fits is moved and resized to stay within the conversation area.

Startup remains offline. Lab panes can restore immediately. For a live channel, connect to the same server address, port, and TLS mode and rejoin the channel yourself. The saved selection becomes eligible after the server confirms the join. A saved Status pane only needs the connection to finish registering. While waiting for live panes, the workspace can display temporary panes; if you close the app before reconnecting and rejoining, the pending layout is kept for next time. You can replace a pending layout by toggling the setting off and back on.

`data/workspace-layout.json` is a local file. It can include selected server addresses, ports, TLS flags, and channel names. It contains no private-message targets, account names, passwords, channel keys, commands, chat transcripts, or drafts. A private-message pane falls back to an available pane. Custom Lab channels can only restore if they already exist. Maximized or fullscreen state and scroll positions are not saved.

Layout restoration is separate from an app panel's **Dock** and **Pop out**
controls. Use those controls in an app to display it beside chat or in a
separate window; they do not grant additional channel access.

## Related guides

[Getting started](GUIDE.md) · [Saved logins](CREDENTIALS.md) ·
[Automation](AUTOMATION.md) · [Channel manager](CHANNELS.md) ·
[Signed packages](PACKAGES.md) · [App widgets](WIDGETS.md) ·
[Plugins](plugins/README.md)
