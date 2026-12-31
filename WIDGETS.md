# App panel widgets in iarsee 0.1.3

Apps can return compact declarative widgets in their normal panel text. The
host renders them with its own theme and controls. Widgets carry no HTML,
script, arbitrary colors or outbound actions; a click or submission invokes
the app locally. Plain lines and Spark block-character charts still work.
V3 panels accept at most eight visible lines of 256 characters each. Each
widget occupies one line and its directive is capped at 256 UTF-8 bytes.
Malformed or unsupported widget lines display as ordinary text.

Fields are separated by `|`, table cells by `,`, and table rows by `;`.
There is no escaping: do not include the relevant delimiters in fields.
Labels and cells must be nonempty, at most 64 bytes, and contain no control
characters. Commands contain only ASCII letters, digits, `_` and `-`.

* `@progress|LABEL|VALUE|MAX` — integers from zero through MAX; MAX is
  1–1,000,000. The host draws 20 segments.
* `@pixel|WIDTH|HEIGHT|PIXELS` — exactly WIDTH × HEIGHT palette digits,
  in row-major order. Width is 1–24, height 1–12, and the total is at most
  192 pixels. Digits `0`–`5` mean host background, raised, muted,
  secondary, accent, and text colors respectively.
* `@table|HEADER[,HEADER...]|SELECTED|COMMAND,CELL[,CELL...][;...]` —
  one to three columns, one to six rows. SELECTED is zero for none, or a
  one-based row number. Clicking a row invokes the local app with its
  COMMAND; the app owns selection state and must return an updated panel.
* `@form|LABEL|PREFIX|BUTTON` — one form per panel. Submit invokes the
   local app with `PREFIX` followed by a space and the entered text. In v3,
   both a table selection and a form submission arrive as a `command` event.
  The host removes control characters, limits input to 160 characters,
  trims whitespace, and ignores an empty submission. The input is cleared
   on a nonempty submission. Enter and the button both submit.

For example:

```text
@progress|Energy|7|10
@pixel|4|3|033003330330
@table|Scene,State|1|sel1,Neon,Ready;sel2,Orbit,Ready
@form|Local note|note|Save
```

Open `/demos studio` in the Lab to try a v3 Wasm example. Its
`channel.activity` grant animates the energy meter with anonymous event
types. Select a scene or submit a note locally. Studio uses `app.storage`
and returns `@save STATE` on a local interaction. It saves the scene and
submission count, without keeping note text or channel activity. Disable it
and allow it again in the same channel to see a matching snapshot restored
before `open`. **Reset** clears the counters and restores the default scene.
After editing the example, run `/plugin reload` and grant it access again;
changing the component digest makes the old snapshot ineligible for restore.

`@save STATE` and `@reply TEXT` are v3 host directives, separate from widgets.
They are stripped before display. Save is allowed only on `command` or
`action` with `app.storage`. A public automatic reply is allowed only on
`request` with `channel.reply`; a widget cannot trigger it. See the
[plugin guide](plugins/README.md#try-a-channel-app-manifest-v3) for the
permissions, byte limits and reply cooldown.
