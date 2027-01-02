//! Disposable stores and simulated host evidence. Synthetic private-message
//! frames exercise framing only; authenticating MLS output belongs to Recovery.
use super::*;
use crate::membership::{Membership, Role, Roster, VERSION};
use openmls_rust_crypto::RustCrypto;
use openmls_traits::random::OpenMlsRand;
use std::{cell::RefCell, fs, path::PathBuf, rc::Rc};

struct Evidence {
    local: Pin,
    current: Anchor,
    checkpoint: Option<Checkpoint>,
    envelope: Option<(Scope, Vec<u8>)>,
    interrupt: bool,
    unstarted: Option<Scope>,
}

#[derive(Clone)]
struct Host(Rc<RefCell<Evidence>>);

impl Retention for Host {
    fn load(&self, current: &Anchor, local: &Pin) -> Result<Option<Checkpoint>> {
        let host = self.0.borrow();
        if &host.current != current || &host.local != local {
            return Err(Error::Unverified);
        }
        Ok(host.checkpoint.clone())
    }

    fn replace(
        &mut self,
        current: &Anchor,
        local: &Pin,
        old: Option<&Checkpoint>,
        new: &Checkpoint,
    ) -> Result<()> {
        if self.load(current, local)?.as_ref() != old
            || new.revision() != old.map_or(0, Checkpoint::revision) + 1
        {
            return Err(Error::Conflict);
        }
        let mut host = self.0.borrow_mut();
        host.checkpoint = Some(new.clone());
        if host.interrupt {
            return Err(Error::Uncertain);
        }
        Ok(())
    }

    fn authenticated(&self, _: &Anchor, scope: &Scope, wire: &[u8]) -> bool {
        self.0
            .borrow()
            .envelope
            .as_ref()
            .is_some_and(|(s, w)| s == scope && w == wire)
    }

    fn unstarted(&self, _: &Anchor, scope: &Scope) -> bool {
        self.0.borrow().unstarted.as_ref() == Some(scope)
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    local: Pin,
    peer: Pin,
    host: Host,
}

fn anchor(local: &Pin, peer: &Pin, n: u64) -> Anchor {
    let roster = Roster::new(&[3; 32], 1, &[4; 32], [local.clone(), peer.clone()]).unwrap();
    let roles = [(local.clone(), Role::Admin), (peer.clone(), Role::Member)];
    let policy = Membership::new(VERSION, roster, &roles).unwrap();
    let view = View::initial(&policy.head(), &roles).unwrap();
    serde_json::from_value(serde_json::json!({
        "version":1,"device":vec![5u8;32],"operator":vec![6u8;32],
        "identity":local.identity(),"signing":local.signing_key(),"view":view,
        "revision":n,"generation":n,"authenticator":vec![4u8;32],
        "seal":vec![7u8;32],"awaiting":false
    }))
    .unwrap()
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let path = dir.path().join("handoffs");
        let local = Pin::new(b"local", &[1; 32]).unwrap();
        let peer = Pin::new(b"peer", &[2; 32]).unwrap();
        let host = Host(Rc::new(RefCell::new(Evidence {
            local: local.clone(),
            current: anchor(&local, &peer, 1),
            checkpoint: None,
            envelope: None,
            interrupt: false,
            unstarted: None,
        })));
        let key = Zeroizing::new(RustCrypto::default().random_array().unwrap());
        Self {
            dir,
            path,
            key,
            local,
            peer,
            host,
        }
    }

    fn at(&self, n: u64) -> Anchor {
        let current = anchor(&self.local, &self.peer, n);
        self.host.0.borrow_mut().current = current.clone();
        current
    }

    fn create(&self, a: &Anchor) -> Journal<Host> {
        Journal::create(&self.path, *self.key, &self.local, a, self.host.clone()).unwrap()
    }

    fn open(&self, a: &Anchor) -> Result<Journal<Host>> {
        Journal::open_existing(&self.path, *self.key, &self.local, a, self.host.clone())
    }
}

fn frame(scope: &Scope) -> Vec<u8> {
    let mut bytes = vec![0, 1, 0, 2, 32];
    bytes.extend(scope.view().group_id());
    bytes.extend(scope.view().epoch().to_be_bytes());
    bytes.extend([1, 24]);
    bytes.extend(b"MLSAPP01");
    bytes.extend(scope.view().revision().to_be_bytes());
    bytes.extend(scope.id().to_be_bytes());
    bytes.extend([1, 42, 1, 43]);
    bytes
}

#[test]
fn interruption_before_mls_needs_explicit_proof_and_burns_send_id() {
    let f = Fixture::new();
    let a = f.at(1);
    let mut journal = f.create(&a);
    let id = journal.reserve_send(&a, "first").unwrap();
    drop(journal);
    let mut journal = f.open(&a).unwrap();
    let mailbox = journal.mailbox(&a).unwrap();
    assert_eq!(mailbox.retry, None);
    let scope = mailbox.unresolved.unwrap();
    assert_eq!(scope.id(), id);
    assert_eq!(journal.cancel_unstarted(&a, &scope), Err(Error::Unverified));
    f.host.0.borrow_mut().unstarted = Some(scope.clone());
    journal.cancel_unstarted(&a, &scope).unwrap();
    assert_eq!(journal.reserve_send(&a, "second").unwrap(), id + 1);
    assert_eq!(journal.cancel_unstarted(&a, &scope), Err(Error::Conflict));
}

#[test]
fn reservation_handoff_and_clear_survive_reopen_without_dispatch() {
    let f = Fixture::new();
    let first = f.at(1);
    let mut journal = f.create(&first);
    let id = journal.reserve_send(&first, "hello").unwrap();
    assert_eq!(id, 1);
    let scope = Scope::new(first.view(), &f.local, id).unwrap();
    let wire = frame(&scope);
    assert_eq!(journal.outgoing(&first, id, &wire), Err(Error::Conflict));
    drop(journal);
    let ready = f.at(2);
    let mut journal = f.open(&ready).unwrap();
    assert_eq!(journal.mailbox(&ready).unwrap().retry, Some(id));
    assert_eq!(journal.reserve_send(&ready, "again"), Err(Error::Busy));
    assert_eq!(journal.cleared(&ready, &f.local, id), Err(Error::Conflict));
    assert_eq!(
        journal.outgoing(&ready, id + 1, &wire),
        Err(Error::Conflict)
    );
    journal.outgoing(&ready, id, &wire).unwrap();
    journal.outgoing(&ready, id, &wire).unwrap();
    let mut changed = wire.clone();
    *changed.last_mut().unwrap() ^= 1;
    assert_eq!(journal.outgoing(&ready, id, &changed), Err(Error::Conflict));
    assert_eq!(journal.cleared(&ready, &f.local, id), Err(Error::Conflict));
    drop(journal);
    let cleared = f.at(3);
    let mut journal = f.open(&cleared).unwrap();
    assert!(journal.mailbox(&cleared).unwrap().awaiting_clear.as_ref() == Some(&scope));
    assert_eq!(journal.cleared(&cleared, &f.peer, id), Err(Error::Conflict));
    journal.cleared(&cleared, &f.local, id).unwrap();
    assert_eq!(journal.mailbox(&cleared).unwrap().retry, None);
    let saved = journal.handoff(&cleared, &scope).unwrap();
    assert_eq!(saved.wire, wire);
    assert_eq!(saved.body, "hello");
    assert_eq!(journal.scopes(&cleared).unwrap().len(), 1);
    journal.archived(&cleared, &scope).unwrap();
    assert_eq!(journal.reserve_send(&cleared, "next").unwrap(), 2);
}

#[test]
fn authenticated_envelope_is_selected_once_and_inbox_is_explicit() {
    let f = Fixture::new();
    let a = f.at(1);
    let mut journal = f.create(&a);
    let scope = Scope::new(a.view(), &f.peer, 9).unwrap();
    let wire = frame(&scope);
    assert_eq!(journal.enqueue(&a, &scope, &wire), Err(Error::Unverified));
    f.host.0.borrow_mut().envelope = Some((scope.clone(), wire.clone()));
    for index in [5, 44, 47, 55, 63] {
        let mut bad = wire.clone();
        bad[index] ^= 1;
        assert_eq!(journal.enqueue(&a, &scope, &bad), Err(Error::Invalid));
    }
    journal.enqueue(&a, &scope, &wire).unwrap();
    assert!(journal.mailbox(&a).unwrap().queued);
    assert_eq!(journal.next_wire(&a).unwrap().unwrap().as_slice(), wire);
    drop(journal);
    let ready = f.at(2);
    let mut journal = f.open(&ready).unwrap();
    assert!(journal.next_wire(&ready).unwrap().is_none());
    assert!(journal.mailbox(&ready).unwrap().inbox);
    let impostor = Pin::new(b"other", f.peer.signing_key()).unwrap();
    assert_eq!(
        journal.incoming(&ready, &impostor, 9, "text"),
        Err(Error::Invalid)
    );
    assert_eq!(
        journal.incoming(&ready, &f.peer, 8, "text"),
        Err(Error::Conflict)
    );
    journal.incoming(&ready, &f.peer, 9, "text").unwrap();
    journal.incoming(&ready, &f.peer, 9, "text").unwrap();
    assert_eq!(
        journal.incoming(&ready, &f.peer, 9, "changed"),
        Err(Error::Conflict)
    );
    let cleared = f.at(3);
    journal.cleared(&cleared, &f.peer, 9).unwrap();
    assert_eq!(journal.handoff(&cleared, &scope).unwrap().body, "text");
    journal.archived(&cleared, &scope).unwrap();
    assert_eq!(
        journal.enqueue(&cleared, &scope, &wire),
        Err(Error::Conflict)
    );
}

#[test]
fn stale_writer_rollback_and_equal_revision_fork_are_rejected() {
    let f = Fixture::new();
    let a = f.at(1);
    let mut journal = f.create(&a);
    let mut stale = f.open(&a).unwrap();
    let backup = f.dir.path().join("backup");
    fs::copy(&f.path, &backup).unwrap();
    journal.reserve_send(&a, "first").unwrap();
    assert_eq!(stale.reserve_send(&a, "second"), Err(Error::Conflict));
    fs::copy(&backup, &f.path).unwrap();
    assert!(matches!(f.open(&a), Err(Error::Conflict)));
    let mut fork = iarsee_private_store::Store::open_existing(&f.path, *f.key).unwrap();
    fork.commit(1, b"other snapshot").unwrap();
    drop(fork);
    assert!(matches!(f.open(&a), Err(Error::Conflict)));
}

#[test]
fn interrupted_independent_cas_never_releases_a_reservation() {
    let f = Fixture::new();
    let a = f.at(1);
    let mut journal = f.create(&a);
    f.host.0.borrow_mut().interrupt = true;
    assert_eq!(journal.reserve_send(&a, "first"), Err(Error::Uncertain));
    assert!(matches!(journal.mailbox(&a), Err(Error::Uncertain)));
    assert!(matches!(f.open(&a), Err(Error::Conflict)));
}

#[test]
fn reject_unbound_anchor_and_changed_policy_mid_handoff() {
    let f = Fixture::new();
    let a = f.at(1);
    let mut journal = f.create(&a);
    journal.reserve_send(&a, "first").unwrap();
    let mut json = serde_json::to_value(f.at(2)).unwrap();
    assert!(matches!(journal.mailbox(&a), Err(Error::Unverified)));
    json["view"]["revision"] = 1.into();
    let changed: Anchor = serde_json::from_value(json).unwrap();
    f.host.0.borrow_mut().current = changed.clone();
    assert!(matches!(f.open(&changed), Err(Error::Conflict)));
}
