# MLS feasibility for private group messaging

**Recommendation: prototype with OpenMLS.** Use MLS 1.0 for group encryption, an explicitly authenticated device directory or pairing mechanism for identities, and a delivery service that can queue messages and serialize Commits. Treat this experiment as evidence that the library API can support the flow; production readiness depends on the identity, delivery, and storage work below.

| RFC 9420 implementation | Selection considerations |
| --- | --- |
| [OpenMLS](https://book.openmls.tech/) | Maintained by Phoenix R&D and CE Labs. Documented `MlsGroup` flows, pluggable crypto/storage, and upstream CI tests for Windows MSVC, Linux and macOS. This experiment pins `0.10.0` with its RustCrypto provider and uses MLS cipher suite 1 (the mandatory-to-implement suite). |
| [mls-rs](https://github.com/awslabs/mls-rs) | AWS Labs implementation with a client-oriented API, identity-provider hooks, X.509 support, and memory/SQLite storage. OpenSSL and AWS-LC are listed with stable X.509 support; RustCrypto X.509 is labeled experimental. The repository reports RFC conformance testing and says there has been no full third-party security audit. Worth reevaluating if its identity interfaces or providers better fit deployment. This experiment does not establish interop. |

The [OpenMLS advisories](https://github.com/openmls/openmls/security/advisories) include tag-validation (`GHSA-8x3w-qj7j-gqhf`), persistence (`GHSA-qr9h-x63w-vqfm`), decoding (`GHSA-gc79-23g3-8g52`, `GHSA-w62v-gv48-63rh`, `GHSA-rrmv-c79f-cf5r`), membership (`GHSA-94v4-rg25-x625`), and receive-state issues (`GHSA-p276-g3f3-wwgh`). The pinned release is beyond the affected version ranges published for those entries. Check advisories for the full locked dependency graph before any integration and define an update and state-migration policy.

## Run the experiment

From the repository root:

```sh
cargo fetch --locked --manifest-path experiments/mls/Cargo.toml
cargo test --offline --locked -j 1 --manifest-path experiments/mls/Cargo.toml
```

The fetch step populates Cargo's dependency cache. Tests pass serialized MLS KeyPackages, Welcomes, Commits and application ciphertext between independent device providers. All names are synthetic. The fixture supplies preverified credential and public signing key pairs.

- **Offline creator:** Alice starts a three-member group. Bob adds Dana while Alice is offline; Carol discards a competing Commit and later removes Dana. Dana cannot read messages from before admission or after removal. Alice replays both ordered Commits, compares her roster and epoch authenticator with both peers and resumes three-way messaging.
- **Lost creator:** Bob removes Alice. Carol admits a freshly paired device with the same label and a new key. The replacement cannot read the intervening message. The lost device cannot read a fresh reply. A stale sender pin, a delayed prior-epoch frame and a duplicate application ciphertext are rejected.
- **Sender validation:** OpenMLS processes messages before the fixture checks the authenticated sender against the current leaf and expected pin. The fixture only accepts current-epoch private application messages. A valid signature alone cannot authorize a changed signing key or a Commit from a superseded sender.

## Returning creator and missing chat

Run `cargo test --offline --locked -j1 --manifest-path experiments/mls/Cargo.toml --test group journey::catch_up::`.
[Three integration tests](tests/group/catch_up.rs) feed real MLS ciphertext
through the [room coordinator](../../crates/room-core/src/catch_up.rs).
Alice learns about a gap from a dependent message. After a timeout an
authorized peer supplies Bob's missing ciphertext. The receiver verifies
the original author and position and applies reversed replies in sequence.
Revocation discards buffered work. A wrong author or position stops the
session. The restored transcript rejects replay.

The fixture supplies pins, current authorization, history sources, timing
and the target. A successful scheduler commit here means in-memory
acceptance. A subsequent clean checkpoint tests restoration separately.
There is no atomic transaction covering the live ratchet and scheduler.
The relay revocation case moves actual ciphertext over pinned loopback TLS.
It invalidates both buffered and outstanding work before allowing a new
source. Transport identity does not authorize group membership.

The [membership checkpoint](src/membership/checkpoint.rs) stores bounded
role history at a clean boundary. Its bytes are confidential. A host must
protect them and independently verify the current roster, epoch, pins, roles
and policy revision before restoring. Outstanding invitations and decisions
are invalidated. This codec cannot establish freshness or restart a ratchet.

## Live roster and reviewed policy

The native experiment uses the pinned OpenMLS library in `active::verified_roster`.
It requires a settled, active suite-1 group, the expected local leaf and a
bounded roster. `active::reconcile_active` also checks the intended group
and requires a host `ReviewedAuthority` observation. The observation includes
the exact confidential checkpoint bytes, protected record revision, current
policy head, local device and all approved roles. A revision and roster alone
cannot distinguish divergent policy records.

Keep the observation independent of the candidate read. The host must prevent
concurrent changes, maintain freshness and establish an authenticated order
for catch-up. A refusal stops recovery. Successful reconciliation restores
membership policy only; it cannot resume interrupted MLS operations.

## Native restart experiment

`tests/group/restart.rs` simulates a clean device restart inside one test process. Alice saves a checkpoint and drops her group, signing key and provider before Bob and Carol change membership. She reopens the database, loads a fresh provider, replays the two Commits and restarts again before sending. A separate same-epoch test verifies that a consumed ciphertext stays consumed and the next send succeeds at a peer that saw the previous send.

The fixture uses one disposable group per provider and one writer. It stores the signer with `SignatureKeyPair::store` and snapshots the public [MemoryStorage entries](https://docs.rs/openmls_memory_storage/0.7.0/openmls_memory_storage/struct.MemoryStorage.html) as opaque byte pairs. This test-only format depends on the locked versions. A single versioned payload includes the group ID and Commit cursor (the source epoch of the next Commit). [`iarsee-private-store`](../../crates/private-store) encrypts and authenticates it in a temporary SQLite file with a random, separately held test key. Recovery uses `open_existing`, `MlsGroup::load` and `SignatureKeyPair::read`. It checks the cursor against the loaded epoch, the expected group and local device, and all roster pins. Removed members and unresolved proposals or Commits are ineligible for checkpointing.

**No rollback protection.** A one-use, in-memory witness holds the expected revision and SHA-256 digest of the exact snapshot. Recovery consumes the witness even on failure. Tests reject a restored older database from the same epoch, divergent or missing witness, missing file, wrong key, inconsistent cursor, wrong device/group and a changed peer pin. The witness and key do not survive process loss; restoring them alongside the file could also restore stale state. The caller must stop on failure and re-pair. Keep live MLS state out of this store.

The sequencer and pins stay in memory. The caller enforces catch-up before sending. There is no crash-safe outbox, persistence of each ratchet transition, durable freshness service, key vault, secure deletion guarantee, history recovery or network transport. OpenMLS trusts its storage provider; the fixture assumes a trusted writer and cannot check every internal invariant. The snapshot buffers are cleared on drop, but provider entries and temporary copies may retain secrets.

## Three-person workspace journey

`cargo test --manifest-path experiments/mls/Cargo.toml --locked --test group journey`
runs a scripted test with three separate devices inside one process. After
fixture pairing, each application transfer opens a new pinned TLS 1.3 loopback
connection. The inner MLS message authenticates the original author even when
Charlie forwards it. Alice, Bob and Charlie exchange chat and draw, including
simultaneous writes to one pixel. Bob drops out first, then Alice. Bob returns
to Charlie and Alice later catches up. The assertions compare the transcript
and the full board registers. A fresh launcher imports Alice's template with
blank data, new identity, default preferences and independent reviews.

Each clean exit consumes the device and writes a single encrypted snapshot
including TLS identity, MLS state, a separately sealed launcher and a bounded
history of accepted chat and edits. Every live edit projects the winning
pixel into that participant's launcher. Restoration checks a fresh local
app review, replays history under current fixture permissions and compares
all 256 pixels. Divergence or missing approval for historical edits fails
the combined restore. The operator holds the verified pins, actor mapping,
scope, test keys and one-use witness outside the snapshot.
The fixture supplies missed ciphertext. There is no automatic retrieval,
production group UI, crash recovery or separate OS profile. It uses
no account, IRC, discovery or external service. The contention test separately
exercises a losing invitation and a winning removal with a trusted sequencer.

### Native child process regression

```sh
cargo test --offline --locked -j1 --manifest-path experiments/mls/Cargo.toml --test group journey::process::
```

Alice, Bob and Charlie each send one chat line. The original parent suspends
Bob, then Alice sends two more lines in the same epoch. The first child
restores Bob, verifies the roster and three-line transcript, authenticates
Alice's question and encrypts Bob's reply. It consumes Bob again, returning
the reply and a fresh five-line checkpoint to its own test driver. This
creates a new encrypted database with new keys and a new one-use witness.

The first child launches a second child and hands it the new checkpoint.
The second child verifies the five lines and progress, rejects a replay of
Alice's question through OpenMLS, applies her follow-up and sends Bob's
next reply. The original Alice and Charlie authenticate both replies. Charlie
holds the first reply until he receives the question. All three agree on
seven ordered lines and per-author counts of 3, 3 and 1.

Each restore checks all three pins and requires a fresh local app review.
Alice's original board write grant lapses at the first restore. The first
child explicitly approves only Bob at generation 2. The second child checks
that no grant is active and that the minimum generations are 2, 2 and 3.
The separate `failed_application_restore_consumes_the_witness` test uses
a disposable checkpoint: a wrong-device attempt leaves no witness for a
subsequent attempt with the correct device.

**Parent-held state:** The original parent keeps both peers live, their
verified roster and Alice's pending ciphertexts. Each launching process
keeps its temporary directory alive for cleanup and passes the revision,
digest, fixture metadata, store and launcher keys and ciphertexts through
private stdin. Only the encrypted checkpoints go on disk. Each handoff
consumes the sending handle. Only reply ciphertexts travel back, accepted
after successful child exit. An ambiguous transfer stops the test.

**Interrupted reply:** `interrupted_reply_is_withheld_and_surviving_peers_continue`
uses the same restore and reply path. As a test-only fault, the child writes
and flushes Bob's real MLS reply early to the private pipe, then exits with
code 73 before the second suspension. The test requires that exact exit code
and 1–16,384 bytes of output. The parent discards the bytes before decoding
and reports only the failure. It has no remaining authority to reopen Bob.
Alice and Charlie exchange fresh messages in the original group and agree on
seven lines, including only Bob's initial line. Bob remains on the roster.

Child exit and pipe completion share a deadline (30 seconds for the nested
handoff, 15 seconds otherwise). Timeout triggers a best-effort stop of a
running direct child with up to one more second for cleanup. A timeout or
pipe error fails the regression.

These trusted processes share an OS profile and filesystem and use no
sockets. Each launching process stays alive while its child runs. The test
covers publication by the fixture, with no durable outbox or recovery marker.
Parent loss, independent freshness, crash-safe delivery and recovery of
Bob's interrupted state remain open.

### Transcript and application checks

`journey::transcript` tests concurrent chat under one fixed, verified
three-member roster. Each line records the author's observed message counts.
Only lines with complete dependencies appear. Concurrent ties use the roster
order. A receiver gets the second line first, suspends, resumes with composition
paused and obtains the first line through another member. All devices then
show the same transcript. Recovery checks progress against history; the
checkpoint still relies on the operator's freshness witness.

The fixture reserves space for missing predecessors within both the 128-line
chat limit and the 256-entry combined history. Restoration rejects a checkpoint
that cannot accommodate the missing lines. A missing or inconsistent
dependency can block further chat. Conflicting versions of a sender's line
are rejected locally; there is no reconciliation of differing first arrivals.
The test assumes consistent sender histories and does not cover roster changes
while lines are held.

**Failed receives:** Once OpenMLS successfully processes a message, the
participant stays in `NeedsNewSession` unless sender and application checks
succeed. A capacity rejection at this point, malformed content, a denied edit
or conflicting chat history leaves MLS ahead of accepted history. The first
failure reports its cause. Further receives, sends, forwarding and suspension
are blocked. Discard that participant and start a fresh, independently trusted
session. Never restore a prior snapshot or retry consumed ciphertext to repair
the gap. The fixture has no in-place recovery or durable failure marker.
An authorized sender can therefore force a receiver to stop.

Local validation failures before sending, preflight rejections and ciphertext
duplicates rejected by OpenMLS leave the participant usable. A newly encrypted
byte-for-byte copy of an accepted chat line from the same authenticated author
is reported as a duplicate without appending history or stopping the session.
The guard covers successful MLS processing; it makes no guarantee about
provider state after an internal MLS error or a crash.

`journey::poll` connects the public `iarsee_sdk::shared` poll to the same
authenticated transport in a separate test. A trusted fixture orders three
votes. One receiver sees a gap, pauses proposals, replays the missing effect
and converges. Revocation also stops a verified withdrawal awaiting application.
The same receive guard covers vote decoding and authorization at collection.
Later sequencing and revocation checks run separately on the volatile replica.
The participant pseudonyms are specific to the poll;
its data and grants never enter the desktop or an IRC plugin.

## Threat model and integration constraints

- **Delivery:** The relay and IRC infrastructure can observe routing, timing, sizes, and potentially membership; they can suppress, delay, reorder, or partition delivery. MLS provides content confidentiality and authenticates senders under valid device bindings. It does not provide availability or hide traffic patterns. Use authenticated transport even for ciphertext. Queue opaque bounded frames and referenced proposals, agree on one accepted Commit per epoch, and make retries idempotent. Only publish the corresponding Welcome after the Commit wins ordering. Stop sending when the local view is stale or forked; test catch-up and conflict handling. Authenticate app context in the MLS payload or AAD and deduplicate authenticated message IDs to handle insider replay.
- **Identity:** Follow the trust model in [`PEERS.md`](../../PEERS.md): verify device keys through out-of-band pairing or an independently verifiable authentication service (AS). Explicitly bind each MLS signing key and credential to the verified device and user, including rotation and revocation. A `BasicCredential` string in this test has no independent identity proof; IRC nick, account tag, hostmask, and channel membership are inadequate proof. Verify the intended identity and signing key on KeyPackage retrieval, all roster bindings on joining, and new or changed credentials on received Commits. Use fresh expiring one-time KeyPackages. A compromised AS can otherwise authorize an impostor; expose device/roster changes to users and preserve out-of-band verification.
- **Authorization:** MLS validates protocol membership and signatures. Every client must enforce an agreed group policy for who can add, remove, or change roles, on local creation and before merging remote staged Commits, including referenced proposals and their authenticated origins. Bind policy and room identity to authenticated group state. Give multiple authorized devices membership-management rights if changes must continue with the creator offline. A current member or a compromised endpoint can read and redistribute plaintext, and a malicious insider can try to fragment the group. TLS and IRC channel permissions are separate controls.
- **Recovery and at-rest storage:** Use a versioned authenticated local store, with wrapping keys kept separately in platform-protected storage. Persist group/ratchet, delivery cursor, and outbound transitions with crash consistency and rollback protection; authenticated encryption alone cannot detect restoration of an older valid snapshot. Keep signing keys device-local; exclude secrets and plaintext from logs, crash reports, and ordinary sync/backup. Minimize retained past-epoch secrets and account for journals and backup copies when deleting them. Forward secrecy depends on deleting old secrets; post-compromise security requires fresh uncompromised entropy reaching the group after the adversary loses access, and signing-key compromise requires revocation and replacement. Recover a lost or suspect device by re-pairing, revoking/removing the old leaf and admitting a new leaf with fresh keys. Rejoining provides no automatic history or access to messages missed during state loss; restoring stale live MLS state risks rollback and ratchet reuse. If all authorized state is lost, create a new group. History backup, if ever offered, needs its own explicit threat model and retention rules.

**Next task:** test interruption between ratchet advancement, durable outbound storage and delivery. Define an independently durable freshness check and fail-closed recovery before using live device state.

Primary references: [RFC 9420 §§5, 10, 12, 14–16](https://www.rfc-editor.org/rfc/rfc9420.html), [RFC 9750 §§4–6, 8](https://www.rfc-editor.org/rfc/rfc9750.html), the OpenMLS book on [credential validation](https://book.openmls.tech/user_manual/credential_validation.html), [staged message processing](https://book.openmls.tech/user_manual/processing.html), and [storage](https://book.openmls.tech/user_manual/persistence.html), and the OWASP [Cryptographic Storage Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/Cryptographic_Storage_Cheat_Sheet.html).
