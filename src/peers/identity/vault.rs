//! The private key crosses only the platform's native credential-store API.
use super::{ENTRY_LEN, Entry, IdentityError, Profile, Vault};
use zeroize::Zeroizing;

pub(super) struct Native;

fn read_entry(bytes: &[u8]) -> Result<Entry, IdentityError> {
    if bytes.len() != ENTRY_LEN {
        return Err(IdentityError::Invalid);
    }
    let mut entry = Zeroizing::new([0; ENTRY_LEN]);
    entry.copy_from_slice(bytes);
    Ok(entry)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Native {
    pub(super) fn with_profile<T>(
        &self,
        profile: &Profile,
        work: impl FnOnce() -> T,
    ) -> Result<T, IdentityError> {
        // Serialize credential operations across iarsee instances without
        // creating a lock file. Hold the lock through database initialization.
        let directory =
            std::fs::File::open(&profile.directory).map_err(|_| IdentityError::Profile)?;
        directory.try_lock().map_err(|_| IdentityError::Vault)?;
        Ok(work())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{ptr, slice};
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_NOT_FOUND, GetLastError, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
        },
        Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
            CredReadW, CredWriteW,
        },
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    };
    use zeroize::Zeroize;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn target(profile: &Profile) -> Vec<u16> {
        wide(&format!("{}/{}", profile.service, profile.account))
    }

    struct VaultLock(HANDLE);

    impl VaultLock {
        fn acquire(profile: &Profile) -> Result<Self, IdentityError> {
            // CredWriteW is an upsert; serialize check and creation even when
            // two iarsee instances share this profile in different sessions.
            let name = wide(&format!("Global\\{}.{}", profile.service, profile.account));
            let mutex = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
            if mutex.is_null() {
                return Err(IdentityError::Vault);
            }
            match unsafe { WaitForSingleObject(mutex, 2000) } {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(mutex)),
                _ => {
                    unsafe { CloseHandle(mutex) };
                    Err(IdentityError::Vault)
                }
            }
        }
    }

    impl Native {
        pub(in crate::peers::identity) fn with_profile<T>(
            &self,
            profile: &Profile,
            work: impl FnOnce() -> T,
        ) -> Result<T, IdentityError> {
            let _lock = VaultLock::acquire(profile)?;
            Ok(work())
        }
    }

    impl Drop for VaultLock {
        fn drop(&mut self) {
            unsafe {
                ReleaseMutex(self.0);
                CloseHandle(self.0);
            }
        }
    }

    struct Credential(*mut CREDENTIALW);

    impl Credential {
        fn find(target: &[u16]) -> Result<Self, IdentityError> {
            let mut credential = ptr::null_mut();
            if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
                return Err(last_error());
            }
            if credential.is_null() {
                return Err(IdentityError::Vault);
            }
            Ok(Self(credential))
        }
    }

    impl Drop for Credential {
        fn drop(&mut self) {
            unsafe {
                let c = &*self.0;
                if !c.CredentialBlob.is_null() && c.CredentialBlobSize <= 2560 {
                    slice::from_raw_parts_mut(c.CredentialBlob, c.CredentialBlobSize as usize)
                        .zeroize();
                }
                CredFree(self.0.cast());
            }
        }
    }

    fn last_error() -> IdentityError {
        match unsafe { GetLastError() } {
            ERROR_NOT_FOUND => IdentityError::Missing,
            _ => IdentityError::Vault,
        }
    }

    impl Vault for Native {
        fn save_new(&self, profile: &Profile, entry: &Entry) -> Result<(), IdentityError> {
            let mut target = target(profile);
            match Credential::find(&target) {
                Ok(_) => return Err(IdentityError::Exists),
                Err(IdentityError::Missing) => {}
                Err(error) => return Err(error),
            }
            let mut account = wide(&profile.account);
            let credential = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: target.as_mut_ptr(),
                CredentialBlobSize: entry.len() as u32,
                CredentialBlob: entry.as_ptr().cast_mut(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                UserName: account.as_mut_ptr(),
                ..Default::default()
            };
            if unsafe { CredWriteW(&credential, 0) } == 0 {
                return Err(IdentityError::Vault);
            }
            Ok(())
        }

        fn load(&self, profile: &Profile) -> Result<Entry, IdentityError> {
            let credential = Credential::find(&target(profile))?;
            unsafe {
                let c = &*credential.0;
                if c.CredentialBlobSize as usize != ENTRY_LEN || c.CredentialBlob.is_null() {
                    return Err(IdentityError::Invalid);
                }
                read_entry(slice::from_raw_parts(c.CredentialBlob, ENTRY_LEN))
            }
        }

        fn forget(&self, profile: &Profile) -> Result<(), IdentityError> {
            if unsafe { CredDeleteW(target(profile).as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
                return Err(last_error());
            }
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use secret_service::{
        EncryptionType, Error,
        blocking::{Item, SecretService},
    };
    use std::collections::HashMap;

    fn attributes(profile: &Profile) -> HashMap<&str, &str> {
        HashMap::from([
            ("service", profile.service),
            ("account", profile.account.as_str()),
        ])
    }

    fn connect<'a>() -> Result<SecretService<'a>, IdentityError> {
        // The system vault is accessed only through local Unix IPC.
        if let Some(address) = std::env::var_os("DBUS_SESSION_BUS_ADDRESS")
            && !address
                .to_str()
                .is_some_and(|address| address.split(';').all(|part| part.starts_with("unix:")))
        {
            return Err(IdentityError::Vault);
        }
        SecretService::connect(EncryptionType::Dh).map_err(|_| IdentityError::Vault)
    }

    fn find<'a>(
        service: &'a SecretService<'a>,
        profile: &Profile,
    ) -> Result<Item<'a>, IdentityError> {
        let mut items = service
            .search_items(attributes(profile))
            .map_err(|_| IdentityError::Vault)?;
        if !items.locked.is_empty() {
            return Err(IdentityError::Vault);
        }
        match items.unlocked.len() {
            0 => Err(IdentityError::Missing),
            1 => Ok(items.unlocked.pop().unwrap()),
            _ => Err(IdentityError::Vault),
        }
    }

    impl Vault for Native {
        fn save_new(&self, profile: &Profile, entry: &Entry) -> Result<(), IdentityError> {
            let service = connect()?;
            match find(&service, profile) {
                Ok(_) => return Err(IdentityError::Exists),
                Err(IdentityError::Missing) => {}
                Err(error) => return Err(error),
            }
            let collection = service
                .get_default_collection()
                .map_err(|_| IdentityError::Vault)?;
            match service.get_collection_by_alias("session") {
                Ok(session) if collection.collection_path == session.collection_path => {
                    return Err(IdentityError::Vault);
                }
                Ok(_) | Err(Error::NoResult) => {}
                Err(_) => return Err(IdentityError::Vault),
            }
            if collection.is_locked().map_err(|_| IdentityError::Vault)? {
                return Err(IdentityError::Vault);
            }
            collection
                .create_item(
                    profile.label,
                    attributes(profile),
                    &entry[..],
                    false,
                    "application/octet-stream",
                )
                .map_err(|_| IdentityError::Vault)?;
            Ok(())
        }

        fn load(&self, profile: &Profile) -> Result<Entry, IdentityError> {
            let service = connect()?;
            let item = find(&service, profile)?;
            let bytes = Zeroizing::new(item.get_secret().map_err(|_| IdentityError::Vault)?);
            read_entry(&bytes)
        }

        fn forget(&self, profile: &Profile) -> Result<(), IdentityError> {
            let service = connect()?;
            find(&service, profile)?
                .delete()
                .map_err(|_| IdentityError::Vault)
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::{ffi::c_void, ptr, slice};
    use zeroize::Zeroize;

    const NOT_FOUND: i32 = -25300;
    const DUPLICATE: i32 = -25299;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainAddGenericPassword(
            keychain: *mut c_void,
            service_len: u32,
            service: *const u8,
            account_len: u32,
            account: *const u8,
            password_len: u32,
            password: *const c_void,
            item: *mut *mut c_void,
        ) -> i32;
        fn SecKeychainFindGenericPassword(
            keychain: *const c_void,
            service_len: u32,
            service: *const u8,
            account_len: u32,
            account: *const u8,
            password_len: *mut u32,
            password: *mut *mut c_void,
            item: *mut *mut c_void,
        ) -> i32;
        fn SecKeychainItemDelete(item: *mut c_void) -> i32;
        fn SecKeychainItemFreeContent(attributes: *mut c_void, data: *mut c_void) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: *const c_void);
    }

    fn status(code: i32) -> Result<(), IdentityError> {
        match code {
            0 => Ok(()),
            NOT_FOUND => Err(IdentityError::Missing),
            DUPLICATE => Err(IdentityError::Exists),
            _ => Err(IdentityError::Vault),
        }
    }

    fn find(
        profile: &Profile,
        len: *mut u32,
        data: *mut *mut c_void,
        item: *mut *mut c_void,
    ) -> Result<(), IdentityError> {
        status(unsafe {
            SecKeychainFindGenericPassword(
                ptr::null(),
                profile.service.len() as u32,
                profile.service.as_ptr(),
                profile.account.len() as u32,
                profile.account.as_ptr(),
                len,
                data,
                item,
            )
        })
    }

    impl Vault for Native {
        fn save_new(&self, profile: &Profile, entry: &Entry) -> Result<(), IdentityError> {
            let mut item = ptr::null_mut();
            match find(profile, ptr::null_mut(), ptr::null_mut(), &mut item) {
                Ok(()) => {
                    if !item.is_null() {
                        unsafe { CFRelease(item) };
                    }
                    return Err(IdentityError::Exists);
                }
                Err(IdentityError::Missing) => {}
                Err(error) => return Err(error),
            }
            status(unsafe {
                SecKeychainAddGenericPassword(
                    ptr::null_mut(),
                    profile.service.len() as u32,
                    profile.service.as_ptr(),
                    profile.account.len() as u32,
                    profile.account.as_ptr(),
                    entry.len() as u32,
                    entry.as_ptr().cast(),
                    ptr::null_mut(),
                )
            })
        }

        fn load(&self, profile: &Profile) -> Result<Entry, IdentityError> {
            let mut len = 0;
            let mut data = ptr::null_mut();
            find(profile, &mut len, &mut data, ptr::null_mut())?;
            if data.is_null() {
                return Err(IdentityError::Invalid);
            }
            unsafe {
                let result = if len as usize == ENTRY_LEN {
                    let bytes = slice::from_raw_parts_mut(data.cast(), ENTRY_LEN);
                    let result = read_entry(bytes);
                    bytes.zeroize();
                    result
                } else {
                    Err(IdentityError::Invalid)
                };
                SecKeychainItemFreeContent(ptr::null_mut(), data);
                result
            }
        }

        fn forget(&self, profile: &Profile) -> Result<(), IdentityError> {
            let mut item = ptr::null_mut();
            find(profile, ptr::null_mut(), ptr::null_mut(), &mut item)?;
            if item.is_null() {
                return Err(IdentityError::Vault);
            }
            unsafe {
                let result = status(SecKeychainItemDelete(item));
                CFRelease(item);
                result
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl Native {
    pub(super) fn with_profile<T>(
        &self,
        _: &Profile,
        _: impl FnOnce() -> T,
    ) -> Result<T, IdentityError> {
        Err(IdentityError::Vault)
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl Vault for Native {
    fn save_new(&self, _: &Profile, _: &Entry) -> Result<(), IdentityError> {
        Err(IdentityError::Vault)
    }

    fn load(&self, _: &Profile) -> Result<Entry, IdentityError> {
        Err(IdentityError::Vault)
    }

    fn forget(&self, _: &Profile) -> Result<(), IdentityError> {
        Err(IdentityError::Vault)
    }
}
