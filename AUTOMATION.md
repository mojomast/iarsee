# Everyday automation

Automation commands are typed locally. Incoming IRC content never invokes
commands, timers, aliases, or arbitrary script text. Explicitly registered
local handlers can react to eligible channel chat as described below. Separately, a plugin with an
explicit `channel.reply` grant can send a rate-limited response to a matching
channel request; see the FAQ example in the [main guide](GUIDE.md#aliases-scripts-and-apps).

- `/highlight add <text>`, `/highlight remove <text>`, `/highlight list`:
  case-insensitive substring highlights.
- `/ignore add <nick-pattern>`, `/ignore remove <nick-pattern>`, `/ignore list`:
  ASCII case-insensitive nickname patterns with `*` and `?`. Only PRIVMSG and
  NOTICE are filtered; protocol and membership events are never filtered.
- `/notify on|off`: toggle Windows taskbar flashing or generic desktop
  notifications on Linux and macOS for new highlights.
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

## Local scripting

### Ritz Script Studio

Open Script Studio from the application tools. The multi-line editor accepts
paste and normal editing; its colored, numbered preview identifies supported
commands and comments. Reset compiles the entire document, Step executes one
line, and Dry run executes the remaining lines. The trace shows each line and
its local result, including errors and skipped conditions. Editing invalidates
the current debugger. Reset starts over with empty, isolated counters; Studio
does not alter live handlers, routines, or counters and does not send messages.
The editor contents and debugger are session-only.

Studio accepts at most 8,192 bytes and 64 executable lines. Blank lines and
lines beginning with `;` are ignored. Use one action per line, optionally with
a leading `/`. Supported mIRC-inspired primitives are `set %n <integer>`,
`unset %n`, `inc %n`, `dec %n`, `echo <text>` (an alias of local `notice`),
and `if %n >= 3 then <primitive>`. Conditions support the comparisons listed
below, and cannot nest. `%n` expands only in local notices; `%%` is a literal
percent. This is a deliberately small compatibility subset, not a mIRC
interpreter: arbitrary commands, network access, scripting events and incoming
chat evaluation are not supported. Errors stop a dry run.

`/script help` summarizes the session-only scripting commands. Examples:

```
/script set %warnings 0
/script routine count inc %warnings; if %warnings >= 3 then notice Warning count: %warnings
/script run count
/script get %warnings
/script on watch contains urgent => run count
/script test urgent
/script off watch
/script list
```

Counters are signed 64-bit integers; undefined counters start at zero. Names use
letters, digits and underscores, are case-insensitive, and are at most 32
characters. A routine has up to eight semicolon-separated steps: `inc %name`,
`dec %name`, `set %name <integer>`, `unset %name`, `notice <text>` (or `echo`),
or `if %name >= 3 then <action>`, where the conditional action is one of those
primitive actions. Comparisons are `==`, `!=`, `<`, `<=`, `>`, and `>=`;
use spaces around the comparison and `then`. Steps execute in order. Notices
expand `%name` to the current counter value (zero when undefined); use `%%` for
a literal percent. Notice text is limited to 300 bytes before expansion and
1,024 bytes after expansion. Semicolons separate routine steps and cannot be
used literally within a routine notice.

A handler tests whether live channel chat contains one word, case-insensitively,
and performs one primitive action, `if`, or `run <routine>` action. Define the
routine before registering its handler; later redefinitions take effect for
that handler. Routines cannot call routines, so recursion is impossible. There
are at most 64 handlers, variables, and routines of each kind, and at most 64
steps execute per event, in registration order. When the remaining budget cannot
fit a handler's whole routine, that handler and later handlers are skipped.
Counter overflow or another action error stops the current routine; earlier
counter changes are not rolled back and its buffered output is discarded.
Notices appear only in the local timeline. Incoming message text is data, never
interpolated or evaluated, and scripting actions cannot send IRC traffic.

In a Lab channel, `/script on` registers handlers just as it does in a joined
online channel. `/script test <synthetic message>` exercises those same
channel-scoped handlers locally, updates counters, and displays their output;
it does not send or echo a chat message. Tests are available only in Lab, accept
up to 300 bytes, and do not simulate nicknames or ignore rules. Normal handlers
require a joined online channel, are scoped to that connection and channel, and
are removed when it is closed, parted, or disconnected. Ignored messages,
private messages, historical/batched messages, and self echoes do not trigger
handlers. All scripting state is memory-only and disappears on restart.

Rules, menu options, and the notification switch are stored as preferences;
timer messages are not persisted. Do not put passwords or secrets into rules,
aliases, scripts, timers, or IRC messages.

Nickname menu changes take effect the next time a menu opens.

## Related guides

[Getting started](GUIDE.md) · [Layout](LAYOUT.md) ·
[Saved logins](CREDENTIALS.md) · [Channel manager](CHANNELS.md) ·
[Signed packages](PACKAGES.md) · [App widgets](WIDGETS.md) ·
[Plugins](plugins/README.md)
