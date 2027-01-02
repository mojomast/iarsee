//! Observe an already authenticated OpenMLS group. This does not load,
//! advance or persist ratchets, or establish the freshness of a local group.
use crate::membership::{Error, MAX_MEMBERS, Pin, Roster};
use openmls::prelude::{BasicCredential, Ciphersuite, Credential, MlsGroup};

const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

fn pin(credential: Credential, key: &[u8]) -> Result<Pin, Error> {
    let basic = BasicCredential::try_from(credential).map_err(|_| Error::InvalidPin)?;
    Pin::new(basic.identity(), key)
}

/// Require a settled local group and the independently pinned local leaf.
/// The host still needs current authority before using the observed roster.
pub fn verified_roster(group: &MlsGroup, local: &Pin) -> Result<Roster, Error> {
    if !group.is_active() {
        return Err(Error::NotMember);
    }
    if group.ciphersuite() != SUITE {
        return Err(Error::UnsupportedVersion);
    }
    if group.pending_commit().is_some() || group.pending_proposals().next().is_some() {
        return Err(Error::InvalidChange);
    }
    let own = group
        .member_at(group.own_leaf_index())
        .ok_or(Error::WrongDevice)?;
    if &pin(own.credential, &own.signature_key)? != local {
        return Err(Error::WrongDevice);
    }
    let mut pins = Vec::new();
    for member in group.members() {
        if pins.len() >= MAX_MEMBERS {
            return Err(Error::Capacity);
        }
        pins.push(pin(member.credential, &member.signature_key)?);
    }
    Roster::new(
        group.group_id().as_slice(),
        group.epoch().as_u64(),
        group.epoch_authenticator().as_slice(),
        pins,
    )
}
