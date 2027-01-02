mod mls;
mod queue;
mod service;
mod transport;

use mls::Device;
use queue::{Mailbox, Status};

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if !args.is_empty() {
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "Could not start mailbox runtime.")
            .and_then(|rt| rt.block_on(service::run(&args)));
        if let Err(reason) = result {
            eprintln!("{reason}");
            std::process::exit(1);
        }
        return;
    }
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
