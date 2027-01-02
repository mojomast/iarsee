use super::flow::*;
use iarsee_room_core::{
    DeviceId, MemberId, RoomId,
    community::{Capabilities, ChannelGrant, Directory, HostMembership, Role},
    group_status::Membership,
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, RwLock},
};

const ROOT: RoomId = RoomId([1; 16]);
const CHANNEL: RoomId = RoomId([2; 16]);
const ACTOR: MemberId = MemberId(ROOT, DeviceId([3; 32]));

fn policy(role: Role, generation: u64) -> Arc<Policy> {
    let membership = HostMembership {
        member: ACTOR,
        state: Membership::Current,
        generation,
        role,
    };
    let grants = [ROOT, CHANNEL]
        .map(|channel| ChannelGrant {
            member: ACTOR,
            generation,
            channel,
            capabilities: Capabilities {
                view: true,
                add: true,
                rename: true,
                remove: true,
            },
        })
        .to_vec();
    Arc::new(Policy {
        actor: ACTOR,
        membership,
        grants,
    })
}

type StoredDirectory = (u64, Vec<u8>);

#[derive(Default, Clone)]
struct Memory(Rc<RefCell<Option<StoredDirectory>>>);

impl Slot for Memory {
    type Bytes = Vec<u8>;
    fn read(&self) -> Result<Option<(u64, Self::Bytes)>, &'static str> {
        Ok(self.0.borrow().clone())
    }
    fn save(&mut self, expected: u64, directory: &Directory) -> Result<u64, &'static str> {
        let mut record = self.0.borrow_mut();
        if record.as_ref().map_or(0, |r| r.0) != expected {
            return Err(CHANGED);
        }
        *record = Some((expected + 1, directory.private_snapshot()));
        Ok(expected + 1)
    }
}

fn execute(store: &Memory, review: Review) -> Result<Loaded, &'static str> {
    let authority = Arc::new(RwLock::new(Some(review.policy.clone())));
    let setup = review.action == Action::Create;
    review.run(
        ACTOR,
        &authority,
        || {
            assert!(!setup);
            Ok(store.clone())
        },
        || {
            assert!(setup);
            Ok(store.clone())
        },
    )
}

fn created(store: &Memory, p: &Arc<Policy>) -> Loaded {
    let review = Review::prepare(p.clone(), None, Action::Create, "Studio").unwrap();
    assert!(review.summary.contains("Studio"));
    execute(store, review).unwrap()
}

#[test]
fn separate_reviewed_setup_and_restore_never_replace_records() {
    let owner = policy(Role::Owner, 1);
    let store = Memory::default();
    let setup = || Review::prepare(owner.clone(), None, Action::Create, "New").unwrap();
    let restore = || Review::prepare(owner.clone(), None, Action::Load, "").unwrap();
    drop(setup());
    assert!(store.read().unwrap().is_none());
    assert_eq!(execute(&store, restore()).err(), Some(FAILED));
    created(&store, &owner);
    assert_eq!(execute(&store, setup()).err(), Some(CHANGED));
    let loaded = execute(&store, restore()).unwrap();
    assert_eq!(loaded.revision, 1);
    assert_eq!(loaded.directory.name(&owner.access()), Ok("Studio"));
    *store.0.borrow_mut() = Some((2, vec![0xff]));
    assert_eq!(execute(&store, restore()).err(), Some(FAILED));
    assert_eq!(execute(&store, setup()).err(), Some(CHANGED));
    assert_eq!(store.read().unwrap(), Some((2, vec![0xff])));
}

#[test]
fn changed_or_revoked_policy_stops_before_storage() {
    let owner = policy(Role::Owner, 4);
    let denied = || -> Result<Memory, &'static str> { panic!("stale review opened storage") };
    for replacement in [
        None,
        Some(policy(Role::Member, 5)),
        Some(policy(Role::Owner, 4)),
    ] {
        let authority = Arc::new(RwLock::new(replacement));
        for action in [Action::Create, Action::Load] {
            let review = Review::prepare(owner.clone(), None, action, "Studio").unwrap();
            assert_eq!(
                review.run(ACTOR, &authority, denied, denied).err(),
                Some(LOCKED)
            );
        }
    }
    let authority = Arc::new(RwLock::new(Some(owner.clone())));
    let foreign = MemberId(ROOT, DeviceId([4; 32]));
    let review = Review::prepare(owner, None, Action::Load, "").unwrap();
    assert_eq!(
        review.run(foreign, &authority, denied, denied).err(),
        Some(LOCKED)
    );
}

#[test]
fn policy_replacement_during_open_discards_restore_and_edit() {
    let store = Memory::default();
    let owner = policy(Role::Owner, 1);
    let loaded = created(&store, &owner);
    let original = store.read().unwrap();
    for action in [Action::Load, Action::Rename] {
        let authority = Arc::new(RwLock::new(Some(owner.clone())));
        let review = Review::prepare(owner.clone(), Some(&loaded), action, "Changed").unwrap();
        let result = review.run(
            ACTOR,
            &authority,
            || {
                *authority.try_write().unwrap() = Some(policy(Role::Member, 2));
                Ok(store.clone())
            },
            || panic!("unexpected setup"),
        );
        assert_eq!(result.err(), Some(LOCKED));
        assert_eq!(store.read().unwrap(), original);
    }
}

#[test]
fn reject_ambiguous_root_and_stale_membership() {
    for i in 0..5 {
        let mut p = policy(Role::Owner, 2);
        let changed = Arc::get_mut(&mut p).unwrap();
        match i {
            0 => changed.membership.state = Membership::Removed,
            1 => changed.grants[0].generation = 1,
            2 => changed.grants.push(changed.grants[0]),
            3 => changed.grants[0].capabilities.view = false,
            _ => changed.membership.state = Membership::AwaitingConfirmation,
        }
        assert_eq!(
            Review::prepare(p, None, Action::Load, "").err(),
            Some(LOCKED)
        );
    }
}

#[test]
fn edits_bind_revision_and_search_tracks_independent_grants() {
    let store = Memory::default();
    let owner = policy(Role::Owner, 1);
    let initial = created(&store, &owner);
    let stale = Review::prepare(owner.clone(), Some(&initial), Action::Rename, "Lost").unwrap();
    let add = Review::prepare(owner.clone(), Some(&initial), Action::Add(CHANNEL), "Team").unwrap();
    let added = execute(&store, add).unwrap();
    assert_eq!(execute(&store, stale).err(), Some(CHANGED));
    let moderator = policy(Role::Moderator, 2);
    assert!(Review::prepare(moderator.clone(), Some(&added), Action::Remove(CHANNEL), "").is_err());
    let restore = |p| execute(&store, Review::prepare(p, None, Action::Load, "").unwrap()).unwrap();
    let current = restore(moderator.clone());
    assert!(
        Review::prepare(
            moderator.clone(),
            Some(&current),
            Action::Remove(CHANNEL),
            ""
        )
        .is_err()
    );
    let rename = Review::prepare(
        moderator.clone(),
        Some(&current),
        Action::RenameChannel(CHANNEL),
        "Café",
    )
    .unwrap();
    assert!(rename.summary.contains("Team"));
    let renamed = execute(&store, rename).unwrap();
    assert_eq!(
        renamed
            .directory
            .channels(&moderator.access(), Some("CAFÉ"))
            .unwrap()
            .len(),
        1
    );
    let mut member = policy(Role::Member, 3);
    Arc::get_mut(&mut member).unwrap().grants.truncate(1);
    let hidden = restore(member.clone());
    assert!(
        hidden
            .directory
            .channels(&member.access(), Some("Café"))
            .unwrap()
            .is_empty()
    );
    assert!(Review::prepare(member.clone(), None, Action::Create, "New").is_err());
    assert!(
        Review::prepare(
            member,
            Some(&hidden),
            Action::RenameChannel(CHANNEL),
            "Hidden"
        )
        .is_err()
    );
    let renewed = policy(Role::Owner, 4);
    let current = restore(renewed.clone());
    let remove =
        Review::prepare(renewed.clone(), Some(&current), Action::Remove(CHANNEL), "").unwrap();
    execute(&store, remove).unwrap();
    let retired = restore(renewed.clone());
    assert!(Review::prepare(renewed, Some(&retired), Action::Add(CHANNEL), "Reused").is_err());
}

#[test]
fn keyboard_activation_consumes_repeats_and_preserves_navigation() {
    for key in ["enter", "space"] {
        assert!(button_key(key, false, false) == ButtonKey::Activate);
        assert!(button_key(key, true, false) == ButtonKey::Consume);
        assert!(button_key(key, false, true) == ButtonKey::Consume);
    }
    for key in ["tab", "escape", "a"] {
        assert!(button_key(key, false, false) == ButtonKey::Pass);
    }
    for action in [Action::Search, Action::Cancel, Action::Confirm] {
        assert!(Review::prepare(policy(Role::Owner, 1), None, action, "x").is_err());
    }
}
