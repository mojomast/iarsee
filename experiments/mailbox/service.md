# One-shot loopback mailbox

This experiment serves one sender-to-recipient route on the same machine.
The test harness uses real MLS messages and disposable identities. There is
no end-user CLI client yet. Supply your own credential manager to launch the
commands below and connect their private pipes.

Build from the repository root with `cargo build --locked --offline -j1
--manifest-path experiments/mailbox/Cargo.toml`. The executable lives in
the experiment's `target/debug` directory unless you override Cargo's target.
For a disposable demonstration run `cargo test --locked --offline -j1
--manifest-path experiments/mailbox/Cargo.toml service_tests::delivery_across_one_shot_service_restarts`.

## Prepare the route

1. Choose a private `DIRECTORY` outside the repository. Independently verify
   each device's public TLS card and MLS `Pin` (credential and signing public
   key) with its owner over a trusted channel. Check that each pair belongs
   to the intended role. Keep device private keys and MLS state on the clients.
2. Have the manager generate and retain two distinct random 32-byte keys.
   Start every command's private stdin pipe with exactly 64 raw bytes:
   configuration key first, queue key second, with no separator. Never put
   keys in a terminal, arguments, environment variables, logs or the repository.
3. Run `mailbox init DIRECTORY` once. Immediately after the keys, send a
   bounded JSON object with `version` set to `1` and two objects, `sender`
   and `recipient`. Each contains `card` (a string) and `pin` (the serialized
   MLS `Pin`). `irc_mailbox::registration` builds this bounded JSON from
   the two independently verified card/pin pairs. It supplies no keys and
   performs no identity verification. Close stdin. Initialization stores the generated service TLS
   identity and route in encrypted `config.sqlite` and creates a separately
   encrypted queue in `mailbox.sqlite`. Capture the service public card from
   a private stdout pipe. Give both clients a verified copy to pin.

## Exchange one message

For `serve` and `health`, send the same 64 bytes and close stdin immediately.
Each `serve` writes a single-use invitation to a private stdout pipe. Pass it
only to the selected client, which checks both device and service fingerprints
before connecting. The listener waits up to 30 seconds. The process handles
one request and exits. Start a fresh process for each step or retry.

1. `mailbox serve DIRECTORY sender` — the sender submits an MLS envelope
   with `Put`. For a lost reply, retry only the identical ID and bytes.
2. `mailbox serve DIRECTORY recipient` — the recipient uses `Peek` to fetch
   the oldest pending envelope, then authenticates and durably saves it.
3. `mailbox serve DIRECTORY recipient` — after verifying the saved record,
   the recipient sends `Ack` for that head ID. If the reply is lost, peek
   again and compare the ID and exact envelope before retrying an ACK.

`mailbox health DIRECTORY` reports only the pending count and total wire
bytes. It applies expiry using the system clock, even after downtime. Items
expire after 300 seconds. An empty queue alone cannot confirm delivery.

## Embedded operator

Run `Operator` on a dedicated worker with a private directory and independent
configuration and queue keys. `Operator::provision` creates the same stores
as the CLI and returns the public service card. Retain the reviewed route and
card separately. `Operator::open_existing` compares both before applying expiry
or opening the queue. An identity mismatch requires fresh verification.

Opening or checking `health` starts no network activity. After local approval,
`listen(Role::Sender)` or `listen(Role::Recipient)` creates one loopback
invitation for the registered device. Pass it privately and call `serve` once.
Dropping the unused listener cancels it. After dispatch an interrupted reply
may still mean the request committed. Check the queue and the client's durable
receipt before retrying. There is no background listener or automatic retry.

## Limits and recovery

Each route holds up to four envelopes, 8 KiB per envelope and 16 KiB total.
The process exits after replying or timing out. Close the input pipe after
provisioning and bound process lifetime in the supervisor. Use a separate
directory and keys for each direction. The operator can see public device
identities, message IDs, timing and sizes. Clients remain responsible for
sealing messages and verifying the sender. The queue checks framing and
size; it cannot determine whether a client sent valid MLS ciphertext.

Preserve the two databases, journals and their respective keys together
after an interrupted write. An incomplete initialization blocks reuse.
Never run `init` over existing data. Recovery requires opening the same
authenticated files. Restoring an older valid pair may evade detection,
and clock changes can affect expiry. There is no supported migration or
rollback procedure. The service test retains client providers and private
KeyPackage state in the parent. Desktop delivery stays separate.
