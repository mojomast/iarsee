//! Experimental one-operation mailbox. Loopback by default; no automatic connections.
pub mod client;
mod mls;
pub mod persistent;
mod queue;
mod receipt;
mod service;
mod transport;

pub use service::{Listener, Operator, Role, registration};
pub use transport::supported_destination;

use mls::Device;
use queue::{Mailbox, Status};

/// CLI entry point. Reads private provisioning inputs from standard input.
pub async fn run_service(args: &[String]) -> Result<(), &'static str> {
    service::run(args).await
}

/// Run the original in-memory demonstration with disposable identities.
pub fn demo() {
    let alice = Device::new("alice");
    let bob = Device::new("bob");
    // Fixture pairing: exchange verified public pins before either goes offline.
    let sender = alice.pin();
    let recipient = bob.pin();
    let mut mailbox = Mailbox::new(sender.clone(), recipient.clone());
    let package = bob.publish().expect("publish recipient KeyPackage");
    println!("Bob offline with one KeyPackage published");

    const TEXT: &[u8] = b"See you tomorrow";
    {
        let envelope = alice.seal(&recipient, &package, 1, TEXT).expect("encrypt");
        assert_eq!(mailbox.put(alice.caller(), &envelope), Ok(Status::Stored));
        assert_eq!(
            mailbox.put(alice.caller(), &envelope),
            Ok(Status::AlreadyPending)
        );
        println!("Queued id=1 ({} bytes); retry suppressed", envelope.size());
    }
    drop(alice);
    println!("Alice offline; sender state dropped");
    mailbox.advance(60).unwrap();

    let head = mailbox.peek(bob.caller()).unwrap().expect("pending item");
    let plaintext = bob.open(&sender, head).expect("authenticate and decrypt");
    assert_eq!(plaintext, TEXT);
    let accepted_id = head.id;
    println!("Bob online at +60s; verified Alice and recovered the message");

    // First ACK lost before submission: keep the accepted ID, skip reopening.
    let retry = mailbox.peek(bob.caller()).unwrap().unwrap();
    assert_eq!(retry.id, accepted_id);
    mailbox.ack(bob.caller(), accepted_id).unwrap();
    assert!(mailbox.peek(bob.caller()).unwrap().is_none());
    println!("Retried ACK; mailbox empty");
}

#[cfg(test)]
mod operations;
#[cfg(test)]
mod service_tests;
#[cfg(test)]
mod tests;
