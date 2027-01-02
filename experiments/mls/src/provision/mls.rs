//! Only this module handles live groups. Each transaction reloads the
//! committed signer. No MLS group or private key leaves its closure.
use super::{
    Assignments, Device, Error, Group, Local, MAX_PACKAGE_BYTES, MAX_WELCOME_BYTES, Package, Path,
    Pin, Staged, Vault, View, Zeroizing,
};
use crate::{
    active::verified_roster,
    durable::{Application, Error as StorageError, Provider},
    membership::{Head, Membership, VERSION},
};
use openmls::prelude::{
    BasicCredential, Ciphersuite, CredentialWithKey, GroupId, KeyPackage, LeafNode, MlsGroup,
    MlsGroupCreateConfig, MlsGroupJoinConfig, MlsMessageBodyIn, MlsMessageIn, MlsMessageOut,
    OpenMlsProvider, ProtocolVersion, StagedWelcome, tls_codec::Deserialize as _,
};
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::RustCrypto;
use openmls_traits::random::OpenMlsRand;

const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

fn abort<T>(_: T) -> StorageError {
    StorageError::Aborted
}

fn credential(pin: &Pin) -> CredentialWithKey {
    CredentialWithKey {
        credential: BasicCredential::new(pin.identity().to_vec()).into(),
        signature_key: pin.signing_key().to_vec().into(),
    }
}

fn matches(leaf: &LeafNode, pin: &Pin) -> bool {
    leaf.signature_key().as_slice() == pin.signing_key()
        && leaf.credential() == &credential(pin).credential
}

pub(super) fn begin(
    path: &Path,
    key: [u8; 32],
    device: &Device,
    identity: &[u8],
    existing: Option<Group>,
) -> Result<(Local, Vec<u8>), Error> {
    if !(1..=255).contains(&identity.len()) || existing == Some([0; 32]) {
        return Err(Error::InvalidAssignment);
    }
    let mut vault = Vault::create(path, key)?;
    let (pin, group, marker, package) = vault.transact(|p, app| {
        let group = match existing {
            Some(id) => id,
            None => p.rand().random_array::<32>().map_err(abort)?,
        };
        let marker = Zeroizing::new(p.rand().random_array::<32>().map_err(abort)?);
        let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).map_err(abort)?;
        let pin = Pin::new(identity, signer.public()).map_err(abort)?;
        signer.store(p.storage()).map_err(abort)?;
        let package = if existing.is_some() {
            let bundle = KeyPackage::builder()
                .build(SUITE, p, &signer, credential(&pin))
                .map_err(abort)?;
            let wire = MlsMessageOut::from(bundle.key_package().clone())
                .to_bytes()
                .map_err(abort)?;
            if wire.len() > MAX_PACKAGE_BYTES {
                return Err(StorageError::TooLarge);
            }
            wire
        } else {
            Vec::new()
        };
        app.replace(marker.as_ref())?;
        Ok((pin, group, marker, package))
    })?;
    Ok((
        Local {
            vault,
            marker,
            pin,
            group,
            device: device.fingerprint(),
        },
        package,
    ))
}

impl Local {
    fn transact<T>(
        &mut self,
        operation: impl FnOnce(
            &Provider,
            &SignatureKeyPair,
            &mut Application,
        ) -> Result<T, StorageError>,
    ) -> Result<T, Error> {
        let key = self.pin.signing_key();
        self.vault
            .transact(|p, app| {
                if app.get() != self.marker.as_slice() {
                    return Err(StorageError::Aborted);
                }
                let signer = SignatureKeyPair::read(p.storage(), key, SUITE.signature_algorithm())
                    .ok_or(StorageError::Aborted)?;
                if signer.public() != key
                    || signer.signature_scheme() != SUITE.signature_algorithm()
                {
                    return Err(StorageError::Aborted);
                }
                operation(p, &signer, app)
            })
            .map_err(Error::from)
    }
}

fn settled(group: &MlsGroup, pin: &Pin, assignments: &Assignments) -> Result<Head, StorageError> {
    // The only accepted history is a new group followed by one Add commit.
    if group.group_id().as_slice() != assignments.group || group.epoch().as_u64() != 1 {
        return Err(StorageError::Aborted);
    }
    let roster = verified_roster(group, pin).map_err(abort)?;
    let policy = Membership::new(VERSION, roster, &assignments.roles()).map_err(abort)?;
    Ok(policy.head())
}

fn packages(assignments: &Assignments, inputs: &[Package<'_>]) -> Result<Vec<KeyPackage>, Error> {
    let recipients = &assignments.members[1..];
    if inputs.len() != recipients.len() {
        return Err(Error::InvalidPackage);
    }
    let crypto = RustCrypto::default();
    inputs
        .iter()
        .zip(recipients)
        .map(|(input, member)| {
            if input.from != member.device {
                return Err(Error::WrongDevice);
            }
            if !(1..=MAX_PACKAGE_BYTES).contains(&input.bytes.len()) {
                return Err(Error::InvalidPackage);
            }
            let msg = MlsMessageIn::tls_deserialize_exact(input.bytes)
                .map_err(|_| Error::InvalidPackage)?;
            let MlsMessageBodyIn::KeyPackage(package) = msg.extract() else {
                return Err(Error::InvalidPackage);
            };
            let package = package
                .validate(&crypto, ProtocolVersion::Mls10)
                .map_err(|_| Error::InvalidPackage)?;
            if package.ciphersuite() != SUITE || !matches(package.leaf_node(), &member.pin) {
                return Err(Error::InvalidPackage);
            }
            Ok(package)
        })
        .collect()
}

pub(super) fn create(
    mut local: Local,
    assignments: Assignments,
    inputs: &[Package<'_>],
) -> Result<Staged, Error> {
    let packages = packages(&assignments, inputs)?;
    let pin = local.pin.clone();
    let (head, welcome) = local.transact(|p, signer, _| {
        let config = MlsGroupCreateConfig::builder()
            .ciphersuite(SUITE)
            .use_ratchet_tree_extension(true)
            .build();
        let mut group = MlsGroup::new_with_group_id(
            p,
            signer,
            &config,
            GroupId::from_slice(&assignments.group),
            credential(&pin),
        )
        .map_err(abort)?;
        let (_, welcome, _) = group.add_members(p, signer, &packages).map_err(abort)?;
        group.merge_pending_commit(p).map_err(abort)?;
        let head = settled(&group, &pin, &assignments)?;
        let wire = Zeroizing::new(welcome.to_bytes().map_err(abort)?);
        if !(1..=MAX_WELCOME_BYTES).contains(&wire.len()) {
            return Err(StorageError::TooLarge);
        }
        Ok((head, wire))
    })?;
    let view = View::initial(&head, &assignments.roles()).map_err(Error::Operator)?;
    Ok(Staged {
        local,
        assignments,
        head,
        view,
        welcome,
    })
}

pub(super) fn join(
    mut local: Local,
    assignments: Assignments,
    wire: &[u8],
) -> Result<Staged, Error> {
    if !(1..=MAX_WELCOME_BYTES).contains(&wire.len()) {
        return Err(Error::InvalidWelcome);
    }
    let msg = MlsMessageIn::tls_deserialize_exact(wire).map_err(|_| Error::InvalidWelcome)?;
    let MlsMessageBodyIn::Welcome(welcome) = msg.extract() else {
        return Err(Error::InvalidWelcome);
    };
    let pin = local.pin.clone();
    let head = local.transact(|p, _, _| {
        let config = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .build();
        let staged = StagedWelcome::new_from_welcome(p, &config, welcome, None).map_err(abort)?;
        let own = staged
            .members()
            .find(|m| m.index == staged.own_leaf_index())
            .ok_or(StorageError::Aborted)?;
        if staged.group_context().group_id().as_slice() != assignments.group
            || staged.group_context().epoch().as_u64() != 1
            || !matches(
                staged.welcome_sender().map_err(abort)?,
                &assignments.members[0].pin,
            )
            || own.credential != credential(&pin).credential
            || own.signature_key.as_slice() != pin.signing_key()
            || staged.members().count() != assignments.members.len()
        {
            return Err(StorageError::Aborted);
        }
        let group = staged.into_group(p).map_err(abort)?;
        settled(&group, &pin, &assignments)
    })?;
    let view = View::initial(&head, &assignments.roles()).map_err(Error::Operator)?;
    Ok(Staged {
        local,
        assignments,
        head,
        view,
        welcome: Zeroizing::new(wire.to_vec()),
    })
}

/// Validate persisted state against the exact original head, including its
/// authenticator. Clear the marker only at final handoff to Recovery.
pub(super) fn reload(staged: &mut Staged, finalize: bool) -> Result<Zeroizing<[u8; 32]>, Error> {
    let pin = staged.local.pin.clone();
    let id = GroupId::from_slice(&staged.assignments.group);
    staged.local.transact(|p, _, app| {
        let group = MlsGroup::load(p.storage(), &id)
            .map_err(abort)?
            .ok_or(StorageError::Aborted)?;
        let head = settled(&group, &pin, &staged.assignments)?;
        if head != staged.head {
            return Err(StorageError::Aborted);
        }
        let auth = Zeroizing::new(
            group
                .epoch_authenticator()
                .as_slice()
                .try_into()
                .map_err(abort)?,
        );
        if finalize {
            app.replace(&[])?;
        }
        Ok(auth)
    })
}
