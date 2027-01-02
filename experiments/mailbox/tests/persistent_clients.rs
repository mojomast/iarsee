//! Only public registration data and the published package cross profiles.
use irc_mailbox::{
    client::Failure,
    persistent::{Endpoint, Role, State},
    registration,
};
use ring::rand::{SecureRandom, SystemRandom};
use std::path::Path;

fn key() -> [u8; 32] {
    let mut bytes = [0; 32];
    SystemRandom::new().fill(&mut bytes).unwrap();
    bytes
}

#[test]
fn sequential_profiles_review_publish_and_resume_sealed_delivery() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&root).unwrap();
    let a = tempfile::tempdir_in(&root).unwrap();
    let b = tempfile::tempdir_in(&root).unwrap();
    let (ai, ad, bi, bd) = (key(), key(), key(), key());
    let alice = Endpoint::create(a.path(), &ai, &ad, Role::Sender, "a")
        .unwrap()
        .binding()
        .clone();
    let bob = Endpoint::create(b.path(), &bi, &bd, Role::Recipient, "b")
        .unwrap()
        .binding()
        .clone();
    registration(&alice.card, alice.pin.clone(), &bob.card, bob.pin.clone()).unwrap();
    let service = iarsee_direct::Device::generate().unwrap().card();
    let package = {
        let mut recipient =
            Endpoint::open_existing(b.path(), &bi, &bd, Role::Recipient, None, 1).unwrap();
        assert!(recipient.review(alice.clone(), &alice.card).is_err());
        let review = recipient.review(alice.clone(), &service).unwrap();
        assert!(review.bindings() == (&bob, &alice, service.as_str()));
        drop(review);
        assert_eq!(recipient.state(), Ok(State::Unbound));
        recipient
            .review(alice, &service)
            .unwrap()
            .confirm()
            .unwrap();
        recipient.publish().unwrap()
    };
    let open = |role, service, revision| {
        Endpoint::open_existing(a.path(), &ai, &ad, role, service, revision)
    };
    {
        let mut sender = open(Role::Sender, None, 1).unwrap();
        sender.review(bob, &service).unwrap().confirm().unwrap();
        assert_eq!(sender.publish(), Err(Failure::Route));
        assert_eq!(sender.seal(&package, 0, b"x"), Err(Failure::Invalid));
        sender.seal(&package, 9, b"disposable").unwrap();
    }
    assert!(open(Role::Recipient, Some(&service), 3).is_err());
    assert!(open(Role::Sender, None, 3).is_err());
    assert!(open(Role::Sender, Some(&service), 2).is_err());
    assert!(Endpoint::open_existing(a.path(), &bi, &ad, Role::Sender, Some(&service), 3).is_err());
    assert!(Endpoint::create(a.path(), &ai, &ad, Role::Sender, "a").is_err());
    {
        let mut sender = open(Role::Sender, Some(&service), 3).unwrap();
        assert_eq!(sender.state(), Ok(State::Sealed(9)));
        assert_eq!(sender.seal(&package, 10, b"again"), Err(Failure::Conflict));
    }
    let mut recipient =
        Endpoint::open_existing(b.path(), &bi, &bd, Role::Recipient, Some(&service), 3).unwrap();
    assert_eq!(recipient.state(), Ok(State::Published));
    assert!(recipient.publish().unwrap() == package);
}
