# Workspace Manager

Choose **Workspace Manager** on the Welcome screen or enter `/workspaces`.
You can try a layout and work with its local apps offline. Start with
**Creative Studio** to try both editors.

## Make and edit a copy

1. Select a preset. The preview lists the panels in order, the suggested
   theme, bundled help, apps awaiting a decision and any permission requests.

   | Preset | Primary | Secondary | Suggested theme |
   | --- | --- | --- | --- |
   | Classic | Chat | Channel list, Member list | Classic |
   | Friends | Chat | Member list, Checklist | Classic |
   | Creative Studio | Chat, Pixel Board | Channel list, Checklist | Studio |
   | Developer | Chat, Checklist | Channel list | Terminal |

2. Choose **Make local copy**. The numbered copy appears under **Local copies**.
   Select its name to return to it after browsing another preset or copy.
   The manager holds up to 16 local copies, including duplicates and imports.
   Set an optional name at the bottom and choose **Save name**. This label
   stays in memory for this launch. Clear it to keep just the numbered identity.
3. In the Creative Studio copy, click **Up** beside Pixel Board to put it
   ahead of Chat. **Up** and **Down** swap neighboring panels, including
   across the boundary between Primary and Secondary.
4. Under **Suggested theme**, choose **Terminal**. The copy's revision
   changes. Your desktop keeps its current theme.

Finish editing before enabling apps. Changing the panel order, suggested
theme, help topics or permission requests advances the copy's revision,
closes its editor and resets **all** its app decisions to **Pending**.
Existing checklist items and board pixels stay in the copy.

## Choose help topics and permission requests

Select a numbered local copy and scroll to **Template options · Suggestions
only**, below the offline editors. Presets and import previews are read-only.

- **Bundled help topics:** Choose **Remove Checklist help** to leave that
  topic out of the template. Choose **Add Checklist help** to include it
  again. You can add help for Chat, Pixel Board and Checklist when their
  panels are in the layout. If an import includes help for an absent panel,
  you can remove it or use **Revert suggestions** to restore the original.
- **Optional requests to edit shared content:** Choose **Add Pixel Board
  request** to include that request in the template. Choose **Remove Pixel
  Board request** to take it out. Each app in the layout has its own control.

Check the preview above before exporting. **Requests grant no permissions.**
They neither enable local apps nor turn on sharing. To use an app after an
edit, choose **Enable locally** and then **Open**.

## Use the offline apps

Under **Local app decisions**, choose **Enable locally** for each app you
want to use. Its **Open** button appears under **Offline**. Only one editor
expands at a time. **Hide Checklist** or **Hide Pixel Board** collapses it.

- **Open Checklist**: Type `Sketch an icon` in **New item** and click
  **Add item**. Use **Mark done**, **Reopen** or **Remove** on a row.
  There are 32 reusable slots. Each label takes one line, up to 64 UTF-8
  bytes. Some characters take several bytes. Click **Add item** before
  changing any suggestion to keep what you typed. Drafts belong
  to one copy and revision.
- **Open Pixel Board**: Choose a swatch and click cells on the 16 × 16
  board. The first swatch erases. Open Checklist again to switch editors.

**Decline** blocks local access to that app. **Reset** returns just that
app to **Pending**. Both hide its controls and keep its existing contents.
Enabling an app locally grants no permission to edit shared content.

## Duplicate a copy or revert changes

Choose **Duplicate** to try a variation. The duplicate starts at revision 1
with a new identity, the current suggestions, empty apps and all decisions
set to **Pending**.
Select the original numbered copy to return to its contents.

Choose **Revert suggestions** to restore the starting layout, theme, help
topics and permission requests together. A duplicate returns to the
suggestions it had at duplication; an imported copy returns to the reviewed
template. Reverting keeps the copy's identity and app contents and resets
its app decisions.

## Exchange a workspace template

Select the preset or copy you want to export. Choose one route:

| Route | Export | Review an incoming template |
| --- | --- | --- |
| Template | **Export template** saves `.iarsee-workspace` for older clients. | **Open file** accepts a template up to 8 KiB. |
| Renaissance package | **Export package** saves `.iarspace`. | **Open file** accepts up to 16 KiB containing one template up to 8 KiB. |
| Clipboard | Choose **Copy JSON to clipboard**. This replaces the clipboard, and clipboard history may retain the text. | Copy the complete template JSON (up to 8 KiB), then choose **Review JSON from clipboard**. |

Both files are unsigned and unencrypted. Keep the suggested extension.
Renaming a file does not convert it. With the panel focused, use Ctrl+O
to open, Ctrl+S to export a template, or Ctrl+Shift+S to export a package
(Command on macOS). Review starts on Decline. Tab changes the selection;
Enter or Space confirms the highlighted action.

Check the panel order, theme, help topics and permission requests. Choose
**Decline import** to keep your selection or **Apply as local copy** to
create a separate workspace. Review each app again in the new copy.

The template carries suggestions and optional permission **requests**.
It excludes grants, decisions, workspace identity, revision, personal
settings, window positions, checklist items, board pixels, drafts and
conversations. Exporting a template cannot back up your app contents.

## Draw a separate sprite

Enter `/pixels` to open **Sprite Editor**. It has its own 16 × 16 canvas,
preview and palette. Click a swatch and then a cell, or use these keys
with the editor focused. Press them without modifier keys.

| Key | Action |
| --- | --- |
| Arrow keys | Move the outlined cursor. |
| Space or Enter | Paint or erase the current cell. |
| `1`–`9`, `A`–`F` | Select a color. |
| `0` | Select **Erase**. Click **Brush** to return to the previous color. |
| `Z` / `R` | Undo / redo. The editor keeps up to 64 changes. |
| `X`, then `Y` or `N` | Request **Clear…**, then confirm or cancel. Undo can restore a cleared drawing. |

Export a `.iarsee-sprite` file to keep the drawing before closing the
window. Open that file in Sprite Editor to work on it again. This file
carries the sprite pixels. The workspace Pixel Board stays separate.

## Use a bundled starting view in LAN Rooms

During a fresh **Create room** or **Join room** setup, select a preset and
choose **Copy selected template**. To review that JSON in another setup,
choose **Review preset from clipboard**, then **Keep current view** or
**Use for this setup**.

This setup clipboard shortcut accepts only a complete, unchanged bundled
template. A preset determines the starting
view: Classic and Friends start in Chat, Creative Studio on Pixel Board
and Developer on Checklist. No local app data or permissions transfer.
Each room app still needs approval from both participants.

## Use and share a custom room layout

1. Select a [custom Creative Studio copy](screenshots/independence-workspace-copy.png)
   in `/workspaces`. Move Pixel Board ahead of Chat. Close the panel.
2. In fresh `/rooms` setup choose **Use Workspace Manager layout**. In a
   connected room choose **Workspace**. Inspect the selected suggestions
   and choose **Apply tab layout**. The first supported primary panel opens.
   All three room tabs remain accessible. **Restore previous layout** undoes
   one change. Theme, help and widget suggestions stay in the manager.
3. With a peer using the same build, choose **Share these suggestions**.
   This sends the displayed Manager selection, which can differ from the
   room layout. Only the first incoming offer waits for review.
4. On the other device choose **Workspace · Review**. Decline or choose
   **Review in Workspace Manager** and **Apply as local copy**. Customize
   the independent copy, choose **Return to room · Review layout…** and
   apply or share it separately. Reapplying an identical selection leaves
   the previous layout available for restoration.

Sharing cannot grant access or start apps. Changing the tab order leaves
current room approvals intact. A new pairing starts without grants. A
template carries no local name, positions, live values or Studio project.
