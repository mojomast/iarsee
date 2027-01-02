# Operating a private mailbox

This experiment serves one directed route. A local supervisor owns the private
input and output pipes, selects the next device and delivers each invitation
privately. The clients use the mailbox library. The operator can stay running
between requests. It opens a socket only when the supervisor requests one.

Build from the repository root with `cargo build --locked --offline -j1
--manifest-path experiments/mailbox/Cargo.toml`. The executable lives in
the experiment's `target/debug` directory unless you override Cargo's target.
For the disposable loopback walkthrough, run:

```text
cargo test --locked --offline -j1 --manifest-path experiments/mailbox/Cargo.toml --test self_host durable_clients_resume_after_service_stop_and_verify_ack_deletion
```

This test stops the CLI with an envelope pending, reopens it, retries the
identical stored envelope, and retrieves it with a separately reopened
recipient. After ACK, another restart checks both queue totals and an
authenticated empty peek. The recipient can still read the protected body.
The test repeats with a fresh one-time MLS package.

## Prepare the route

1. Create a private `DIRECTORY` on local storage outside the repository.
   Restrict its permissions to the operator account. Use one supervisor per
   directory. Give each client a separate private profile. Independently verify
   each device's public TLS card and MLS `Pin` (credential and signing public
   key) with its owner over a trusted channel. Check that each pair belongs
   to the intended role. Keep device private keys and MLS state on the clients.
2. Have the manager generate and retain two distinct random 32-byte keys.
   Start each CLI process's private stdin pipe with exactly 64 raw bytes:
   configuration key first, queue key second, with no separator. Never put
   keys in a terminal, arguments, environment variables, logs or the repository.
3. Run `mailbox init DIRECTORY` once. Immediately after the keys, send a
   bounded JSON object with `version` set to `1` and two objects, `sender`
   and `recipient`. Each contains `card` (a string) and `pin` (the serialized
   MLS `Pin`). `irc_mailbox::registration` builds this bounded JSON from
   the two independently verified card/pin pairs. It supplies no keys and
   performs no identity verification. Close stdin. Initialization stores the
   generated service TLS identity and route in encrypted `config.sqlite` and creates a separately
   encrypted queue in `mailbox.sqlite`. Read the service public card from
   private stdout. Keep the reviewed registration and card separately and
   give both clients a verified copy to pin. Before first publication, have
   each endpoint review and confirm the local binding, peer and service card.

## Supervise a running operator

Start `mailbox run DIRECTORY`. Write the same 64 raw key bytes once, without
a newline. Keep stdin open. Wait for `ready` on stdout. Drain stdout
continuously, including during shutdown. Never tee these pipes into logs,
terminal history, crash reports or monitoring tools. Send one ASCII command
per line (LF or CRLF) and wait for its complete response.

| Command | Private stdout and action |
| --- | --- |
| `sender` | One invitation for the registered sender, then `replied` or `interrupted`. |
| `recipient` | One invitation for the registered recipient, then the same completion status. |
| `health` | `pending=N bytes=N` after applying expiry. Only forward these counts to monitoring. |
| `stop` | Finish the active exchange, print `stopped` and exit. Clean EOF between commands also stops the process. |

Each invitation opens one ephemeral port for one mutually authenticated TLS
session and one operation. Send the invitation only to its intended device.
`replied` includes application refusals. Check the client's authenticated result
before deciding what happened. `interrupted` can follow a committed write.
Never automatically submit a new message or ACK after an interruption.

The listener waits up to 30 seconds for a connection and TLS handshake. Request
and reply I/O each have a 10-second deadline. Allow additional time for local
storage and pipe I/O. An invalid or truncated command ends the process with an
error. On restart, reopen the same directory with the same keys. Never rerun
`init` to recover an existing route.

### Address selection

The default bind is `127.0.0.1`. `mailbox run DIRECTORY --bind IPv4` selects
one local IPv4 interface. Only loopback and RFC1918 addresses are eligible.
Wildcards, public, link-local and IPv6 addresses are refused. Keep the default
unless both server and client transports support private addresses and the
operator has explicitly approved the interface. The walkthrough tests only
loopback. Do not forward the port or expose it to the public internet.

For private addressing, independently review the complete address **including
the new port** for each invitation. Verify the service and guest fingerprints
against the approved route. A client with explicit address support uses
`put_at`, `receive_at`, `prepare_ack_at` and `Acknowledgement::send_at` with
the invitation and reviewed `SocketAddr`. The default client methods remain
loopback-only. If either side lacks that support, stay on loopback.

### Durable delivery and restart

1. Reopen each endpoint with its own keys and independently retained revision.
   Call `verify_route(local, peer, service)` against the reviewed bindings
   before effects. Publish a fresh recipient package and transfer its public
   bytes to the sender over the verified exchange channel.
2. Seal once with a new increasing ID. Request `sender` for `put`. If its
   result is uncertain, reopen the sealed state and request another `sender`
   invitation. Retry only those identical bytes. `AlreadyPending` means the
   same envelope is queued.
3. The supervisor can stop and restart while the recipient is offline, subject
   to expiry. Request `recipient` for `receive`. Require `Accepted` or
   `Recovered` for the expected ID and check the protected receipt. A restart
   in `Opening` requires reviewed replacement with a fresh package. Never
   lower the expected revision or reinstall the interrupted package.
4. Request a fresh `recipient` invitation for `prepare_ack`. It checks the
   entire head against the latest receipt. If it returns an acknowledgement,
   request another `recipient` invitation for `send`. After a lost result,
   repeat the authenticated peek before considering another ACK.
5. Independently compare delivery evidence and confirm sender retirement and
   recipient rotation before the next delivery. If a sealed item never arrived,
   recover the ID and package reference with `retired_publications` and review
   withdrawal with the recipient. Queue disappearance alone authorizes none
   of these changes.

## Alternative: one process per request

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
invitation for the registered device. `listen_on(role, bind)` selects an
explicit `Ipv4Addr` under the same address policy. Pass the invitation
privately and call `serve` once.
Dropping the unused listener cancels it. After dispatch an interrupted reply
may still mean the request committed. Check the queue and the client's durable
receipt before retrying. There is no background listener or automatic retry.

## Retention, limits and recovery

Each route holds up to four envelopes, 8 KiB per envelope and 16 KiB total.
The 300-second lifetime starts at the original successful put. A duplicate
does not refresh it. Downtime counts. Expiry runs on queue access, including
startup and health checks. An idle database can contain expired ciphertext
until the next operation. There is no periodic deletion worker.

ACK removes the matching FIFO head from the active queue. Expiry also removes
heads. An empty queue cannot distinguish those outcomes. The queue remembers
the highest submitted and retired IDs to reject stale submissions. ACK and
expiry leave client receipts and sealed retries intact. Journals and backups
may retain earlier ciphertext. Logical deletion provides no guarantee of
physical erasure. Plan local storage and backup retention separately.
Persistent recipients hold up to four receipts. Explicitly review pruning
older records before reaching capacity; the newest receipt protects ACK
recovery. Sender profiles retain up to 256 retired package references and
refuse further sealing at capacity. Plan fresh provisioning before exhaustion.

Use a separate directory and keys for each direction. The operator can see public device
identities, message IDs, timing and sizes. Clients remain responsible for
sealing messages and verifying the sender. The queue checks framing and
size; it cannot determine whether a client sent valid MLS ciphertext.

Preserve the two databases, journals and their respective keys together
after an interrupted write. An incomplete initialization blocks reuse.
Never run `init` over existing data. Recovery requires opening the same
authenticated files. Restoring an older valid pair may evade detection,
and clock changes can affect expiry. There is no supported migration or
rollback procedure.
