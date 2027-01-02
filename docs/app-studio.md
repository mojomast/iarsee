# App Studio

Choose **Welcome → App Studio**, enter `/appstudio`, or search the command
palette for **App Studio**. Build and test text, counters and polls offline.
Studio runs no project code and sends no IRC messages. On matching Independence
builds you can also share a definition inside a verified two-device LAN room.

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

## Arrange controls

On an editable draft, choose **Controls** beside **Duplicate / Remix**. If you
opened a read-only project, complete the remix review first.

1. Choose **Add text**, **Add counter** or **Add poll** to append a control.
   Each gets an unused ID. Counters start with a step of 1, and polls start
   with **Yes** and **No**. At 12 controls, remove one before adding another.
2. Use **Up** or **Down** to move a control one position. To delete one,
   choose **Remove…**, check its ID and label, then **Confirm removal** or
   **Cancel**. The last control must stay.
3. Changes take effect immediately. Use **Undo** or **Redo** here to step
   through the draft’s full edit history. Choose **Back** to edit labels,
   steps and choices on the canvas.

Changing the layout clears both simulations, including queued actions. Undo
restores the layout only. Opening Controls or canceling a removal keeps the
runs intact. Apply any pending JSON edits before changing the layout; an
older source buffer cannot overwrite a changed draft.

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

## Run a project together

1. Save the [poll you tried locally](screenshots/independence-studio-votes.png).
   If you want to allow remixing, read **Review CC0 offer** and only agree
   if you have the rights and intend to offer your contribution under CC0.
   Leave the project on the canvas. Pair through [LAN Rooms](../GUIDE.md#private-lan-rooms).
2. Choose **Live Studio** in the room. From an open Studio canvas you can
   also choose **Review in live room…**. Check every label and attribution
   before you choose **I’m authorized to share · Send offer**. The other
   device receives a copy even if it declines. Preview votes stay local.
3. On the other device open **Studio · Review offer**. Inspect the project,
   SHA-256 digest, attribution and shared-control access. Choose **Decline**
   or **Approve sharing**. Approval applies only to this room and instance.
4. Try voting from both devices and changing one vote. Increment a counter.
   Each device has 50 edits. Choose **Review local copy** or **Review remix**
   to take a definition into Studio. Save any existing draft before replacing
   it. Remix requires a separate licensing review. Stop the original session
   and send a new offer to share the changed version.

One project fits per room. A compact definition can use 2,031 bytes plus
17 bytes of offer metadata. Larger projects remain usable offline. Editing
a draft leaves the live definition unchanged. **Stop sharing** invalidates
queued controls; writes already in progress and copies cannot be recalled.
Leaving or closing the client ends live state. After a connection loss,
keep both clients open and [reconnect](../GUIDE.md#reconnect-after-an-interruption).
If both devices retained the same instance, open **Live Studio** on each,
review the definition and choose **Renew sharing**. After both approve,
each person chooses **Sync my earlier edits**. This sends their own history,
including superseded votes and edits that may have missed confirmation.
Controls return after both histories validate. Another interruption requires
fresh approvals. Discard recovery to start over with a new offer.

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
