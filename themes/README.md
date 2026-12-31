# Theme packs

In a Windows portable folder, place a JSON file in `./themes`. On Linux use
`${XDG_CONFIG_HOME:-$HOME/.config}/iarsee/themes`; on macOS use
`~/Library/Application Support/iarsee/themes`.
Themes are selected by their declared `name`, not their filename. The embedded
themes are Ritz (the default), Vermont, Orbit, Ember, Aurora, Graphite, and Paper. A local theme replaces an
embedded theme with the same name; local names must be unique, ignoring case.

For example, save this as `themes/my-orbit.json`:

```json
{
  "version": 1,
  "name": "My Orbit",
  "extends": "Orbit",
  "colors": {
    "highlight": "#ffb86c"
  },
  "accent": "$highlight",
  "nicks": ["$accent", "$secondary", "#87c9ed"],
  "radius": 6
}
```

Use `/theme My Orbit` to select it; `/theme` opens the palette picker. iarsee
watches the themes folder when it exists at startup. Saving a JSON file reloads
the current theme; an invalid edit leaves the last working palette in place.
Use `/reload` to refresh manually if the folder cannot be watched.

## Fields

Every pack must be a JSON object with `version` set to `1` and a nonempty
string `name`. `extends` is an optional nonempty parent theme name, matched
case-insensitively. All fields below must be present after inheritance unless
marked optional.

| Key | Value |
| --- | --- |
| `bg`, `surface`, `raised`, `border` | Background, surface, raised surface, and border colors |
| `text`, `muted` | Text and muted text colors |
| `accent`, `secondary`, `danger`, `warning` | Accent, secondary, danger, and warning colors |
| `colors` | Optional object mapping token names to color strings |
| `nicks` | Array of 1–256 nickname colors |
| `font_size` | Chat font in logical pixels, 8–48. Compact layout uses one pixel less, minimum 9. |
| `radius` | Number from 0 to 32, inclusive |
| `motion_ms` | Integer from 0 to 10000, inclusive. Zero also freezes animated artwork. |
| `artwork` | Optional: `classic` (the fallback for older packs), `ritz`, or `vermont` for channel artwork |
| `vermont_season` | Optional: `auto` (local calendar), `spring`, `summer`, `autumn`, or `winter`. Applies to Vermont artwork only. |

Colors are `#RRGGBB` strings or `$token` references. References can name an
entry in `colors` or one of the ten color fields; token names are
case-sensitive, and `colors` entries take precedence over field names.
References resolve after inheritance, so a child can change a value referenced
by its parent. `colors` objects merge by token name; other fields, including
`nicks`, replace the inherited value.

Vermont draws a covered bridge in `#lounge`, the Burlington waterfront in
`#design`, a granite quarry in `#rust`, Lake Willoughby in `#listening`, and an
aerial tram in `#hardware`. The scenery changes with the seasons. The Artwork
appearance toggle hides the scene; the Motion toggle and system reduced-motion
setting leave a still view.

Ritz draws a pixel-art theater and skyline. Its sky follows local time and its
seasonal particles follow the local calendar; these are decorative, not live
weather data. Motion off freezes the scene. Select Vermont explicitly to retain
its scenery, or use `classic` for the original channel art. Fonts remain
controlled by the existing appearance settings, independently of theme packs.

## Local nickname portraits

`/avatars` opens a 12×12 pixel editor. Enter a nickname and choose **Load nick**,
select a color (× erases), and click pixels. **Apply** previews the design in
this session; **Save locally** explicitly saves all applied designs, including
removals. **Use default** removes the selected override, restoring the original
generated portrait. Clear only changes the draft until Apply is selected.

Portraits are stored separately from theme packs in `nick-avatars.json` in
iarsee's user data directory. They are local decorations and are never sent to
IRC. Matching is ASCII case-insensitive by nickname, across networks: a nick
can be reused or impersonated, so a portrait is not proof of identity. The
existing appearance controls still decide whether portraits are shown.

## Validation and limitations

Unknown top-level fields, invalid JSON, missing required resolved fields,
invalid colors or numbers, unknown references, and inheritance or reference
cycles are errors. Even unused color tokens are validated. Inheritance and
reference chains are limited to 64 levels. A parent must exist, and a local
theme that replaces an embedded name cannot extend that same name.

Only files directly in a theme directory with a `.json` extension are loaded. A
malformed or duplicate local pack can prevent theme loading; the name list
falls back to embedded themes if the local directory cannot be read or parsed.
Packs are data only: they cannot define arbitrary UI properties, fonts, images,
or executable code.
