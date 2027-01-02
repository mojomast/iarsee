//! Each delivery uses a fresh two-member group and one prepublished KeyPackage.
use openmls::prelude::tls_codec::Deserialize as _;
use openmls::prelude::*;
use openmls::{key_packages::KeyPackageBundle, storage::StorageProvider};
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;

const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

pub struct Device {
    provider: OpenMlsRustCrypto,
    signer: SignatureKeyPair,
    pin: Pin,
}

// Only typed, pre-group material crosses a restart. These wrappers stay
// internal to the encrypted endpoint stores.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Identity {
    signer: SignatureKeyPair,
    pin: Pin,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Publication(KeyPackageBundle);

impl Publication {
    pub(crate) fn reference(&self) -> Result<[u8; 32], Error> {
        self.0
            .key_package()
            .hash_ref(OpenMlsRustCrypto::default().crypto())
            .map_err(|_| Error::LocalMls)?
            .as_slice()
            .try_into()
            .map_err(|_| Error::InvalidPackage)
    }

    fn install<S: StorageProvider>(
        &self,
        provider: &impl OpenMlsProvider<StorageProvider = S>,
    ) -> Result<(), Error> {
        let reference = self
            .0
            .key_package()
            .hash_ref(provider.crypto())
            .map_err(|_| Error::LocalMls)?;
        provider
            .storage()
            .write_key_package(&reference, &self.0)
            .map_err(|_| Error::LocalMls)
    }

    pub(crate) fn public(&self, pin: &Pin) -> Result<Vec<u8>, Error> {
        let package = self.0.key_package();
        let leaf = package.leaf_node();
        if package.ciphersuite() != SUITE
            || package.last_resort()
            || !pin.matches(leaf.credential(), leaf.signature_key().as_slice())
        {
            return Err(Error::WrongRecipient);
        }
        MlsMessageOut::from(package.clone())
            .to_bytes()
            .map_err(|_| Error::LocalMls)
    }
}

impl Device {
    pub(crate) fn into_identity(self) -> Identity {
        Identity {
            signer: self.signer,
            pin: self.pin,
        }
    }

    pub(crate) fn restore(identity: Identity) -> Result<Self, Error> {
        let Identity { signer, pin } = identity;
        if signer.signature_scheme() != SUITE.signature_algorithm()
            || signer.public() != pin.signing_key()
            || pin.signing_key().len() != 32
        {
            return Err(Error::LocalMls);
        }
        Ok(Self {
            provider: OpenMlsRustCrypto::default(),
            signer,
            pin,
        })
    }

    pub(crate) fn publication(&self) -> Result<Publication, Error> {
        KeyPackage::builder()
            .build(
                SUITE,
                &OpenMlsRustCrypto::default(),
                &self.signer,
                self.pin.0.clone(),
            )
            .map(Publication)
            .map_err(|_| Error::LocalMls)
    }

    pub(crate) fn seal_once(
        &mut self,
        recipient: &Pin,
        package: &[u8],
        id: u64,
        body: &[u8],
    ) -> Result<Envelope, Error> {
        let result = self.seal(recipient, package, id, body);
        self.provider = OpenMlsRustCrypto::default();
        result
    }

    pub(crate) fn open_once(
        &mut self,
        publication: &Publication,
        sender: &Pin,
        wire: &Envelope,
    ) -> Result<Vec<u8>, Error> {
        publication.public(&self.pin)?;
        self.provider = OpenMlsRustCrypto::default();
        publication.install(&self.provider)?;
        let result = self.open(sender, wire);
        self.provider = OpenMlsRustCrypto::default();
        result
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct Pin(CredentialWithKey);

// Trusted in-process caller identity, issued by a device or its test session.
pub struct Caller<'a>(&'a CredentialWithKey);

// The fixture broker keeps its existing authenticated session across an
// application restart. No signing key, provider, or serializable authority.
#[cfg(test)]
pub struct Session(Pin);

#[cfg(test)]
impl Session {
    pub fn caller(&self) -> Caller<'_> {
        let Pin(credential) = &self.0;
        Caller(credential)
    }
}

impl Pin {
    pub(crate) fn signing_key(&self) -> &[u8] {
        self.0.signature_key.as_slice()
    }

    // Only for the route endpoint selected by the operator and authenticated
    // by the single-use TLS listener. Never take this pin from a request.
    pub(crate) fn bound_caller(&self) -> Caller<'_> {
        Caller(&self.0)
    }

    fn matches(&self, credential: &Credential, key: &[u8]) -> bool {
        &self.0.credential == credential && self.0.signature_key.as_slice() == key
    }

    pub fn authorizes(&self, caller: Caller<'_>) -> bool {
        self.matches(&caller.0.credential, caller.0.signature_key.as_slice())
    }
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub id: u64,
    pub welcome: Box<[u8]>,
    pub message: Box<[u8]>,
}

impl Envelope {
    /// The single joiner's MLS reference also identifies packages consumed
    /// by v1 senders, which persisted only the resulting envelope.
    pub(crate) fn package_reference(&self) -> Result<[u8; 32], Error> {
        let MlsMessageBodyIn::Welcome(welcome) =
            MlsMessageIn::tls_deserialize_exact(&*self.welcome)
                .map_err(|_| Error::InvalidWelcome)?
                .extract()
        else {
            return Err(Error::InvalidWelcome);
        };
        let [secret] = welcome.secrets() else {
            return Err(Error::InvalidWelcome);
        };
        secret
            .new_member()
            .as_slice()
            .try_into()
            .map_err(|_| Error::InvalidWelcome)
    }

    pub fn size(&self) -> usize {
        self.welcome.len() + self.message.len()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidPackage,
    WrongRecipient,
    InvalidWelcome,
    WrongRoster,
    InvalidMessage,
    WrongSender,
    WrongId,
    LocalMls,
}

impl Device {
    pub fn new(label: &str) -> Self {
        Self::generate(label).expect("fixture key")
    }

    pub(crate) fn generate(label: &str) -> Result<Self, Error> {
        let signer =
            SignatureKeyPair::new(SUITE.signature_algorithm()).map_err(|_| Error::LocalMls)?;
        let pin = Pin(CredentialWithKey {
            credential: BasicCredential::new(label.as_bytes().to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        });
        Ok(Self {
            provider: OpenMlsRustCrypto::default(),
            signer,
            pin,
        })
    }

    pub fn pin(&self) -> Pin {
        self.pin.clone()
    }

    pub fn caller(&self) -> Caller<'_> {
        Caller(&self.pin.0)
    }

    #[cfg(test)]
    pub fn session(&self) -> Session {
        Session(self.pin())
    }

    pub fn publish(&self) -> Result<Vec<u8>, Error> {
        let bundle = KeyPackage::builder()
            .build(SUITE, &self.provider, &self.signer, self.pin.0.clone())
            .map_err(|_| Error::LocalMls)?;
        MlsMessageOut::from(bundle.key_package().clone())
            .to_bytes()
            .map_err(|_| Error::LocalMls)
    }

    pub(crate) fn package_reference(
        &self,
        recipient: &Pin,
        bytes: &[u8],
    ) -> Result<[u8; 32], Error> {
        self.validated_package(recipient, bytes)?
            .hash_ref(self.provider.crypto())
            .map_err(|_| Error::LocalMls)?
            .as_slice()
            .try_into()
            .map_err(|_| Error::InvalidPackage)
    }

    fn validated_package(&self, recipient: &Pin, package: &[u8]) -> Result<KeyPackage, Error> {
        let MlsMessageBodyIn::KeyPackage(package) = MlsMessageIn::tls_deserialize_exact(package)
            .map_err(|_| Error::InvalidPackage)?
            .extract()
        else {
            return Err(Error::InvalidPackage);
        };
        let package = package
            .validate(self.provider.crypto(), ProtocolVersion::Mls10)
            .map_err(|_| Error::InvalidPackage)?;
        if package.ciphersuite() != SUITE || package.last_resort() {
            return Err(Error::InvalidPackage);
        }
        let leaf = package.leaf_node();
        if !recipient.matches(leaf.credential(), leaf.signature_key().as_slice()) {
            return Err(Error::WrongRecipient);
        }
        Ok(package)
    }

    pub fn seal(
        &self,
        recipient: &Pin,
        package: &[u8],
        id: u64,
        text: &[u8],
    ) -> Result<Envelope, Error> {
        let package = self.validated_package(recipient, package)?;
        let config = MlsGroupCreateConfig::builder()
            .ciphersuite(SUITE)
            .use_ratchet_tree_extension(true)
            .build();
        let mut group = MlsGroup::new(&self.provider, &self.signer, &config, self.pin.0.clone())
            .map_err(|_| Error::LocalMls)?;
        let (_, welcome, _) = group
            .add_members(&self.provider, &self.signer, &[package])
            .map_err(|_| Error::LocalMls)?;
        group
            .merge_pending_commit(&self.provider)
            .map_err(|_| Error::LocalMls)?;
        group.set_aad(id.to_be_bytes().to_vec());
        let message = group
            .create_message(&self.provider, &self.signer, text)
            .map_err(|_| Error::LocalMls)?;
        Ok(Envelope {
            id,
            welcome: welcome.to_bytes().map_err(|_| Error::LocalMls)?.into(),
            message: message.to_bytes().map_err(|_| Error::LocalMls)?.into(),
        })
    }

    pub fn open(&self, sender: &Pin, envelope: &Envelope) -> Result<Vec<u8>, Error> {
        let ProtocolMessage::PrivateMessage(message) =
            MlsMessageIn::tls_deserialize_exact(&*envelope.message)
                .map_err(|_| Error::InvalidMessage)?
                .try_into_protocol_message()
                .map_err(|_| Error::InvalidMessage)?
        else {
            return Err(Error::InvalidMessage);
        };
        let MlsMessageBodyIn::Welcome(welcome) =
            MlsMessageIn::tls_deserialize_exact(&*envelope.welcome)
                .map_err(|_| Error::InvalidWelcome)?
                .extract()
        else {
            return Err(Error::InvalidWelcome);
        };
        let config = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .build();
        let staged = StagedWelcome::new_from_welcome(&self.provider, &config, welcome, None)
            .map_err(|_| Error::InvalidWelcome)?;
        if staged.members().count() != 2
            || sender.authorizes(self.caller())
            || ![sender, &self.pin].iter().all(|pin| {
                staged
                    .members()
                    .any(|m| pin.matches(&m.credential, &m.signature_key))
            })
        {
            return Err(Error::WrongRoster);
        }
        let mut group = staged
            .into_group(&self.provider)
            .map_err(|_| Error::InvalidWelcome)?;
        let processed = group
            .process_message(&self.provider, message)
            .map_err(|_| Error::InvalidMessage)?;
        let Sender::Member(index) = processed.sender() else {
            return Err(Error::WrongSender);
        };
        let member = group.member_at(*index).ok_or(Error::WrongSender)?;
        if &member.credential != processed.credential()
            || !sender.matches(&member.credential, &member.signature_key)
        {
            return Err(Error::WrongSender);
        }
        if processed.aad() != envelope.id.to_be_bytes() {
            return Err(Error::WrongId);
        }
        let ProcessedMessageContent::ApplicationMessage(application) = processed.into_content()
        else {
            return Err(Error::InvalidMessage);
        };
        Ok(application.into_bytes())
    }
}

// Disposable, locked-version fixture only. Never checkpoint an active group.
#[cfg(test)]
mod publication {
    use super::{
        Device, KeyPackage, MlsMessageOut, OpenMlsProvider, OpenMlsRustCrypto, Pin, SUITE,
        SignatureKeyPair,
    };
    use iarsee_private_store::{Error, Store};
    use openmls::key_packages::KeyPackageBundle;
    use openmls::storage::StorageProvider;
    use zeroize::Zeroizing;

    const VERSION: u8 = 2;
    const MAX_PUBLICATION_BYTES: usize = 64 * 1024;

    #[derive(serde::Serialize, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Snapshot {
        version: u8,
        signer: SignatureKeyPair,
        bundle: KeyPackageBundle,
    }

    // Use the current-version storage trait and OpenMLS's own lookup key.
    // No provider entries, group state or caller-supplied references are imported.
    fn install<S: StorageProvider>(
        provider: &impl OpenMlsProvider<StorageProvider = S>,
        bundle: &KeyPackageBundle,
    ) -> Result<(), Error> {
        let reference = bundle
            .key_package()
            .hash_ref(provider.crypto())
            .map_err(|_| Error::InvalidSnapshot)?;
        provider
            .storage()
            .write_key_package(&reference, bundle)
            .map_err(|_| Error::InvalidSnapshot)
    }

    impl Device {
        pub(crate) fn publish_once(store: &mut Store) -> (Pin, Vec<u8>) {
            Self::new("bob").publish_fresh(store)
        }

        pub(crate) fn publish_fresh(mut self, store: &mut Store) -> (Pin, Vec<u8>) {
            // Carry only the original identity into the pre-group publication.
            // In particular, discard Alice's outgoing group before publishing.
            self.provider = OpenMlsRustCrypto::default();
            let bundle = KeyPackage::builder()
                .build(SUITE, &self.provider, &self.signer, self.pin.0.clone())
                .unwrap();
            let package = MlsMessageOut::from(bundle.key_package().clone())
                .to_bytes()
                .unwrap();
            let snapshot = Snapshot {
                version: VERSION,
                signer: self.signer,
                bundle,
            };
            let mut bytes = Zeroizing::new(Vec::new());
            serde_json::to_writer(&mut *bytes, &snapshot).unwrap();
            assert!(bytes.len() <= MAX_PUBLICATION_BYTES);
            assert_eq!(store.commit(0, &bytes).unwrap(), 1);
            (self.pin, package)
        }

        pub(crate) fn take_publication(store: &mut Store, pin: &Pin) -> Result<Self, Error> {
            let (revision, bytes) = store.read()?.ok_or(Error::InvalidSnapshot)?;
            let bytes = Zeroizing::new(bytes);
            if revision != 1 {
                return Err(Error::InvalidSnapshot);
            }
            // Only the winner may materialize a provider. Even a failed decode
            // burns this publication. Restoring a database backup is out of scope.
            store.commit(1, b"spent")?;
            if bytes.len() > MAX_PUBLICATION_BYTES {
                return Err(Error::InvalidSnapshot);
            }
            let saved: Snapshot =
                serde_json::from_slice(&bytes).map_err(|_| Error::InvalidSnapshot)?;
            let package = saved.bundle.key_package();
            let leaf = package.leaf_node();
            if saved.version != VERSION
                || package.ciphersuite() != SUITE
                || package.last_resort()
                || !pin.matches(leaf.credential(), leaf.signature_key().as_slice())
                || saved.signer.public() != pin.signing_key()
                || saved.signer.signature_scheme() != SUITE.signature_algorithm()
            {
                return Err(Error::InvalidSnapshot);
            }
            let provider = OpenMlsRustCrypto::default();
            install(&provider, &saved.bundle)?;
            Ok(Self {
                provider,
                signer: saved.signer,
                pin: pin.clone(),
            })
        }
    }

    fn checkpoint() -> (tempfile::TempDir, Zeroizing<[u8; 32]>) {
        use ring::rand::{SecureRandom, SystemRandom};

        let scratch = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        std::fs::create_dir_all(&scratch).unwrap();
        let mut key = Zeroizing::new([0; 32]);
        SystemRandom::new().fill(&mut *key).unwrap();
        (tempfile::tempdir_in(scratch).unwrap(), key)
    }

    #[test]
    fn restored_bundle_opens_only_one_of_two_distinct_welcomes() {
        let (dir, key) = checkpoint();
        let path = dir.path().join("mailbox.sqlite");
        let (bob, package) = Device::publish_once(&mut Store::open(&path, *key).unwrap());
        let alice = Device::new("alice");
        let first = alice.seal(&bob, &package, 1, b"first").unwrap();
        let second = alice.seal(&bob, &package, 2, b"second").unwrap();
        assert!(first.welcome != second.welcome);

        let mut store = Store::open_existing(&path, *key).unwrap();
        let restored = Device::take_publication(&mut store, &bob).unwrap();
        assert_eq!(restored.open(&alice.pin(), &first).unwrap(), b"first");
        assert_eq!(
            restored.open(&alice.pin(), &second),
            Err(super::Error::InvalidWelcome)
        );
    }

    fn assert_refusal_burns(pin: &Pin, snapshot: Snapshot) {
        let (dir, key) = checkpoint();
        let path = dir.path().join("mailbox.sqlite");
        let mut store = Store::open(&path, *key).unwrap();
        // Start at revision one so refusal must come from the typed contents.
        let bytes = Zeroizing::new(serde_json::to_vec(&snapshot).unwrap());
        assert!(bytes.len() <= MAX_PUBLICATION_BYTES);
        assert_eq!(store.commit(0, &bytes).unwrap(), 1);
        assert!(matches!(
            Device::take_publication(&mut store, pin),
            Err(Error::InvalidSnapshot)
        ));
        drop(store);

        let mut reopened = Store::open_existing(&path, *key).unwrap();
        let (revision, marker) = reopened.read().unwrap().unwrap();
        assert!(revision == 2 && marker == b"spent");
        assert!(matches!(
            Device::take_publication(&mut reopened, pin),
            Err(Error::InvalidSnapshot)
        ));
        assert_eq!(reopened.read().unwrap().unwrap().0, revision);
    }

    fn typed_publication() -> (Pin, Snapshot) {
        let (dir, key) = checkpoint();
        let mut store = Store::open(&dir.path().join("mailbox.sqlite"), *key).unwrap();
        let (pin, _) = Device::publish_once(&mut store);
        let (_, bytes) = store.read().unwrap().unwrap();
        let snapshot = serde_json::from_slice(&Zeroizing::new(bytes)).unwrap();
        (pin, snapshot)
    }

    #[test]
    fn mismatched_signer_or_bundle_burns_the_checkpoint() {
        let (first, mut left) = typed_publication();
        let (second, mut right) = typed_publication();
        assert!(first != second);
        // Same label, different keys. Isolate each check against the expected pin.
        std::mem::swap(&mut left.signer, &mut right.signer);
        assert_refusal_burns(&first, left);
        assert_refusal_burns(&first, right);
    }

    #[test]
    fn unsupported_version_burns_an_otherwise_valid_checkpoint() {
        let (pin, mut snapshot) = typed_publication();
        snapshot.version = VERSION + 1;
        assert_refusal_burns(&pin, snapshot);
    }
}
