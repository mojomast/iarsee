//! Ordered rows preserve proposal and leaf insertion order. The primary key
//! is (kind, owner, slot); leaves alone allow repeated keys. JSON encodes
//! individual trait entities, never provider internals or private key labels.
use super::{Error, MAX_SNAPSHOT_BYTES};
use openmls_traits::storage::{StorageProvider, traits::*};
use serde::{
    Deserialize, Serialize,
    de::{DeserializeOwned, IgnoredAny},
};
use std::{
    collections::HashSet,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use zeroize::Zeroize;

// Deliberately pin the trait schema. A new upstream version needs review.
const V: u16 = 1;
const MAX_ROWS: usize = 4096;

#[derive(Clone, Copy, Serialize, Deserialize, Eq, PartialEq, Hash)]
enum Kind {
    Config,
    Tree,
    Context,
    Interim,
    Confirmation,
    State,
    Messages,
    Resumption,
    Index,
    Secrets,
    Signature,
    Encryption,
    Package,
    Psk,
    Epoch,
    Proposal,
    Leaf,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Row {
    kind: Kind,
    owner: String,
    slot: String,
    value: String,
}

impl Drop for Row {
    fn drop(&mut self) {
        self.owner.zeroize();
        self.slot.zeroize();
        self.value.zeroize();
    }
}

fn parse<T: DeserializeOwned>(s: &str) -> Result<T, Error> {
    serde_json::from_str(s).map_err(|_| Error::Invalid)
}

fn encode<T: Serialize + ?Sized>(v: &T) -> Result<String, Error> {
    serde_json::to_string(v).map_err(|_| Error::Invalid)
}

pub struct Storage {
    rows: Mutex<Vec<Row>>,
    failed: AtomicBool,
}

impl Storage {
    pub(super) fn load(rows: Vec<Row>) -> Result<Self, Error> {
        if rows.len() > MAX_ROWS {
            return Err(Error::TooLarge);
        }
        let mut keys = HashSet::new();
        for row in &rows {
            parse::<IgnoredAny>(&row.owner)?;
            parse::<IgnoredAny>(&row.value)?;
            match row.kind {
                Kind::Epoch => {
                    parse::<(IgnoredAny, u32)>(&row.slot)?;
                }
                Kind::Proposal => {
                    parse::<IgnoredAny>(&row.slot)?;
                }
                _ if !row.slot.is_empty() => return Err(Error::Invalid),
                _ => {}
            }
            if row.kind != Kind::Leaf && !keys.insert((row.kind, &row.owner, &row.slot)) {
                return Err(Error::Invalid);
            }
        }
        Ok(Self {
            rows: Mutex::new(rows),
            failed: AtomicBool::new(false),
        })
    }

    pub(super) fn finish(self) -> Result<Vec<Row>, Error> {
        if self.failed.into_inner() {
            return Err(Error::Invalid);
        }
        self.rows.into_inner().map_err(|_| Error::Invalid)
    }

    // A swallowed storage error must never turn into a partial commit.
    fn access<T>(&self, f: impl FnOnce(&mut Vec<Row>) -> Result<T, Error>) -> Result<T, Error> {
        let mut rows = self.rows.lock().map_err(|_| Error::Invalid)?;
        if self.failed.load(Ordering::Relaxed) {
            return Err(Error::Invalid);
        }
        f(&mut rows).inspect_err(|_| self.failed.store(true, Ordering::Relaxed))
    }

    fn put(
        &self,
        kind: Kind,
        key: &impl Serialize,
        slot: Option<String>,
        value: &(impl Serialize + ?Sized),
    ) -> Result<(), Error> {
        self.access(|rows| {
            let row = Row {
                kind,
                owner: encode(key)?,
                slot: slot.unwrap_or_default(),
                value: encode(value)?,
            };
            let existing = rows.iter().position(|r| {
                kind != Kind::Leaf && r.kind == kind && r.owner == row.owner && r.slot == row.slot
            });
            if let Some(i) = existing {
                rows[i] = row;
            } else {
                rows.push(row);
            }
            if rows.len() > MAX_ROWS
                || rows
                    .iter()
                    .map(|r| r.owner.len() + r.slot.len() + r.value.len())
                    .sum::<usize>()
                    > MAX_SNAPSHOT_BYTES
            {
                return Err(Error::TooLarge);
            }
            Ok(())
        })
    }

    fn get<T: DeserializeOwned>(
        &self,
        kind: Kind,
        key: &impl Serialize,
        slot: &str,
    ) -> Result<Option<T>, Error> {
        self.access(|rows| {
            let owner = encode(key)?;
            rows.iter()
                .find(|r| r.kind == kind && r.owner == owner && r.slot == slot)
                .map(|r| parse(&r.value))
                .transpose()
        })
    }

    fn list<T>(
        &self,
        kind: Kind,
        key: &impl Serialize,
        decode: impl Fn(&Row) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        self.access(|rows| {
            let owner = encode(key)?;
            rows.iter()
                .filter(|r| r.kind == kind && r.owner == owner)
                .map(decode)
                .collect()
        })
    }

    fn remove(&self, kind: Kind, key: &impl Serialize, slot: Option<String>) -> Result<(), Error> {
        self.access(|rows| {
            let owner = encode(key)?;
            rows.retain(|r| {
                !(r.kind == kind && r.owner == owner && slot.as_ref().is_none_or(|s| *s == r.slot))
            });
            Ok(())
        })
    }

    fn slot(&self, value: &impl Serialize) -> Result<String, Error> {
        self.access(|_| encode(value))
    }
}

// OpenMLS declares some getter type parameters in reverse order.
macro_rules! scalar {
    ($kind:ident, $key:ident, $value:ident, $write:ident, $read:ident, $delete:ident, $a:ident, $b:ident) => {
        fn $write<K: $key<V>, T: $value<V>>(&self, key: &K, value: &T) -> Result<(), Error> {
            self.put(Kind::$kind, key, None, value)
        }
        fn $read<
            $a: openmls_traits::storage::traits::$a<V>,
            $b: openmls_traits::storage::traits::$b<V>,
        >(
            &self,
            key: &$key,
        ) -> Result<Option<$value>, Error> {
            self.get(Kind::$kind, key, "")
        }
        fn $delete<K: $key<V>>(&self, key: &K) -> Result<(), Error> {
            self.remove(Kind::$kind, key, None)
        }
    };
    ($kind:ident, $key:ident, $value:ident, $write:ident, $read:ident, $delete:ident) => {
        scalar!($kind, $key, $value, $write, $read, $delete, $key, $value);
    };
}

impl StorageProvider<V> for Storage {
    type Error = Error;
    scalar!(
        Config,
        GroupId,
        MlsGroupJoinConfig,
        write_mls_join_config,
        mls_group_join_config,
        delete_group_config
    );
    scalar!(Tree, GroupId, TreeSync, write_tree, tree, delete_tree);
    scalar!(
        Context,
        GroupId,
        GroupContext,
        write_context,
        group_context,
        delete_context
    );
    scalar!(
        Interim,
        GroupId,
        InterimTranscriptHash,
        write_interim_transcript_hash,
        interim_transcript_hash,
        delete_interim_transcript_hash
    );
    scalar!(
        Confirmation,
        GroupId,
        ConfirmationTag,
        write_confirmation_tag,
        confirmation_tag,
        delete_confirmation_tag
    );
    scalar!(
        Messages,
        GroupId,
        MessageSecrets,
        write_message_secrets,
        message_secrets,
        delete_message_secrets
    );
    scalar!(
        Resumption,
        GroupId,
        ResumptionPskStore,
        write_resumption_psk_store,
        resumption_psk_store,
        delete_all_resumption_psk_secrets
    );
    scalar!(
        Index,
        GroupId,
        LeafNodeIndex,
        write_own_leaf_index,
        own_leaf_index,
        delete_own_leaf_index
    );
    scalar!(
        Secrets,
        GroupId,
        GroupEpochSecrets,
        write_group_epoch_secrets,
        group_epoch_secrets,
        delete_group_epoch_secrets
    );
    scalar!(
        Signature,
        SignaturePublicKey,
        SignatureKeyPair,
        write_signature_key_pair,
        signature_key_pair,
        delete_signature_key_pair
    );
    scalar!(
        Package,
        HashReference,
        KeyPackage,
        write_key_package,
        key_package,
        delete_key_package
    );
    scalar!(
        Encryption,
        EncryptionKey,
        HpkeKeyPair,
        write_encryption_key_pair,
        encryption_key_pair,
        delete_encryption_key_pair,
        HpkeKeyPair,
        EncryptionKey
    );
    scalar!(
        Psk, PskId, PskBundle, write_psk, psk, delete_psk, PskBundle, PskId
    );

    fn write_group_state<T: GroupState<V>, G: GroupId<V>>(
        &self,
        id: &G,
        state: &T,
    ) -> Result<(), Error> {
        self.put(Kind::State, id, None, state)
    }
    fn group_state<T: GroupState<V>, G: GroupId<V>>(&self, id: &G) -> Result<Option<T>, Error> {
        self.get(Kind::State, id, "")
    }
    fn delete_group_state<G: GroupId<V>>(&self, id: &G) -> Result<(), Error> {
        self.remove(Kind::State, id, None)
    }
    fn append_own_leaf_node<G: GroupId<V>, L: LeafNode<V>>(
        &self,
        id: &G,
        leaf: &L,
    ) -> Result<(), Error> {
        self.put(Kind::Leaf, id, None, leaf)
    }
    fn own_leaf_nodes<G: GroupId<V>, L: LeafNode<V>>(&self, id: &G) -> Result<Vec<L>, Error> {
        self.list(Kind::Leaf, id, |r| parse(&r.value))
    }
    fn delete_own_leaf_nodes<G: GroupId<V>>(&self, id: &G) -> Result<(), Error> {
        self.remove(Kind::Leaf, id, None)
    }
    fn queue_proposal<G: GroupId<V>, R: ProposalRef<V>, Q: QueuedProposal<V>>(
        &self,
        id: &G,
        reference: &R,
        proposal: &Q,
    ) -> Result<(), Error> {
        self.put(Kind::Proposal, id, Some(self.slot(reference)?), proposal)
    }
    fn queued_proposal_refs<G: GroupId<V>, R: ProposalRef<V>>(
        &self,
        id: &G,
    ) -> Result<Vec<R>, Error> {
        self.list(Kind::Proposal, id, |r| parse(&r.slot))
    }
    fn queued_proposals<G: GroupId<V>, R: ProposalRef<V>, Q: QueuedProposal<V>>(
        &self,
        id: &G,
    ) -> Result<Vec<(R, Q)>, Error> {
        self.list(Kind::Proposal, id, |r| {
            Ok((parse(&r.slot)?, parse(&r.value)?))
        })
    }
    fn remove_proposal<G: GroupId<V>, R: ProposalRef<V>>(
        &self,
        id: &G,
        reference: &R,
    ) -> Result<(), Error> {
        self.remove(Kind::Proposal, id, Some(self.slot(reference)?))
    }
    fn clear_proposal_queue<G: GroupId<V>, R: ProposalRef<V>>(&self, id: &G) -> Result<(), Error> {
        self.remove(Kind::Proposal, id, None)
    }
    fn write_encryption_epoch_key_pairs<G: GroupId<V>, E: EpochKey<V>, P: HpkeKeyPair<V>>(
        &self,
        id: &G,
        epoch: &E,
        leaf: u32,
        pairs: &[P],
    ) -> Result<(), Error> {
        self.put(Kind::Epoch, id, Some(self.slot(&(epoch, leaf))?), pairs)
    }
    fn encryption_epoch_key_pairs<G: GroupId<V>, E: EpochKey<V>, P: HpkeKeyPair<V>>(
        &self,
        id: &G,
        epoch: &E,
        leaf: u32,
    ) -> Result<Vec<P>, Error> {
        Ok(self
            .get(Kind::Epoch, id, &self.slot(&(epoch, leaf))?)?
            .unwrap_or_default())
    }
    fn delete_encryption_epoch_key_pairs<G: GroupId<V>, E: EpochKey<V>>(
        &self,
        id: &G,
        epoch: &E,
        leaf: u32,
    ) -> Result<(), Error> {
        self.remove(Kind::Epoch, id, Some(self.slot(&(epoch, leaf))?))
    }
    fn delete_all_encryption_epoch_key_pairs<G: GroupId<V>>(&self, id: &G) -> Result<(), Error> {
        self.remove(Kind::Epoch, id, None)
    }
}
