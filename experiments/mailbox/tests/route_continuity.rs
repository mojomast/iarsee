//! Public API walkthrough. The host keeps its reviewed public bindings apart
//! from endpoint and operator storage. All profiles and keys are disposable.
use iarsee_private_store::Store;
use irc_mailbox::{
    Operator, Role as ListenerRole,
    client::{Failure, PutStatus},
    persistent::{Action, Binding, Delivery, Endpoint, Error, Role, State},
    registration,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tempfile::TempDir;
use zeroize::Zeroizing;

fn key() -> Zeroizing<[u8; 32]> {
    let mut bytes = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(&mut *bytes).unwrap();
    bytes
}

struct Profile {
    dir: TempDir,
    identity: Zeroizing<[u8; 32]>,
    state: Zeroizing<[u8; 32]>,
}

impl Profile {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        std::fs::create_dir_all(&root).unwrap();
        Self {
            dir: tempfile::tempdir_in(root).unwrap(),
            identity: key(),
            state: key(),
        }
    }

    fn create(&self, role: Role, label: &str) -> Binding {
        Endpoint::create(self.dir.path(), &self.identity, &self.state, role, label)
            .unwrap()
            .binding()
            .clone()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reviewed {
    sender: Binding,
    recipient: Binding,
    service: String,
}

impl Reviewed {
    fn pair(&self, role: Role) -> (&Binding, &Binding) {
        match role {
            Role::Sender => (&self.sender, &self.recipient),
            Role::Recipient => (&self.recipient, &self.sender),
        }
    }

    fn registration(&self) -> Vec<u8> {
        registration(
            &self.sender.card,
            self.sender.pin.clone(),
            &self.recipient.card,
            self.recipient.pin.clone(),
        )
        .unwrap()
    }
}

struct Host {
    sender: Profile,
    recipient: Profile,
    operator: Profile,
    approvals: TempDir,
    approval_key: Zeroizing<[u8; 32]>,
}

impl Host {
    fn onboard() -> Self {
        let sender = Profile::new();
        let recipient = Profile::new();
        let operator = Profile::new();
        let mut reviewed = Reviewed {
            sender: sender.create(Role::Sender, "origin"),
            recipient: recipient.create(Role::Recipient, "destination"),
            service: String::new(),
        };
        reviewed.service = Operator::provision(
            operator.dir.path(),
            &operator.identity,
            &operator.state,
            &reviewed.registration(),
        )
        .unwrap();
        // Synthetic independent operator/owner approval. Only public data
        // goes into this host record. No private identity leaves a profile.
        let approvals = tempfile::tempdir_in(operator.dir.path().parent().unwrap()).unwrap();
        let approval_key = key();
        let mut store =
            Store::open(&approvals.path().join("review.sqlite"), *approval_key).unwrap();
        assert_eq!(
            store
                .commit(0, &serde_json::to_vec(&reviewed).unwrap())
                .unwrap(),
            1
        );
        drop(store);
        let host = Self {
            sender,
            recipient,
            operator,
            approvals,
            approval_key,
        };
        for role in [Role::Sender, Role::Recipient] {
            let binding = host.reviewed();
            let (local, peer) = binding.pair(role);
            let profile = host.profile(role);
            let mut ep = Endpoint::open_existing(
                profile.dir.path(),
                &profile.identity,
                &profile.state,
                role,
                None,
                1,
            )
            .unwrap();
            assert_eq!(
                ep.verify_route(local, peer, &binding.service),
                Err(Failure::Route)
            );
            let review = ep.review(peer.clone(), &binding.service).unwrap();
            assert!(review.bindings() == (local, peer, binding.service.as_str()));
            review.confirm().unwrap();
            ep.verify_route(local, peer, &binding.service).unwrap();
            assert_eq!(ep.revision(), 2);
        }
        host
    }

    fn reviewed(&self) -> Reviewed {
        let store = Store::open_existing(
            &self.approvals.path().join("review.sqlite"),
            *self.approval_key,
        )
        .unwrap();
        let (revision, data) = store.read().unwrap().unwrap();
        assert_eq!(revision, 1);
        serde_json::from_slice(&data).unwrap()
    }

    fn profile(&self, role: Role) -> &Profile {
        match role {
            Role::Sender => &self.sender,
            Role::Recipient => &self.recipient,
        }
    }

    // Revisions are independently expected at every restart. Never discover
    // the expected route by asking the endpoint that is being checked.
    fn resume(&self, role: Role, revision: u64) -> Endpoint {
        let route = self.reviewed();
        let (local, peer) = route.pair(role);
        let p = self.profile(role);
        let ep = Endpoint::open_existing(
            p.dir.path(),
            &p.identity,
            &p.state,
            role,
            Some(&route.service),
            revision,
        )
        .unwrap();
        ep.verify_route(local, peer, &route.service).unwrap();
        ep
    }

    fn operator(&self) -> Operator {
        let p = &self.operator;
        let route = self.reviewed();
        Operator::open_existing(
            p.dir.path(),
            &p.identity,
            &p.state,
            &route.service,
            &route.registration(),
        )
        .unwrap()
    }

    // A fresh authenticated loopback listener and reopened service per request.
    async fn exchange<T, F: Future<Output = Result<T, Error>>>(
        &self,
        role: ListenerRole,
        operation: impl FnOnce(String) -> F,
    ) -> T {
        let mut operator = self.operator();
        let listener = operator.listen(role).await.unwrap();
        let invite = listener.invitation();
        let (served, result) = tokio::join!(listener.serve(), operation(invite));
        served.unwrap();
        result.unwrap()
    }

    async fn deliver(&self, sender_rev: u64, recipient_rev: u64, id: u64) {
        for expected in [PutStatus::Stored, PutStatus::AlreadyPending] {
            let sender = self.resume(Role::Sender, sender_rev);
            assert_eq!(sender.state(), Ok(State::Sealed(id)));
            let status = self
                .exchange(ListenerRole::Sender, |invite| async move {
                    sender.put(&invite).await
                })
                .await;
            assert_eq!(status, expected);
        }
        assert_eq!(self.operator().health().unwrap().pending, 1);
        for (rev, expected) in [
            (recipient_rev, Delivery::Accepted(id)),
            (recipient_rev + 2, Delivery::Recovered(id)),
        ] {
            let mut recipient = self.resume(Role::Recipient, rev);
            let delivery = self
                .exchange(ListenerRole::Recipient, |invite| async move {
                    recipient.receive(&invite).await
                })
                .await;
            assert_eq!(delivery, expected);
            if delivery == Delivery::Accepted(id) {
                let recipient = self.resume(Role::Recipient, recipient_rev + 2);
                let ep = &recipient;
                let pending = self
                    .exchange(ListenerRole::Recipient, |invite| async move {
                        ep.prepare_ack(&invite).await
                    })
                    .await;
                // Lose the prepared ACK without dispatch. Recovery must use
                // another authenticated peek after dropping this endpoint.
                assert!(pending.is_some());
            }
        }
    }

    async fn acknowledge(&self, revision: u64) {
        let recipient = self.resume(Role::Recipient, revision);
        let ep = &recipient;
        let ack = self
            .exchange(ListenerRole::Recipient, |invite| async move {
                ep.prepare_ack(&invite).await
            })
            .await
            .unwrap();
        self.exchange(ListenerRole::Recipient, |invite| async move {
            ack.send(&invite).await
        })
        .await;
        assert_eq!(self.operator().health().unwrap().pending, 0);
    }
}

#[test]
fn verification_rejects_changed_bindings_and_stale_handles_without_effects() {
    let host = Host::onboard();
    let route = host.reviewed();
    for role in [Role::Sender, Role::Recipient] {
        let ep = host.resume(role, 2);
        let (local, peer) = route.pair(role);
        let reject = |a: &Binding, b: &Binding, card: &str| {
            assert_eq!(ep.verify_route(a, b, card), Err(Failure::Route))
        };
        let other = Profile::new().create(role, "unrelated");
        reject(peer, local, &route.service);
        reject(local, peer, &other.card);
        for changed in [
            Binding {
                role: peer.role,
                ..local.clone()
            },
            Binding {
                pin: other.pin.clone(),
                ..local.clone()
            },
            Binding {
                card: other.card.clone(),
                ..local.clone()
            },
        ] {
            reject(&changed, peer, &route.service);
        }
        for changed in [
            Binding {
                role: local.role,
                ..peer.clone()
            },
            Binding {
                pin: other.pin.clone(),
                ..peer.clone()
            },
            Binding {
                card: other.card.clone(),
                ..peer.clone()
            },
        ] {
            reject(local, &changed, &route.service);
        }
        assert_eq!(ep.state(), Ok(State::Ready));
        assert_eq!(ep.revision(), 2);
    }
    let stale = host.resume(Role::Recipient, 2);
    host.resume(Role::Recipient, 2).publish().unwrap();
    assert_eq!(
        stale.verify_route(&route.recipient, &route.sender, &route.service),
        Err(Failure::Conflict)
    );
    assert_eq!(host.operator().health().unwrap().pending, 0);
}

#[tokio::test]
async fn reviewed_route_survives_withdrawal_two_deliveries_and_lost_ack() {
    let host = Host::onboard();
    let route = host.reviewed();
    // A never-submitted seal is deliberately abandoned. Restart after the
    // retirement commit, before the recipient receives any withdrawal data.
    let original = host.resume(Role::Recipient, 2).publish().unwrap();
    host.resume(Role::Sender, 2)
        .seal(&original, 7, b"cancelled")
        .unwrap();
    let approved = host
        .resume(Role::Sender, 3)
        .review_transition(Action::Retire)
        .unwrap()
        .delivery();
    host.resume(Role::Sender, 3)
        .review_transition(Action::Retire)
        .unwrap()
        .confirm(&route.recipient, &route.service, approved)
        .unwrap();
    let evidence = host
        .resume(Role::Sender, 4)
        .retired_publications(&route.recipient, &route.service)
        .unwrap();
    let [used] = evidence.as_slice() else {
        panic!("one retirement expected")
    };
    assert_eq!(used.0, 7);
    host.resume(Role::Recipient, 3)
        .review_withdrawal(*used)
        .unwrap()
        .confirm(&route.sender, &route.service)
        .unwrap();
    let fresh = host.resume(Role::Recipient, 4).publish().unwrap();
    assert!(original != fresh);
    {
        let mut sender = host.resume(Role::Sender, 4);
        assert_eq!(sender.seal(&original, 11, b"spent"), Err(Failure::Conflict));
        sender.seal(&fresh, 11, b"first").unwrap();
    }
    host.deliver(5, 4, 11).await;
    // Lose the first ACK before dispatch. Cross-check both reviews and
    // recover the exact ACK after rotating and reopening the recipient.
    let sent = host
        .resume(Role::Sender, 5)
        .review_transition(Action::Retire)
        .unwrap()
        .delivery();
    let accepted = {
        let mut ep = host.resume(Role::Recipient, 6);
        let review = ep.review_transition(Action::Rotate).unwrap();
        let accepted = review.delivery();
        review.confirm(&route.sender, &route.service, sent).unwrap();
        accepted
    };
    host.acknowledge(7).await;
    host.resume(Role::Sender, 5)
        .review_transition(Action::Retire)
        .unwrap()
        .confirm(&route.recipient, &route.service, accepted)
        .unwrap();
    let next = host.resume(Role::Recipient, 7).publish().unwrap();
    host.resume(Role::Sender, 6)
        .seal(&next, 25, b"second")
        .unwrap();
    host.deliver(7, 7, 25).await;
    host.acknowledge(9).await;
    let recipient = host.resume(Role::Recipient, 9);
    assert_eq!(recipient.receipt_ids(), Ok(vec![11, 25]));
    assert!(recipient.read_accepted(7).is_err());
    assert!(recipient.read_accepted(11).unwrap().as_slice() == b"first");
    assert!(recipient.read_accepted(25).unwrap().as_slice() == b"second");
    assert_eq!(recipient.replay_floor(), Ok(25));
}
