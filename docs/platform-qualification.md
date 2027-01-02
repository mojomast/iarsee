# Independence platform qualification

Operator plan only. A result applies to the recorded build, devices and
scenario. Keep distribution on hold while required evidence is missing.

## Operator matrix

Obtain explicit consent from each user and the lab owner for the planned
changes, persistent credentials, interruptions, reboots and cleanup. Use
disposable OS users with empty vaults, fresh profiles and synthetic content.
Stop if consent is withdrawn. Never use a personal login as a fallback.

| Run | Physical devices | What to observe |
| --- | --- | --- |
| A | Windows | Credential Manager; caption controls, keyboard focus and mixed-DPI window placement. |
| B | [Linux](../LINUX.md) | Secret Service on a local D-Bus session with a persistent collection; record X11 and Wayland separately. |
| C | [macOS](../MACOS.md) | Default Keychain prompts, menus and Dock reopen; distinguish Intel and Apple silicon. |
| AB, AC, BC | Windows–Linux, Windows–Mac, Linux–Mac | Run the [physical LAN worksheet](physical-lan.md) separately on each pair. Map the first device to worksheet A, the second to B. Alternate hosts. |
| ABC | Three independent machines and users | Reserve for the creator-offline test below. Desktop rooms at `a28df84` support two devices. |

On each native desktop, start the extracted candidate offline in Lab. Check
keyboard navigation, scaling and the screen reader. Use the native file
picker to cancel, then export and review a [creator file](../GUIDE.md#local-creator-tools-in-independence)
on a fresh profile. Check that import grants nothing. With storage consent,
check denial without plaintext fallback, manual restore after reboot and
reviewed clearing. Record the [optional vault probe](outbox-verification.md)
separately from interactive observations.

For physical runs use a private switch with no uplink. Connect only the
listed devices. Follow [isolation and clock checks](physical-lan.md#1-prepare-and-isolate)
on every machine before starting and after every reboot or link change.
Keep IRC, public services and other network paths off throughout.

## C11–C15 follow-up

These are future acceptance checks. Require the relevant integrated feature
and an approved procedure before attempting each one. Keep headless group
and mailbox experiments separate from desktop results.

| Scenario | Evidence to seek |
| --- | --- |
| Live Studio | Decline a poll, then review the same version on both devices. Require both approvals before voting, matching tallies, and no late edits after revocation or automatic grants on reconnect. |
| Workspace handoff | Transfer an approved sprite and a remixed poll. Import the template on a clean device; check for a fresh workspace with no private contents, positions or inherited permissions. |
| Group recovery (ABC) | Alice creates on A. Take Bob (B) offline while Alice and Charlie (C) chat and edit. Bob returns and catches up. Exit Alice completely; Bob and Charlie continue. Restore Alice with current authorization. Compare ordered chat, membership and app state on all three. |
| Mailbox | In a separate approved offline lab, keep sender and recipient online at different times. Distinguish service acceptance from recipient commit. After a lost receipt, retry the original item and check for one durable copy. |
| Delivery recovery | Interrupt a reviewed transfer, restart and inspect both sides. Keep uncertain sends unconfirmed; check explicit retry, duplicate suppression and receive-only behavior. |

## Evidence manifest

Keep a private local index, one entry per run. This is a manual checklist
outside the `iarsee-lan-1` schema.

1. **Identify** the run by a neutral ID, UTC date, scenario, full commit,
   package SHA-256 per target, role letters, OS version, architecture, display
   session/scale and storage backend. Label synthetic, loopback, process,
   VM, hosted CI, native desktop and physical LAN evidence separately.
2. **Record prerequisites** as yes/no: consent, disposable users, build
   verified and isolation checked. List service roles used or `none`.
   If a prerequisite is missing, mark the scenario **blocked** with the
   reason category. Never manufacture a physical record for an unstarted run.
3. **Record observations** as `pass`, `fail` or `skip` per check. Skip
   unavailable or inconclusive observations; retain failures and give repeat
   runs new IDs. For each actual pair, retain the first ten setup outcomes in
   order, the [validated record and summary](physical-lan.md#6-collect-and-validate-locally)
   and validator exit status. Preserve `INCOMPLETE`. For invalid input
   record exit 2 only; discard the rejected payload.
4. **Close out** even after a stop. Confirm cleanup of disposable accounts,
   credentials, profiles, clipboard and transfer media before restoring
   connectivity. Flag unresolved cleanup as blocked. Retain only sanitized
   outcomes and timings with the index. Exclude names, addresses, paths,
   keys, pins, invitations, message bodies, raw logs and screenshots.
