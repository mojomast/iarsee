# Physical LAN acceptance run

This is an operator procedure for [Independence](../PLAN.md). No physical
results are included. Use two people at two separate desktop machines, a
stopwatch and a private test LAN you control. Read the
[room walkthrough](../GUIDE.md#private-lan-rooms) first. Allow time for ten
pairings, an invitation expiry, interruptions and two OS reboots.

Choose one pair from the [platform matrix](platform-qualification.md).
Obtain both users' consent before changing connectivity, saving credentials,
interrupting transfers or rebooting. If permission, equipment or isolation
is unavailable, block the run in the separate manifest. Leave the third
device disconnected. Start a new worksheet for each pair and build.

Record **pass** only for observed behavior, **fail** for a wrong result, and
**skip** for anything unobserved or inconclusive. A later success cannot erase
a failure. Use only these marks and whole seconds on the worksheet. Keep
cards, invitations, endpoints, fingerprints, outbox IDs, text, account names,
paths, screenshots and logs out of the evidence. Compare sensitive details
directly between the two operators.

## 1. Prepare and isolate

- [ ] `two_devices` — designate the physical machines A and B. Use disposable
  OS logins, fresh local test profiles and synthetic content. Obtain permission
  for the protected-storage steps: they write persistent OS vault entries.
  Have a private offline way to transfer cards and codes, such as dedicated
  removable media. Disable clipboard sync and history.
- [ ] `matching_builds` — use the same source revision and feature set with
  the normal desktop and native storage backends. Verify each package against
  its own platform's expected hash; identical packages must match each other.
  Exclude loopback, mock vaults, automation and fault-injection builds.
- [ ] `internet_blocked` — connect only A and B to an isolated switch with
  **no uplink**. Use distinct private IPv4 addresses on one subnet, no gateway
  or DNS, and the approved local firewall policy. Disable other interfaces,
  VPNs, tethering and sharing. Inspect both machines' interface and route
  settings for other paths, including IPv6. Check again after every restart
  and link restoration. Keep both offline from the internet throughout;
  no public connectivity test is needed. Stop if isolation is uncertain.

Compare both system clocks against the same offline time reference before
pairing and after the reboots. Correct any drift while offline. A clock
difference can make a fresh invitation appear invalid or expired.

Use `/rooms` without signing into IRC. Stop on an unexpected peer, disclosure,
unexplained data loss or a grant that survives revocation. Mark affected checks
`fail`, leave unrun checks `skip` and perform cleanup even if the run stops.

## 2. Time ten fresh setups

Use the first ten consecutive attempts. Alternate hosts (A on odd attempts).
Before **each** attempt exit both clients, launch with temporary identities,
open the room chooser and clear any prefilled setup data. Keep the same
transfer method throughout. Exclude process launch, storage setup and the
later negative tests from these timings.

1. **Start** when the first person selects **Create room** or **Join room**.
   Transfer a fresh guest card. The host checks the full guest fingerprint
   against the guest screen. Transfer a new invitation privately. The host's
   waiting screen shows the listening IPv4 address, port and full host
   fingerprint. Compare all three with the guest's invitation preview.
   Check that the address belongs to the host. Include these checks in the
   time. Cancel if the listener is unclear or any detail differs.
2. **Stop** when both screens show the connected chat. Send one distinct
   test message each way. Confirm each appears once and each sender obtains
   a delivery receipt. Choose **Leave room** on one device. Once the other
   shows **Disconnected**, choose **Discard live chat & draft** there.
   Repeat this sequence when a step says to leave and discard. **Hide room** keeps
   the room and prevents a fresh setup.
3. Round elapsed seconds **up** to the next whole second (minimum 1). Enter
   `fail` for a failed attempt, expiration, aborted pairing or failed message
   check, and `skip` for an unmeasured attempt. Never substitute a faster
   retry. The target is **ten successes with median strictly below 60 s**.

| Setup | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Seconds / fail / skip | | | | | | | | | | |

## 3. Verify pairing boundaries separately

- [ ] `destination_and_pins` — both operators verified the intended endpoint
  and complete peer fingerprints before every successful pairing.
- [ ] `mismatch_cancelled` — retain one temporary guest card privately, then
  relaunch that guest with a new temporary identity. Present the prior card
  for host review. Confirm the displayed fingerprint differs from the guest's
  current one. **Cancel** before approval; confirm no session opens. Destroy
  the stale card. This check covers human review only.
- [ ] `invitation_expiry` — create a separate invitation, wait beyond its
  120-second lifetime and verify it cannot open chat. Start afresh.
- [ ] `single_use` — complete a pairing, leave and discard promptly. Without
  restarting either client, have the same guest try the consumed invitation
  again within its original lifetime. No second chat may open. If it already
  expired, this check remains unobserved.
- [ ] `delivery_states` — check both directions. Queued is local, sent is a
  stream submission, and delivered requires the peer client's receipt.
  A receipt makes no claim about a human reading the message.
- [ ] `explicit_leave` — **Leave room** ends sharing and clears the local
  live chat and composer. The person who left has no reconnect action.
  **Hide room** alone keeps the session active.

## 4. Revoke, partition and reconnect

Pair afresh. Keep both clients running for this section.

- [ ] `app_revocation` — in Pixel Board allow only A first; nothing should
  propagate. Allow B too, draw and confirm the same change on both screens.
  Choose **Revoke & clear** on A. After both observe revocation check that
  sharing stops, the old state clears and chat still works. Require fresh
  bilateral consent and a blank board. Repeat with B revoking. Regrant and
  draw once more before cutting the link.
- [ ] `partition` — switch both devices to **Chat**. Send a distinct message
  each way and confirm **Delivered to device** on both senders before the
  cut. Leave an unsent draft on A. Disconnect B's test cable
  without leaving. Start one stopwatch at the cut. Have B try sending one
  new live message if the composer is still available. Record separate
  elapsed seconds to each disconnected screen (`disconnect_a_s`,
  `disconnect_b_s`). Neither may claim delivery of a message that never
  reached its peer. Review any unconfirmed entries; do not manually resend.
  Confirm app state clears and the draft remains. If either client still
  appears connected after 90 s, mark that observation `fail` and stop the
  reconnect trial. The 90 s limit is a lab cutoff.
- [ ] `reconnect` — restore the link and recheck isolation. Confirm there is
  no automatic join. Within ten minutes of the first disconnect notice, swap roles
  and time the first **Host again** or **Join again** selection until both
  chats reopen (`reconnect_s`). Use the same two devices, a new invitation
  and full checks. Each has five attempts; record a failed first attempt
  even if a later retry succeeds. On both devices, open **Previous chat**
  and verify all retained text and receipts are unchanged, including the
  two pre-cut messages and each sender's delivery label. The chat and A's
  draft must be read-only. Choose **Back to current chat** and verify both
  new composers are empty. Send fresh two-way messages and check that no
  old text is replayed.
- [ ] `fresh_grants` — neither side can edit the shared board on reconnect
  until both explicitly approve again. Check for blank state and no delayed
  edits from the previous session. Leave and discard so both devices show
  the room chooser before saving identities.

## 5. Restart both devices and interrupt a protected exchange

Use the [protected outbox](../GUIDE.md#queue-text-for-delivery-after-restart)
for this section. It supports explicit retry of a committed queue entry.
Ordinary live chat cannot provide this evidence.

- [ ] `protected_queue` — **Save identity** on each machine and privately
  retain the verification details for restore. Pair and set up one shared
  outbox. Compare the code's outbox ID and both fingerprints independently
  before either confirmation. Wait for both devices to confirm creation,
  then leave and discard. Select **Open protected outbox** in the chooser on
  each device and queue one distinct message per side. Wait for each pending
  count to reach one. Close both clients.
- [ ] `offline_restarts` — disconnect both cables and reboot both **operating
  systems**. Recheck isolation and both clocks before launching offline.
  Expect no automatic session or grant. Choose **Restore identity** on both
  devices, verify the original fingerprints and open the same outbox on
  each. Check the original pending items and counts. Reconnect only the
  isolated LAN. Recheck
  isolation and compare the destination, both pins and intended outgoing
  text before each exchange. Use a fresh card exchange and invitation.
- [ ] `lost_ack` — note B's baseline incoming count. Choose **Include first
  message** on A and leave B receive-only. Review a fresh exchange. Have
  the second operator interrupt the cable during transfer, around final
  confirmation. Let both attempts settle. Reopen both outboxes offline.
  Count a lost acknowledgement only when **B has durably gained exactly
  one copy and A still has that same original item pending, unconfirmed**.
  B's own queued item must remain pending. These observations establish
  the recovery case; they cannot locate where a receipt was lost.

  The receipt window may be too short to hit by hand. Reattach the cable
  for each trial. If B received nothing and A still has the pending item,
  retry that item. If A already received the acknowledgement,
  use a new distinct trial item and update the baseline. Use fresh reviewed
  exchanges, with at most three cut attempts. If the required state never
  occurs, mark `lost_ack` and `duplicate_suppression` **skip**. If either
  side loses committed text or claims an unearned receipt, mark **fail**.
  An error banner alone proves neither loss nor receipt.

- [ ] `duplicate_suppression` — after observing that state, restore the
  link. Retry A's **existing** first item once with B still receive-only.
  Do not retype it. Expect **Already received this message** on B and an
  acknowledgement on A. Reopen: B's incoming count is unchanged, its reply
  still queued and A's original item gone.
- [ ] `reverse_exchange` — switch host roles. B now includes its reply,
  A receives only. Verify one new incoming item on A and removal of the
  acknowledged reply on B. No ordinary chat, drafts or app state may appear.
- [ ] `cleanup` — review and confirm local outbox deletion on each device.
  Close both clients. Clear clipboard and transfer media, destroy private
  comparison notes and retire the disposable profiles and OS accounts with
  their vault entries. File deletion alone leaves credentials behind.
  Restore normal connectivity only after the trial is over.

## 6. Collect and validate locally

Use Python 3.11+ from the repository root. The collector uses standard input
and output only, prompts on standard error and accepts no file arguments.
It never opens profiles, contacts the network, starts the desktop or reads
the vault. Enter the **19 checks above in order**, ten setup results, then
`disconnect_a_s`, `disconnect_b_s` and `reconnect_s`. Every timing is an
integer from 1 to 3600 seconds, `fail` or `skip`. Use `fail` if the ceiling
is exceeded. Never paste application content into the terminal.

Practice with **synthetic data only**:

```sh
python -I -S -B scripts/test_lan_evidence.py
python -I -S -B scripts/lan_evidence.py collect synthetic | python -I -S -B scripts/lan_evidence.py validate
```

For a practice example enter `pass` for each check, then 10, 20, 30, 40,
50, 60, 70, 80, 90, 100 and finally 25, 24, 46 (one answer per line).
The setup median is 55 s and p90 is 90 s. The synthetic result is always
**INCOMPLETE**. All unit tests use invented inputs, including tests of the
physical result calculation.

Only after an actual operator run, use:

```sh
python -I -S -B scripts/lan_evidence.py collect physical | python -I -S -B scripts/lan_evidence.py validate
```

To retain the record, run the collector alone and keep its single stdout
line locally. `validate` reads that line from stdin through EOF. The input
is one ASCII JSON object (maximum 4096 bytes) with `schema: "iarsee-lan-1"`,
`source: "synthetic"` or `"physical"`, `checks` with exactly the listed
keys, `setups_s` with exactly ten entries, and the three timing fields.
Missing, duplicate and extra keys are rejected. There is no free-text field.

Collection exit 0 means a valid record was emitted. Validation reports
completed, failed and skipped setups, min, median, nearest-rank p90 and max
over measured successes only (null when empty). For ten times the median
averages the sorted fifth and sixth. **PASS** (exit 0) requires an
operator-reported physical run, all checks passed, both disconnects measured
within the 90 s lab cutoff, reconnect measured within 600 s and the ten-setup
target met. **INCOMPLETE** (exit 1) includes misses, skipped work
and practice. Invalid input exits 2. The tool cannot independently verify
isolation, the source declaration or any observation.

Keep the record and summary together under the run ID in the
[evidence manifest](platform-qualification.md#evidence-manifest). Keep that
ID outside the JSON. Never pool attempts across pairs or count loopback,
native vault probes or three-device exercises toward this result.
