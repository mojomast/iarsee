//! Offline shared scratchpad. From sdk:
//! `cargo run --offline --locked -j1 --example shared_notes`
//! Three simulated participants, one ordered host, no files or network.
//! Each numbered line is independently editable. Resolution is scripted here;
//! a real editor must let the affected writer compare and choose the new text.

use iarsee_sdk::shared::{
    Delivery, Effect, Error, Gap, Grant, Participant, Permission, Replica, Scope, SharedApp,
    Status, VERSION,
};

const LINES: usize = 16;
const LINE_BYTES: usize = 256;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Line {
    version: u64,
    text: Box<str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Notes([Line; LINES]);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Edit {
    line: u8,
    base: u64,
    text: Box<str>,
}

impl Notes {
    fn line(&self, index: u8) -> Result<&Line, Error> {
        self.0
            .get(usize::from(index))
            .ok_or(Error::InvalidOperation)
    }

    // Capture the version when editing starts. A retry must retain this base.
    fn draft(&self, line: u8, text: &str) -> Result<Edit, Error> {
        validate_text(text)?;
        Ok(Edit {
            line,
            base: self.line(line)?.version,
            text: text.into(),
        })
    }
}

fn validate_text(text: &str) -> Result<(), Error> {
    if text.len() > LINE_BYTES
        || text.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{206f}')
        })
    {
        return Err(Error::InvalidOperation);
    }
    Ok(())
}

impl SharedApp for Notes {
    const PACKAGE: &'static str = "iarsee.notes/1";
    type Operation = Edit;

    fn validate_operation(edit: &Edit) -> Result<(), Error> {
        if usize::from(edit.line) >= LINES {
            return Err(Error::InvalidOperation);
        }
        validate_text(&edit.text)
    }

    fn transition(&self, _: Participant, edit: &Edit) -> Result<Self, Error> {
        Self::validate_operation(edit)?;
        let old = self.line(edit.line)?;
        if edit.base != old.version {
            return Err(Error::InvalidRevision);
        }
        if edit.text == old.text {
            return Err(Error::InvalidOperation);
        }
        // Clearing a line preserves its version history, even if later reused.
        let mut next = self.clone();
        next.0[usize::from(edit.line)] = Line {
            version: old.version.checked_add(1).ok_or(Error::Capacity)?,
            text: edit.text.clone(),
        };
        Ok(next)
    }
}

fn grant(id: u8, permission: Permission) -> Grant {
    Grant {
        participant: Participant {
            scope: Scope {
                package: Notes::PACKAGE,
                room: [1; 32],
                instance: [2; 32],
            },
            pseudonym: [id; 32],
        },
        permission,
        generation: 1,
    }
}

// Alice's replica tracks the head. The host authenticates sender independently
// and looks up the grant at commit time. Rejected edits consume no log position.
fn commit(
    head: &mut Replica<Notes>,
    sender: Participant,
    current: Grant,
    effect: &Effect<Edit>,
) -> Result<u64, Error> {
    effect.authorize(head.participant().scope, sender, current)?;
    if head.status() != Status::Live {
        return Err(Error::InvalidRevision);
    }
    let next = head.revision().checked_add(1).ok_or(Error::Capacity)?;
    if head.receive(next, effect, sender, current)? != Delivery::Applied {
        return Err(Error::InvalidRevision);
    }
    Ok(next)
}

fn main() -> Result<(), Error> {
    let alice = grant(3, Permission::Write);
    let mut bob = grant(4, Permission::Write);
    let charlie = grant(5, Permission::Read);
    let (a, b) = (alice.participant, bob.participant);
    let mut head = Replica::<Notes>::open(VERSION, alice, 0)?;
    let mut editor = Replica::<Notes>::open(VERSION, bob, 0)?;
    let mut reader = Replica::<Notes>::open(VERSION, charlie, 0)?;
    println!("Alice and Bob can edit. Charlie can read.");
    let initial = head.propose(head.state()?.draft(0, "Meet at noon")?)?;
    assert_eq!(
        reader.propose(initial.operation.clone()),
        Err(Error::Unauthorized)
    );
    let first = commit(&mut head, a, alice, &initial)?;
    for peer in [&mut editor, &mut reader] {
        peer.receive(first, &initial, a, alice)?;
    }
    reader.disconnect();

    // Two writers start from the same text. Keep Bob's unsaved draft local.
    let time = head.propose(head.state()?.draft(0, "Meet at 13:00")?)?;
    let place = editor.propose(editor.state()?.draft(0, "Meet at noon in Studio")?)?;
    let second = commit(&mut head, a, alice, &time)?;
    assert_eq!(
        commit(&mut head, b, bob, &place),
        Err(Error::InvalidRevision)
    );
    assert_eq!(head.revision(), second);
    editor.receive(second, &time, a, alice)?;
    let shared = editor.state()?.line(place.operation.line)?;
    println!(
        "Bob: conflict on line {} (version {} → {}). Your draft was not applied.",
        place.operation.line + 1,
        place.operation.base,
        shared.version
    );
    println!("  Shared: {}", shared.text);
    println!("  Your draft: {}", place.operation.text);
    // Bob explicitly chooses a combined line after reading Alice's edit.
    let combined = editor.propose(editor.state()?.draft(0, "Meet at 13:00 in Studio")?)?;
    let third = commit(&mut head, b, bob, &combined)?;
    editor.receive(third, &combined, b, bob)?;
    println!("Bob chose: {}", editor.state()?.line(0)?.text);

    reader.reconnect(charlie, third)?;
    assert_eq!(
        reader.receive(third, &combined, b, bob)?,
        Delivery::Gap(Gap {
            first: second,
            through: third
        })
    );
    assert_eq!(reader.revision(), first);
    assert_eq!(reader.receive(second, &time, a, alice)?, Delivery::Applied);
    assert_eq!(reader.receive(third, &combined, b, bob)?, Delivery::Applied);
    assert_eq!(
        reader.receive(second, &time, a, alice)?,
        Delivery::Duplicate
    );
    assert_eq!(reader.state()?, head.state()?);
    println!("Charlie replayed revisions {second}–{third}; duplicate ignored.");

    let pending = editor.propose(editor.state()?.draft(1, "Unsent draft")?)?;
    let queued = head.defer_snapshot(bob)?;
    editor.revoke();
    bob.generation += 1;
    bob.permission = Permission::Revoked;
    assert_eq!(editor.state(), Err(Error::Revoked));
    assert_eq!(
        commit(&mut head, b, bob, &pending),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        reader.receive(third, &combined, b, bob),
        Err(Error::Unauthorized)
    );

    // Regrant creates a new handle. Neither a queued edit nor a checkpoint
    // captured for the old grant can become current by retrying.
    bob.generation += 1;
    bob.permission = Permission::Write;
    let mut renewed = Replica::<Notes>::open(VERSION, bob, third)?;
    assert_eq!(commit(&mut head, b, bob, &pending), Err(Error::StaleGrant));
    assert_eq!(
        reader.receive(third, &combined, b, bob),
        Err(Error::StaleGrant)
    );
    assert_eq!(
        renewed.recover_checked(queued, a, alice, bob),
        Err(Error::StaleGrant)
    );
    assert_eq!(renewed.revision(), 0);
    assert_eq!(
        renewed.propose(pending.operation.clone()),
        Err(Error::CatchingUp)
    );
    assert_eq!(head.revision(), third);
    renewed.recover_checked(head.defer_snapshot(bob)?, a, alice, bob)?;
    println!("Bob rejoined from a fresh snapshot. Old edits and replay were refused.");

    let fresh = renewed.propose(renewed.state()?.draft(1, "Bring café vouchers")?)?;
    let fourth = commit(&mut head, b, bob, &fresh)?;
    for peer in [&mut renewed, &mut reader] {
        assert_eq!(peer.receive(fourth, &fresh, b, bob)?, Delivery::Applied);
        assert_eq!(peer.status(), Status::Live);
        assert_eq!(peer.revision(), fourth);
        assert_eq!(peer.state()?, head.state()?);
    }
    assert_eq!(fourth, 4);
    assert_eq!(
        reader.state()?.line(0)?.text.as_ref(),
        "Meet at 13:00 in Studio"
    );
    assert_eq!(
        reader.state()?.line(1)?.text.as_ref(),
        "Bring café vouchers"
    );
    println!("All three agree at revision {fourth}:");
    for (index, line) in reader.state()?.0.iter().enumerate() {
        if !line.text.is_empty() {
            println!("{}. {}", index + 1, line.text);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_replay_revocation_and_snapshot_rejoin() {
        main().unwrap();
    }

    #[test]
    fn independent_lines_commute_but_retries_and_reused_slots_conflict() -> Result<(), Error> {
        let author = grant(3, Permission::Write).participant;
        let empty = Notes::default();
        let left = empty.draft(0, "First")?;
        let right = empty.draft(15, "Last")?;
        let both = empty
            .transition(author, &left)?
            .transition(author, &right)?;
        assert_eq!(
            both,
            empty
                .transition(author, &right)?
                .transition(author, &left)?
        );
        assert_eq!(both.transition(author, &left), Err(Error::InvalidRevision));
        let stale = both.draft(0, "Overwrite")?;
        let cleared = both.transition(author, &both.draft(0, "")?)?;
        assert_eq!(
            cleared.transition(author, &left),
            Err(Error::InvalidRevision)
        );
        let reused = cleared.transition(author, &cleared.draft(0, "First")?)?;
        assert_eq!(
            reused.transition(author, &stale),
            Err(Error::InvalidRevision)
        );
        assert_eq!(reused.line(15)?.text.as_ref(), "Last");
        Ok(())
    }

    #[test]
    fn host_rechecks_identity_scope_and_permission_before_conflicts() -> Result<(), Error> {
        let alice = grant(3, Permission::Write);
        let bob = grant(4, Permission::Write);
        let mut host = Replica::<Notes>::open(VERSION, alice, 0)?;
        let peer = Replica::<Notes>::open(VERSION, bob, 0)?;
        let edit = peer.propose(peer.state()?.draft(0, "Draft")?)?;
        assert_eq!(
            commit(&mut host, alice.participant, bob, &edit),
            Err(Error::Unauthorized)
        );
        let read = Grant {
            permission: Permission::Read,
            ..bob
        };
        assert_eq!(
            commit(&mut host, bob.participant, read, &edit),
            Err(Error::Unauthorized)
        );
        let mut other = bob;
        other.participant.scope.instance = [9; 32];
        assert_eq!(
            commit(&mut host, other.participant, other, &edit),
            Err(Error::WrongScope)
        );
        assert_eq!(host.revision(), 0);
        assert_eq!(host.state()?, &Notes::default());
        // Once the edit is stale, callers without write access still receive
        // a permission error rather than information about intervening edits.
        commit(&mut host, bob.participant, bob, &edit)?;
        assert_eq!(
            commit(&mut host, bob.participant, read, &edit),
            Err(Error::Unauthorized)
        );
        assert_eq!(
            commit(&mut host, bob.participant, bob, &edit),
            Err(Error::InvalidRevision)
        );
        assert_eq!(host.revision(), 1);
        Ok(())
    }

    #[test]
    fn malformed_lines_cannot_create_gaps_or_advance_the_head() -> Result<(), Error> {
        let writer = grant(3, Permission::Write);
        let mut host = Replica::<Notes>::open(VERSION, writer, 0)?;
        let full = "é".repeat(LINE_BYTES / 2);
        let valid = host.propose(host.state()?.draft(15, &full)?)?;
        for (line, text) in [
            (16, "x"),
            (0, "\n"),
            (0, "\u{202e}"),
            (0, &format!("{full}x")),
        ] {
            let mut bad = valid.clone();
            bad.operation.line = line;
            bad.operation.text = text.into();
            assert_eq!(
                host.receive(4, &bad, writer.participant, writer),
                Err(Error::InvalidOperation)
            );
            assert_eq!(host.status(), Status::Live);
            assert_eq!(host.revision(), 0);
        }
        assert_eq!(commit(&mut host, writer.participant, writer, &valid)?, 1);
        Ok(())
    }
}
