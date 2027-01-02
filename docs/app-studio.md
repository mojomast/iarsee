# App Studio

Choose **Welcome → App Studio**, enter `/appstudio`, or search the command
palette for **App Studio**. Build and test text, counters and polls offline.
Studio runs no project code, sends no IRC messages and has no live deployment.

## Make a poll

1. Choose **New from bundled poll**. Review the source, author and license.
   These are unverified claims. Check the terms independently before accepting
   them for reuse, then choose **Create draft**.
2. Set **Title & accent** to `Book club` and `#336699`. Use **Edit label** on
   the poll for `Which day?` and **Choices** for `Friday` and `Saturday`.
   Choose **Apply** after each edit. Try a counter **Step** of `2`.
3. Choose **Run**. Vote as Alice for Friday and Bob for Saturday. Change
   Alice's vote to Saturday: each actor has one vote per poll. **Increment**
   adds the step. **Restart** clears votes and counters. Each run allows
   100 actions.

Projects allow 1–12 controls. Titles, labels and individual choices allow
160 UTF-8 bytes each. Use 2–8 distinct choices (blank rows are skipped) and
steps of 1–100. **Undo** and **Redo** cover up to 32 draft changes.

## Edit source JSON

On an editable draft, choose **Edit source JSON**. Change content or reorder
controls. **Replace all** matches exact text throughout the draft. Keep all
control IDs, project identity, version, revision, parent and attribution
unchanged. **Apply all edits** validates the complete document and records
changes as one undoable edit. If the project changed since you opened the JSON,
cancel and reopen the source. JSON must fit 32 KiB, including in exported form.

## Try offline simulation

Under **Offline simulation**, choose **Start**. Ada, Ben and Cy begin connected
with no permissions. Select Ada, enable **Vote**, turn on **Delay** and
**Duplicate**, then vote and choose **Flush**. Look for one applied vote and
one suppressed duplicate in the diagnostics.

Changing permissions or disconnecting discards that actor's queued deliveries.
Rejoining starts without grants. The lab allows 100 accepted events per run
(including later cancellations) and 32 queued copies. **Stop** clears the run.
All actors and permissions are synthetic.

## Keep or share a project

- **Save** names or updates a memory-only snapshot. **Save As** creates another
  named snapshot (16 maximum). **Inspect / Export** shows the source and,
  when a snapshot is selected, changes since that save.
- **Before quitting**, export a `.iarsee-app` file to keep a copy. Files are
  **unencrypted**. **Export JSON to clipboard** copies all labels and attribution
  as plain text. Clipboard history or sync may retain copies. Keep sensitive
  data out. Exports omit votes, counter values and simulation permissions.
- Open a `.iarsee-app` file, choose **Import clipboard JSON**, or go to
  **Snapshots → Review snapshot**. Review each claim, then choose
  **Open read-only**. Opening replaces the current draft; save changes first.

**Duplicate / Remix** creates a new identity after a fresh review of every
source. All contributions must claim `CC0-1.0`. Your new contribution starts
as `Unspecified`, so even your own exported copy cannot be remixed by default.
Choose **Review CC0 offer** only if you own the rights and intend to dedicate
your contribution to the public domain. Undo cannot retract copies already
shared. Earlier claims remain unchanged.
