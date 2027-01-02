//! Real Session, MLS, vault and loopback operator. The test supervisor keeps
//! the witness and handoff journal across Session drops in one process.
use super::super::model::Ticket;
use super::*;
use iarsee_private_store::Store;
use iarsee_room_core::group_status::{
    Connection, Credential, History as Coverage, Membership, Processing,
};
use irc_mls_feasibility::{
    active::verified_roster,
    durable::Vault,
    membership::{Pin as MlsPin, Role as MlsRole},
    ordering::{Operator, View},
};
use openmls::prelude::{
    BasicCredential, Ciphersuite, CredentialWithKey, GroupId, KeyPackage, MlsGroup,
    MlsGroupCreateConfig, MlsGroupJoinConfig, MlsMessageBodyIn, MlsMessageIn, OpenMlsProvider,
    StagedWelcome, tls_codec::Deserialize as _,
};
use openmls_basic_credential::SignatureKeyPair;
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    cell::RefCell,
    net::Ipv4Addr,
    path::Path,
    rc::{Rc, Weak},
    sync::mpsc::{self, SyncSender},
    time::Duration,
};

const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
const GROUP: [u8; 32] = [17; 32];
const DEADLINE: Duration = Duration::from_secs(20);
type Link = SyncSender<(String, SyncSender<Private>)>;

fn key() -> Zeroizing<[u8; 32]> {
    let mut bytes = Zeroizing::new([0; 32]);
    SystemRandom::new().fill(bytes.as_mut()).unwrap();
    bytes
}

fn identity(name: &[u8]) -> (SignatureKeyPair, MlsPin, CredentialWithKey) {
    let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
    let pin = MlsPin::new(name, signer.public()).unwrap();
    let credential = CredentialWithKey {
        credential: BasicCredential::new(name.to_vec()).into(),
        signature_key: signer.to_public_vec().into(),
    };
    (signer, pin, credential)
}

struct Installation {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    device: Device,
}

impl Installation {
    fn create(path: PathBuf) -> (Self, Vault) {
        let key = key();
        let vault = Vault::create(&path, *key).unwrap();
        (
            Self {
                path,
                key,
                device: Device::generate().unwrap(),
            },
            vault,
        )
    }
}

fn provision(root: &Path, operator: &Device) -> (Rc<Supervisor>, Rc<Supervisor>, Operator) {
    let (bob, mut bob_vault) = Installation::create(root.join("bob"));
    let (bob_pin, package) = bob_vault
        .transact(|p, _| {
            let (signer, pin, credential) = identity(b"Bob");
            signer.store(p.storage()).unwrap();
            let bundle = KeyPackage::builder()
                .build(SUITE, p, &signer, credential)
                .unwrap();
            Ok((pin, bundle.key_package().clone()))
        })
        .unwrap();
    let (alice, mut alice_vault) = Installation::create(root.join("alice"));
    let (alice_pin, head, auth, welcome) = alice_vault
        .transact(|p, _| {
            let (signer, pin, credential) = identity(b"Alice");
            signer.store(p.storage()).unwrap();
            let config = MlsGroupCreateConfig::builder()
                .ciphersuite(SUITE)
                .use_ratchet_tree_extension(true)
                .build();
            let mut group = MlsGroup::new_with_group_id(
                p,
                &signer,
                &config,
                GroupId::from_slice(&GROUP),
                credential,
            )
            .unwrap();
            let (_, welcome, _) = group.add_members(p, &signer, &[package]).unwrap();
            group.merge_pending_commit(p).unwrap();
            let head = Head::from_roster(&verified_roster(&group, &pin).unwrap(), 0);
            let auth: [u8; 32] = group.epoch_authenticator().as_slice().try_into().unwrap();
            Ok((pin, head, auth, welcome.to_bytes().unwrap()))
        })
        .unwrap();
    bob_vault
        .transact(|p, _| {
            let MlsMessageBodyIn::Welcome(w) = MlsMessageIn::tls_deserialize_exact(&welcome)
                .unwrap()
                .extract()
            else {
                panic!("expected MLS Welcome")
            };
            let config = MlsGroupJoinConfig::builder()
                .use_ratchet_tree_extension(true)
                .build();
            let joined = StagedWelcome::new_from_welcome(p, &config, w, None)
                .unwrap()
                .into_group(p)
                .unwrap();
            assert!(Head::from_roster(&verified_roster(&joined, &bob_pin).unwrap(), 0) == head);
            Ok(())
        })
        .unwrap();
    let view = View::initial(
        &head,
        &[
            (alice_pin.clone(), MlsRole::Admin),
            (bob_pin.clone(), MlsRole::Member),
        ],
    )
    .unwrap();
    let service = Operator::provision(
        Store::open(&root.join("operator"), *key()).unwrap(),
        operator,
        view.clone(),
        &[
            (alice_pin.clone(), alice.device.fingerprint()),
            (bob_pin.clone(), bob.device.fingerprint()),
        ],
    )
    .unwrap();
    let bind = |installation: Installation, local: MlsPin, vault: Vault| {
        let anchor = Anchor::initial(
            &installation.device,
            operator.fingerprint(),
            &local,
            view.clone(),
            auth,
            service.generation(),
            vault.revision(),
        )
        .unwrap();
        Rc::new(Supervisor {
            installation,
            local,
            anchor: RefCell::new(anchor),
            journal: RefCell::new(Journal {
                writable: true,
                ..Journal::default()
            }),
        })
    };
    let sender = bind(alice, alice_pin, alice_vault);
    let receiver = bind(bob, bob_pin, bob_vault);
    (sender, receiver, service)
}

enum Fault {
    Revoke,
    ReplaceReservation,
}

#[derive(Default)]
struct Journal {
    fault: Option<Fault>,
    writable: bool,
    last_id: u64,
    pending: Option<u64>,
    outgoing: Vec<(u64, Zeroizing<Vec<u8>>)>,
    queued: Option<Zeroizing<Vec<u8>>>,
    incoming: Vec<(MlsPin, u64, Private)>,
    cleared: Vec<u64>,
}

struct Supervisor {
    installation: Installation,
    local: MlsPin,
    anchor: RefCell<Anchor>,
    journal: RefCell<Journal>,
}

// The Session gets only a weak handle. It cannot replace the supervisor
// after a restart or bootstrap an anchor by opening its own vault.
struct Evidence(Weak<Supervisor>);

impl Witness for Evidence {
    fn load(&self) -> Result<Anchor, Error> {
        let supervisor = self.0.upgrade().ok_or(Error::Witness)?;
        Ok(supervisor.anchor.borrow().clone())
    }

    fn replace(&mut self, expected: &Anchor, next: &Anchor) -> Result<(), Error> {
        let supervisor = self.0.upgrade().ok_or(Error::Witness)?;
        let mut anchor = supervisor.anchor.borrow_mut();
        if *anchor != *expected {
            return Err(Error::Witness);
        }
        *anchor = next.clone();
        Ok(())
    }
}

impl Custody for Evidence {
    fn bound(&self, record: &Anchor, device: &Device, local: &MlsPin) -> bool {
        self.0.upgrade().is_some_and(|s| {
            s.local == *local
                && s.installation.device.fingerprint() == device.fingerprint()
                && *s.anchor.borrow() == *record
        })
    }
}

struct Handoffs {
    supervisor: Weak<Supervisor>,
    link: Link,
}

impl Handoffs {
    fn checked(&self, current: &Anchor) -> Rc<Supervisor> {
        let s = self.supervisor.upgrade().unwrap();
        assert!(!current.awaiting_registration() && *s.anchor.borrow() == *current);
        s
    }
}

impl Service for Handoffs {
    fn invitation(&mut self, phase: Phase) -> Result<Private, Refusal> {
        let s = self.supervisor.upgrade().unwrap();
        let registering = matches!(phase, Phase::Register);
        assert_eq!(s.anchor.borrow().awaiting_registration(), registering);
        if registering {
            // The stage transaction has committed. Change only the host
            // decision; the real operator still registers this exact candidate.
            let mut j = s.journal.borrow_mut();
            match j.fault.take() {
                Some(Fault::Revoke) => j.writable = false,
                Some(Fault::ReplaceReservation) => j.pending = Some(j.pending.unwrap() + 1),
                None => {}
            }
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.link.send((s.installation.device.card(), tx)).unwrap();
        Ok(rx.recv_timeout(DEADLINE).unwrap())
    }

    fn policy_time(&self) -> Result<u64, Refusal> {
        Ok(10)
    }
    fn review(&self, _: &Head, _: &Transition) -> Approval {
        Approval::Reject
    }
    fn facts(&self, current: &Anchor) -> Result<Facts, Refusal> {
        let s = self.checked(current);
        let j = s.journal.borrow();
        Ok(Facts {
            writable: j.writable,
            mailbox: Mailbox {
                retry: j.pending,
                queued: j.queued.is_some(),
                inbox: false,
            },
            conditions: GroupConditions {
                credential: Credential::Verified,
                membership: Membership::Current,
                processing: Processing::Ready,
                history: Coverage::Complete,
                connection: Connection::Online,
            },
        })
    }
    fn title(&self, _: &Anchor) -> Result<String, Refusal> {
        Ok("Loopback".into())
    }
    fn label(&self, current: &Anchor, member: &MlsPin) -> Result<String, Refusal> {
        assert!(current.view().role(member).is_some());
        Ok(String::from_utf8(member.identity().to_vec()).unwrap())
    }
    fn reserve_send(&mut self, current: &Anchor, _: &str) -> Result<u64, Refusal> {
        let s = self.checked(current);
        let mut j = s.journal.borrow_mut();
        assert!(j.writable && j.pending.is_none());
        j.last_id += 1;
        j.pending = Some(j.last_id);
        Ok(j.last_id)
    }
    fn next_wire(&mut self, current: &Anchor) -> Result<Option<Zeroizing<Vec<u8>>>, Refusal> {
        Ok(self.checked(current).journal.borrow().queued.clone())
    }
    fn outgoing(&mut self, current: &Anchor, id: u64, wire: &[u8]) -> Result<(), Refusal> {
        let s = self.checked(current);
        let mut j = s.journal.borrow_mut();
        assert!(j.writable && j.pending == Some(id));
        assert!(j.outgoing.iter().all(|(seen, _)| *seen != id));
        j.outgoing.push((id, Zeroizing::new(wire.to_vec())));
        Ok(())
    }
    fn incoming(
        &mut self,
        current: &Anchor,
        from: &MlsPin,
        id: u64,
        body: &str,
    ) -> Result<(), Refusal> {
        let s = self.checked(current);
        let mut j = s.journal.borrow_mut();
        assert!(j.queued.is_some() && current.view().role(from).is_some());
        j.incoming
            .push((from.clone(), id, Zeroizing::new(body.into())));
        Ok(())
    }
    fn cleared(&mut self, current: &Anchor, from: &MlsPin, id: u64) -> Result<(), Refusal> {
        let s = self.checked(current);
        let mut j = s.journal.borrow_mut();
        if *from == s.local {
            assert!(j.outgoing.last().is_some_and(|(sent, _)| *sent == id));
            assert_eq!(j.pending.take(), Some(id));
        } else {
            assert!(
                j.incoming
                    .last()
                    .is_some_and(|(pin, received, _)| pin == from && *received == id)
            );
            assert!(j.queued.take().is_some());
        }
        j.cleared.push(id);
        Ok(())
    }
}

fn execute(session: &mut Session, pin: Option<Pin>, intent: Intent) -> Result<Projection, Refusal> {
    session.execute(
        Request {
            ticket: Ticket { generation: 1, pin },
            intent,
        },
        &|| true,
    )
}

fn open(s: &Rc<Supervisor>, link: &Link) -> (Session, Room) {
    let mut session = Session::new(Provisioned {
        path: s.installation.path.clone(),
        key: s.installation.key.clone(),
        device: s.installation.device.clone(),
        group: GROUP,
        local: s.local.clone(),
        custody: Box::new(Evidence(Rc::downgrade(s))),
        service: Box::new(Handoffs {
            supervisor: Rc::downgrade(s),
            link: link.clone(),
        }),
    });
    let Ok(Projection::Index { saved, .. }) = execute(&mut session, None, Intent::Load) else {
        panic!("registered load failed")
    };
    let Ok(Projection::Room(room)) = execute(&mut session, Some(saved[0].pin), Intent::Resume)
    else {
        panic!("registered resume failed")
    };
    assert!(room.entry.pin.local == *s.local.signing_key() && room.recent.is_empty());
    (session, room)
}

fn deliver(sender: &Supervisor, receiver: &Rc<Supervisor>, link: &Link, id: u64, expected: &str) {
    let sent = sender.journal.borrow();
    let (actual, wire) = sent.outgoing.last().unwrap();
    assert_eq!(*actual, id);
    assert!(sent.pending.is_none() && sent.cleared.last() == Some(&id));
    receiver.journal.borrow_mut().queued = Some(wire.clone());
    let (mut session, room) = open(receiver, link);
    let Ok(Projection::Room(received)) =
        execute(&mut session, Some(room.entry.pin), Intent::Receive)
    else {
        panic!("receiver refused registered ciphertext")
    };
    assert!(
        matches!(&received.recent[..], [line] if line.sender == *sender.local.signing_key()
        && line.body.as_str() == expected && !line.source.unconfirmed)
    );
    let journal = receiver.journal.borrow();
    assert!(journal.queued.is_none() && journal.cleared.last() == Some(&id));
    assert!(
        journal
            .incoming
            .last()
            .is_some_and(|(author, n, text)| *author == sender.local
                && *n == id
                && text.as_str() == expected)
    );
}

#[test]
fn registered_send_restart_and_revocation_before_dispatch() {
    let folder = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let operator = Device::generate().unwrap();
    let (alice, bob, mut service) = provision(folder.path(), &operator);
    std::thread::scope(|scope| {
        let (link, offers) = mpsc::sync_channel::<(String, SyncSender<Private>)>(1);
        scope.spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            while let Ok((card, reply)) = offers.recv() {
                runtime.block_on(async {
                    let listener = service
                        .listen(&operator, Ipv4Addr::LOCALHOST, &card)
                        .await
                        .unwrap();
                    let invitation = listener.invitation();
                    assert!(
                        iarsee_direct::inspect(&invitation)
                            .unwrap()
                            .0
                            .ip()
                            .is_loopback()
                    );
                    reply.send(Zeroizing::new(invitation)).unwrap();
                    tokio::time::timeout(DEADLINE, listener.serve(&mut service))
                        .await
                        .unwrap()
                        .unwrap();
                });
            }
        });
        let (mut session, room) = open(&alice, &link);
        let pin = Some(room.entry.pin);
        let send = |text: &str| Intent::Send(Zeroizing::new(text.into()));
        let Ok(Projection::Room(sent)) = execute(&mut session, pin, send("before restart")) else {
            panic!("registered send failed")
        };
        assert!(matches!(&sent.recent[..], [line] if line.source.unconfirmed));
        drop(session);
        deliver(&alice, &bob, &link, 1, "before restart");

        let (mut session, reopened) = open(&alice, &link);
        assert!(Some(reopened.entry.pin) == pin && reopened.write);
        let before = alice.anchor.borrow().revision();
        alice.journal.borrow_mut().fault = Some(Fault::Revoke);
        assert!(matches!(
            execute(&mut session, pin, send("held until authorized")),
            Err(Refusal::UnknownOutcome)
        ));
        drop(session);
        assert_eq!(alice.anchor.borrow().revision(), before + 1);
        assert!(!alice.anchor.borrow().awaiting_registration());
        let (mut session, revoked) = open(&alice, &link);
        assert!(!revoked.write && revoked.mailbox.unwrap().retry.is_none());
        assert!(matches!(
            execute(&mut session, pin, Intent::Retry(2)),
            Err(Refusal::Denied)
        ));
        drop(session);

        alice.journal.borrow_mut().writable = true;
        let (mut session, authorized) = open(&alice, &link);
        assert_eq!(authorized.mailbox.unwrap().retry, Some(2));
        alice.journal.borrow_mut().fault = Some(Fault::ReplaceReservation);
        assert!(matches!(
            execute(&mut session, pin, Intent::Retry(2)),
            Err(Refusal::UnknownOutcome)
        ));
        drop(session);
        {
            let mut journal = alice.journal.borrow_mut();
            assert_eq!(journal.pending, Some(3));
            assert_eq!(journal.outgoing.len(), 1);
            assert_eq!(journal.cleared, [1]);
            // Supervisor reconciles the disputed ID with its original reservation.
            journal.pending = Some(journal.last_id);
        }
        let (mut session, _) = open(&alice, &link);
        assert!(matches!(
            execute(&mut session, pin, Intent::Retry(2)),
            Ok(Projection::Room(_))
        ));
        drop(session);
        deliver(&alice, &bob, &link, 2, "held until authorized");
        assert_eq!(alice.journal.borrow().last_id, 2);
    });
}
