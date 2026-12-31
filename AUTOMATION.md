# Everyday automation

Automation commands are typed locally. Incoming IRC content does not invoke
these commands, timers, aliases, or local scripts. Separately, a plugin with an
explicit `channel.reply` grant can send a rate-limited response to a matching
channel request; see the FAQ example in the [main guide](GUIDE.md#aliases-and-apps).

- `/highlight add <text>`, `/highlight remove <text>`, `/highlight list`:
  case-insensitive substring highlights.
- `/ignore add <nick-pattern>`, `/ignore remove <nick-pattern>`, `/ignore list`:
  ASCII case-insensitive nickname patterns with `*` and `?`. Only PRIVMSG and
  NOTICE are filtered; protocol and membership events are never filtered.
- `/notify on|off`: enable or disable Windows taskbar flashing for new highlights.
- `/popup on|off message|mention|copy|whois|kick|voice|op`: choose existing
  nickname menu entries. Moderation entries prepare a draft for review.
- `/timer add <seconds> <plain message>`: schedule one channel message in the
  current joined channel. Delays are 1–86400 seconds; at most 64 timers exist,
  and at most one fires per two seconds. `/timer cancel <id>` cancels a timer;
  `/timer list` shows the count. Timers are memory-only and are cancelled on
  disconnect or leaving the channel. They cannot execute slash commands.
- `/script lower|unique|sort|channel Tea Coffee tea` prints `#lounge: coffee tea`
  in `#lounge`. Chain up to eight operations with `|` and no spaces. `upper`,
  `lower`, `length`, `words`, `sort`, `unique`, `reverse` and `channel` change
  text locally. `sort`, `unique` and `reverse` operate on words. Input is
  limited to 300 bytes and intermediate results to 1,024 bytes. Output is
  always a local notice. Save a reusable script as an alias, for example
  `/alias lineup /script lower|unique|sort $*`, then `/lineup Ada fern Ada`.
- `/alias name command` and `/unalias name`: existing aliases support `$1`,
  `$2`, etc., `$1-` for remaining arguments, `$*` for all arguments, `$chan`,
  `$me`, and `$$` for a literal dollar. Expansion is depth-limited.

Rules, menu options, and the notification switch are stored as preferences;
timer messages are not persisted. Do not put passwords or secrets into rules,
aliases, scripts, timers, or IRC messages.

Nickname menu changes take effect the next time a menu opens.

## Related guides

[Getting started](GUIDE.md) · [Layout](LAYOUT.md) ·
[Saved logins](CREDENTIALS.md) · [Channel manager](CHANNELS.md) ·
[Signed packages](PACKAGES.md) · [App widgets](WIDGETS.md) ·
[Plugins](plugins/README.md)
