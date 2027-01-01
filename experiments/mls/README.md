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

The fetch step populates Cargo's dependency cache. The test itself uses independent in-memory device providers and passes serialized MLS KeyPackages, Welcomes, Commits, and application ciphertext as byte buffers. Alice starts a three-member group; Bob sends to both peers. With Alice offline, Carol sends to Bob, Bob adds Dana, and Dana sends to both online peers. Carol then removes Dana. The test checks that Dana cannot process an earlier epoch's message on joining or a fresh message after removal, and that the remaining online members still exchange messages. Alice stays on the roster; the test does not verify her reconnect, delayed messages, persistence, or transport.

The expanded test then replays the two missing membership Commits to Alice
and verifies three-way messaging at the new epoch. An in-memory sequencer
chooses one Commit per epoch. Device keys are pinned by the fixture.
Network reconnection, persistent delivery and application history are open.

## Threat model and integration constraints

- **Delivery:** The relay and IRC infrastructure can observe routing, timing, sizes, and potentially membership; they can suppress, delay, reorder, or partition delivery. MLS provides content confidentiality and authenticates senders under valid device bindings. It does not provide availability or hide traffic patterns. Use authenticated transport even for ciphertext. Queue opaque bounded frames and referenced proposals, agree on one accepted Commit per epoch, and make retries idempotent. Only publish the corresponding Welcome after the Commit wins ordering. Stop sending when the local view is stale or forked; test catch-up and conflict handling. Authenticate app context in the MLS payload or AAD and deduplicate authenticated message IDs to handle insider replay.
- **Identity:** Follow the trust model in [`PEERS.md`](../../PEERS.md): verify device keys through out-of-band pairing or an independently verifiable authentication service (AS). Explicitly bind each MLS signing key and credential to the verified device and user, including rotation and revocation. A `BasicCredential` string in this test has no independent identity proof; IRC nick, account tag, hostmask, and channel membership are inadequate proof. Verify the intended identity and signing key on KeyPackage retrieval, all roster bindings on joining, and new or changed credentials on received Commits. Use fresh expiring one-time KeyPackages. A compromised AS can otherwise authorize an impostor; expose device/roster changes to users and preserve out-of-band verification.
- **Authorization:** MLS validates protocol membership and signatures. Every client must enforce an agreed group policy for who can add, remove, or change roles, on local creation and before merging remote staged Commits, including referenced proposals and their authenticated origins. Bind policy and room identity to authenticated group state. Give multiple authorized devices membership-management rights if changes must continue with the creator offline. A current member or a compromised endpoint can read and redistribute plaintext, and a malicious insider can try to fragment the group. TLS and IRC channel permissions are separate controls.
- **Recovery and at-rest storage:** Use a versioned authenticated local store, with wrapping keys kept separately in platform-protected storage. Persist group/ratchet, delivery cursor, and outbound transitions with crash consistency and rollback protection; authenticated encryption alone cannot detect restoration of an older valid snapshot. Keep signing keys device-local; exclude secrets and plaintext from logs, crash reports, and ordinary sync/backup. Minimize retained past-epoch secrets and account for journals and backup copies when deleting them. Forward secrecy depends on deleting old secrets; post-compromise security requires fresh uncompromised entropy reaching the group after the adversary loses access, and signing-key compromise requires revocation and replacement. Recover a lost or suspect device by re-pairing, revoking/removing the old leaf and admitting a new leaf with fresh keys. Rejoining provides no automatic history or access to messages missed during state loss; restoring stale live MLS state risks rollback and ratchet reuse. If all authorized state is lost, create a new group. History backup, if ever offered, needs its own explicit threat model and retention rules.

**Next task:** build a standalone local delivery/persistence harness with authenticated device-key bindings and a single accepted Commit per epoch. Exercise an offline creator catching up, competing Commits, crash/restart, stale snapshot refusal, and lost-device removal/rejoin before connecting MLS to IRC or desktop code.

Primary references: [RFC 9420 §§5, 10, 12, 14–16](https://www.rfc-editor.org/rfc/rfc9420.html), [RFC 9750 §§4–6, 8](https://www.rfc-editor.org/rfc/rfc9750.html), the OpenMLS book on [credential validation](https://book.openmls.tech/user_manual/credential_validation.html), [staged message processing](https://book.openmls.tech/user_manual/processing.html), and [storage](https://book.openmls.tech/user_manual/persistence.html), and the OWASP [Cryptographic Storage Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/Cryptographic_Storage_Cheat_Sheet.html).
