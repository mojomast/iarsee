//! Blocking, local credential operations. The transport must use the exact
//! reviewed endpoint and disable redirects; this module never opens a socket.
use super::{ENTRY_LEN, IdentityError, Profile, Vault, vault::Native};
use iarsee_private_store::Store;
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};
use std::{fs, io::ErrorKind, path::Path};
use zeroize::Zeroizing;

const SERVICE: &str = "com.mojomast.iarsee.provider.v1";
const ROUTE: &str = "/v1/chat/completions";
const MAX_SECRET: usize = 4096;
const ENDPOINT: &str = "Use a canonical HTTPS provider endpoint ending in /v1/chat/completions.";
const INVALID: &str = "Use 1–4096 visible ASCII characters without spaces for the provider key.";
const UNAVAILABLE: &str = "The protected provider credential is unavailable.";
const EXISTS: &str = "Remove the existing provider credential before saving another.";
const MISSING: &str = "No provider credential is saved for this endpoint.";

fn validate(endpoint: &str) -> Result<(), String> {
    if endpoint.len() > 8 + 253 + ROUTE.len() || !endpoint.is_ascii() {
        return Err(ENDPOINT.into());
    }
    let url = url::Url::parse(endpoint).map_err(|_| ENDPOINT)?;
    let host = url.domain().ok_or(ENDPOINT)?;
    // Compare the original bytes, rejecting even URL parser normalizations
    // such as empty userinfo, explicit :443, dot segments and escaped hosts.
    if endpoint != format!("https://{host}{ROUTE}")
        || !host.contains('.')
        || host.len() > 253
        || host.split('.').any(|label| {
            !(1..=63).contains(&label.len())
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(ENDPOINT.into());
    }
    Ok(())
}

fn valid_secret(bytes: &[u8]) -> bool {
    (1..=MAX_SECRET).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_graphic)
}

struct Slot {
    profile: Profile,
    binding: [u8; 32],
}

impl Slot {
    fn open(directory: &Path, endpoint: &str, create: bool) -> Result<Self, String> {
        validate(endpoint)?;
        if create {
            fs::create_dir_all(directory).map_err(|_| UNAVAILABLE)?;
        }
        let mut profile = Profile::open(directory).map_err(|_| UNAVAILABLE)?;
        let binding = Sha256::new()
            .chain_update(SERVICE)
            .chain_update([0])
            .chain_update(profile.account.as_bytes())
            .chain_update([0])
            .chain_update(endpoint.as_bytes())
            .finalize();
        profile.account = format!("{binding:x}");
        profile.service = SERVICE;
        #[cfg(target_os = "linux")]
        {
            profile.label = "iarsee provider credential key";
        }
        Ok(Self {
            profile,
            binding: binding.into(),
        })
    }

    fn path(&self, suffix: &str) -> std::path::PathBuf {
        self.profile
            .directory
            .join(format!("provider-{}.sqlite3{suffix}", self.profile.account))
    }

    fn present(&self, suffix: &str) -> Result<bool, String> {
        match fs::symlink_metadata(self.path(suffix)) {
            Ok(m) if m.is_file() => Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            _ => Err(UNAVAILABLE.into()),
        }
    }

    // All operations run under Native::with_profile. A partially completed
    // save reserves the slot until explicit removal, even if only one half
    // survives. Never regenerate a key while opening an existing credential.
    fn save(&self, vault: &impl Vault, secret: &str) -> Result<(), String> {
        if !valid_secret(secret.as_bytes()) {
            return Err(INVALID.into());
        }
        match vault.load(&self.profile) {
            Err(IdentityError::Missing) => {}
            Ok(_) => return Err(EXISTS.into()),
            Err(_) => return Err(UNAVAILABLE.into()),
        }
        for suffix in ["", "-journal", "-wal", "-shm"] {
            if self.present(suffix)? {
                return Err(EXISTS.into());
            }
        }
        let mut entry = Zeroizing::new([0; ENTRY_LEN]);
        SystemRandom::new()
            .fill(&mut entry[..32])
            .map_err(|_| UNAVAILABLE)?;
        entry[32..].copy_from_slice(&self.binding);
        let path = self.path("");
        fs::File::create_new(&path).map_err(|_| UNAVAILABLE)?;
        let mut store =
            Store::open(&path, entry[..32].try_into().unwrap()).map_err(|_| UNAVAILABLE)?;
        let mut record = Zeroizing::new(Vec::with_capacity(32 + secret.len()));
        record.extend_from_slice(&self.binding);
        record.extend_from_slice(secret.as_bytes());
        store.commit(0, &record).map_err(|_| UNAVAILABLE)?;
        drop(store);
        vault
            .save_new(&self.profile, &entry)
            .map_err(|_| UNAVAILABLE.to_owned())
    }

    fn load(&self, vault: &impl Vault) -> Result<Zeroizing<String>, String> {
        let entry = vault.load(&self.profile).map_err(|error| match error {
            IdentityError::Missing => MISSING,
            _ => UNAVAILABLE,
        })?;
        if entry[32..] != self.binding || !self.present("")? {
            return Err(UNAVAILABLE.into());
        }
        for suffix in ["-journal", "-wal", "-shm"] {
            if self.present(suffix)? {
                return Err(UNAVAILABLE.into());
            }
        }
        let store = Store::open_existing(&self.path(""), entry[..32].try_into().unwrap())
            .map_err(|_| UNAVAILABLE)?;
        let (revision, bytes) = store.read().map_err(|_| UNAVAILABLE)?.ok_or(UNAVAILABLE)?;
        let record = Zeroizing::new(bytes);
        let secret = record
            .strip_prefix(self.binding.as_slice())
            .ok_or(UNAVAILABLE)?;
        if revision != 1 || !valid_secret(secret) {
            return Err(UNAVAILABLE.into());
        }
        Ok(Zeroizing::new(
            std::str::from_utf8(secret)
                .map_err(|_| UNAVAILABLE)?
                .to_owned(),
        ))
    }

    fn remove(&self, vault: &impl Vault) -> Result<(), String> {
        // Destroy the key first. A failed filesystem cleanup can be retried
        // without requiring a usable database or recreating the vault entry.
        match vault.forget(&self.profile) {
            Ok(()) | Err(IdentityError::Missing) => {}
            Err(_) => return Err(UNAVAILABLE.into()),
        }
        for suffix in ["-journal", "-wal", "-shm", ""] {
            if self.present(suffix)? {
                fs::remove_file(self.path(suffix)).map_err(|_| UNAVAILABLE)?;
            }
        }
        Ok(())
    }
}

fn locked<T>(
    endpoint: &str,
    create: bool,
    work: impl FnOnce(&Slot) -> Result<T, String>,
) -> Result<T, String> {
    let slot = Slot::open(&crate::platform::data_dir(), endpoint, create)?;
    Native
        .with_profile(&slot.profile, || work(&slot))
        .map_err(|_| UNAVAILABLE)?
}

pub(crate) fn save(endpoint: &str, secret: Zeroizing<String>) -> Result<(), String> {
    if !valid_secret(secret.as_bytes()) {
        return Err(INVALID.into());
    }
    locked(endpoint, true, |slot| slot.save(&Native, &secret))
}

pub(crate) fn load(endpoint: &str) -> Result<Zeroizing<String>, String> {
    locked(endpoint, false, |slot| slot.load(&Native))
}

pub(crate) fn remove(endpoint: &str) -> Result<(), String> {
    locked(endpoint, false, |slot| slot.remove(&Native))
}

#[cfg(test)]
mod tests {
    use super::super::tests::FakeVault;
    use super::*;

    const URL: &str = "https://api.example.org/v1/chat/completions";
    const OTHER: &str = "https://other.example.org/v1/chat/completions";
    const SENTINEL: &str = "fake-provider-test-sentinel";

    #[test]
    fn exact_endpoint_and_secret_limits() {
        assert!(validate(URL).is_ok());
        for bad in [
            "http://api.example.org/v1/chat/completions",
            "https://API.example.org/v1/chat/completions",
            "https://api.example.org:443/v1/chat/completions",
            "https://api.example.org:8443/v1/chat/completions",
            "https://@api.example.org/v1/chat/completions",
            "https://user:pass@api.example.org/v1/chat/completions",
            "https://127.0.0.1/v1/chat/completions",
            "https://api.example.org./v1/chat/completions",
            "https://api.example.org/redirect",
            "https://api.example.org/a/../v1/chat/completions",
            "https://api.example.org/v1/chat/completions?",
            "https://api.example.org/v1/chat/completions#",
        ] {
            assert_eq!(validate(bad).unwrap_err(), ENDPOINT);
        }
        let dir = tempfile::tempdir().unwrap();
        let slot = Slot::open(dir.path(), URL, false).unwrap();
        let vault = FakeVault::default();
        for bad in ["", "a b", "\r\n", "é", &"x".repeat(MAX_SECRET + 1)] {
            assert_eq!(slot.save(&vault, bad).unwrap_err(), INVALID);
        }
        slot.save(&vault, &"x".repeat(MAX_SECRET)).unwrap();
        assert_eq!(slot.load(&vault).unwrap().len(), MAX_SECRET);
    }

    #[test]
    fn encrypted_isolated_and_explicitly_removed() {
        let dir = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let vault = FakeVault::default();
        let slot = Slot::open(dir.path(), URL, false).unwrap();
        let other = Slot::open(dir.path(), OTHER, false).unwrap();
        let separate = Slot::open(second.path(), URL, false).unwrap();
        slot.save(&vault, SENTINEL).unwrap();
        assert!(other.load(&vault).is_err());
        assert!(separate.load(&vault).is_err());
        assert_eq!(slot.save(&vault, "new").unwrap_err(), EXISTS);
        assert!(slot.load(&vault).unwrap().as_str() == SENTINEL);
        let sealed = fs::read(slot.path("")).unwrap();
        assert!(
            !sealed
                .windows(SENTINEL.len())
                .any(|w| w == SENTINEL.as_bytes())
        );
        let entry = vault.load(&slot.profile).unwrap();
        vault.save_new(&other.profile, &entry).unwrap();
        fs::write(other.path(""), sealed).unwrap();
        assert!(other.load(&vault).is_err());
        other.remove(&vault).unwrap();
        vault.set_unavailable(true);
        assert_eq!(slot.remove(&vault).unwrap_err(), UNAVAILABLE);
        assert_eq!(slot.save(&vault, SENTINEL).unwrap_err(), UNAVAILABLE);
        vault.set_unavailable(false);
        assert!(slot.load(&vault).unwrap().as_str() == SENTINEL);
        slot.remove(&vault).unwrap();
        assert!(slot.load(&vault).is_err());
        slot.save(&vault, "new").unwrap();
        assert!(slot.load(&vault).unwrap().as_str() == "new");
    }

    #[test]
    fn neither_orphan_can_be_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let slot = Slot::open(dir.path(), URL, false).unwrap();
        let vault = FakeVault::default();
        for missing_file in [true, false] {
            slot.save(&vault, SENTINEL).unwrap();
            if missing_file {
                fs::remove_file(slot.path("")).unwrap();
            } else {
                vault.forget(&slot.profile).unwrap();
            }
            assert!(slot.load(&vault).is_err());
            assert_eq!(slot.save(&vault, "replacement").unwrap_err(), EXISTS);
            slot.remove(&vault).unwrap();
        }
    }
}
