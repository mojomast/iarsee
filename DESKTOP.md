# Desktop theme editor

Press **F9** or enter `/desktop` to preview individual theme colors as `#RRGGBB`.
Select a field and type a complete color; valid changes appear immediately.
The nickname control edits the first color in the theme's nickname palette;
it does not change your IRC nickname or avatar. Reset returns to the current
theme pack without changing the saved override until you select Save.

Save writes a single user-owned `desktop-theme.json` in the application data
directory. It stores overrides for one named theme and replaces the previously
saved desktop override. Bundled theme files are never changed. A saved override
is applied only when its named base theme is active. Errors are shown in the
editor. A preview that has not been saved is temporary.

## Unread widget

![The unread widget moved next to the Lab messages](docs/screenshots/ritz-widget.png)

Select **Show unread widget** to opt in. It counts unread messages across
visible workspace buffers (including the lab); hidden buffers are excluded.
Drag the header to move it; the widget stays within the current window, even
after resizing. The widget itself covers its rectangle, but there is no
full-window input layer. Select **Hide unread widget** to remove it. Visibility
and position are saved separately in `desktop-widgets.json` in the application
data directory, on toggle and after a drag. Save errors appear in the alert and
editor.

## Pixel portraits

![Portrait drawing grid and color palette](docs/screenshots/ritz-avatars.png)

Choose **Pixel portraits** or type `/avatars`. Enter a nickname and choose
**Load nick**. Select a color and paint the grid. **×** erases a pixel.
**Apply** updates the current session. **Save locally** keeps all applied
designs for the next launch. **Use default** removes the custom design;
save again to keep that change.

Portraits match nicknames across networks and are visible only on this
computer. Anyone can use the same nickname; a portrait cannot verify identity.

## Switching themes

`/reload` keeps color previews for the current theme. Switching to a
different base discards unsaved changes. Save first to keep them.
See [theme packs](themes/README.md) for inheritance, palette files
and the seasonal scenes.
