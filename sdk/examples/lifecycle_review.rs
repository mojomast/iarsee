//! Offline host simulation: review a local meeting reminder, then apply it later.
//! Run from the SDK with `cargo run --offline --locked --example lifecycle_review`.
//! No timer, notification, storage or network operation occurs.

use iarsee_sdk::lifecycle::{Error, Event, Lifecycle, Response};
use iarsee_sdk::shared::{Grant, Participant, Permission, Scope};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reminder {
    FiveMinutes,
    FifteenMinutes,
}

// The host binds the exact preview to the response. Only the choice comes
// from the app. Review consumes the proposal, including on cancellation.
struct Preview {
    reminder: Reminder,
    response: Response,
}

enum Decision {
    Approve,
    Cancel,
}

struct Approved(Preview);

impl Preview {
    fn review(self, decision: Decision) -> Option<Approved> {
        println!("Review meeting reminder: {:?}.", self.reminder);
        match decision {
            Decision::Approve => Some(Approved(self)),
            Decision::Cancel => None,
        }
    }
}

struct Host {
    lifecycle: Lifecycle,
    current: Grant,
    reminder: Option<Reminder>,
}

impl Host {
    fn open() -> Result<Self, Error> {
        // Synthetic identity for this run. A real host assigns a fresh instance.
        let current = Grant {
            participant: Participant {
                scope: Scope {
                    room: [1; 32],
                    instance: [2; 32],
                    package: "meeting-reminder-v1",
                },
                pseudonym: [3; 32],
            },
            generation: 1,
            permission: Permission::Write,
        };
        let mut host = Self {
            lifecycle: Lifecycle::new(current)?,
            current,
            reminder: None,
        };
        host.event(Event::Open)?;
        Ok(host)
    }

    fn event(&mut self, event: Event) -> Result<Option<Response>, Error> {
        let next = self
            .lifecycle
            .sequence()
            .checked_add(1)
            .ok_or(Error::Exhausted)?;
        self.lifecycle.deliver(self.current, next, event)
    }

    // Fixed choices only. Keep no raw input or growing queue of pending writes.
    fn propose(&mut self, reminder: Reminder) -> Result<Preview, Error> {
        let response = self.event(Event::Input)?.ok_or(Error::ReadOnly)?;
        Ok(Preview { reminder, response })
    }

    fn replace_grant(&mut self, next: Grant) -> Result<(), Error> {
        self.lifecycle.change_grant(next)?;
        self.current = next;
        Ok(())
    }

    fn apply(&mut self, Approved(preview): Approved) -> Result<(), Error> {
        // Review may have happened several host events ago. Recheck the live
        // grant and response in the same serialized step as the local write.
        self.lifecycle
            .authorize_effect(self.current, preview.response)?;
        self.reminder = Some(preview.reminder);
        Ok(())
    }
}

fn main() -> Result<(), Error> {
    use Reminder::{FifteenMinutes, FiveMinutes};
    let mut host = Host::open()?;
    let cancelled = host.propose(FiveMinutes)?.review(Decision::Cancel);
    assert!(cancelled.is_none());
    assert_eq!(host.reminder, None);

    let delayed = host
        .propose(FifteenMinutes)?
        .review(Decision::Approve)
        .unwrap();
    host.event(Event::Suspend)?;
    host.event(Event::Resume)?;
    assert_eq!(host.apply(delayed), Err(Error::StaleResponse));
    println!("The approval from before suspension is stale after resume.");

    let pending = host
        .propose(FiveMinutes)?
        .review(Decision::Approve)
        .unwrap();
    // Even a replacement with identical permissions requires a fresh review.
    let replacement = Grant {
        generation: 2,
        ..host.current
    };
    host.replace_grant(replacement)?;
    assert_eq!(host.apply(pending), Err(Error::StaleGrant));
    assert_eq!(host.reminder, None);
    println!("Generation 2 rejected the generation 1 reminder.");

    let fresh = host
        .propose(FifteenMinutes)?
        .review(Decision::Approve)
        .unwrap();
    host.apply(fresh)?;
    assert_eq!(host.reminder, Some(FifteenMinutes));
    println!("Applied the newly reviewed 15-minute reminder locally.");
    host.event(Event::Close)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fresh_review_survives_resume_and_replacement() {
        main().unwrap();
    }

    #[test]
    fn suspension_blocks_approved_write_immediately() {
        let mut host = Host::open().unwrap();
        let approved = host
            .propose(Reminder::FiveMinutes)
            .unwrap()
            .review(Decision::Approve)
            .unwrap();
        host.event(Event::Suspend).unwrap();
        assert_eq!(host.apply(approved), Err(Error::Inactive));
        assert_eq!(host.reminder, None);
    }

    #[test]
    fn revoked_host_preserves_last_applied_setting() {
        let mut host = Host::open().unwrap();
        let first = host
            .propose(Reminder::FiveMinutes)
            .unwrap()
            .review(Decision::Approve)
            .unwrap();
        host.apply(first).unwrap();
        let pending = host
            .propose(Reminder::FifteenMinutes)
            .unwrap()
            .review(Decision::Approve)
            .unwrap();
        let revoked = Grant {
            generation: 2,
            permission: Permission::Revoked,
            ..host.current
        };
        host.replace_grant(revoked).unwrap();
        assert_eq!(host.apply(pending), Err(Error::Revoked));
        assert_eq!(host.reminder, Some(Reminder::FiveMinutes));
    }
}
