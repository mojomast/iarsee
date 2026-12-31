//! Explicit, identity-bound storage of SASL passwords in Windows Credential Manager.
use crate::profiles::Profile;
use sha2::{Digest, Sha256};

const ERROR: &str = "Credential Manager operation failed.";

// Hash length-prefixed fields: Windows credential target names are case-insensitive,
// whereas SASL account names need not be. Do not fold login identities.
pub(crate) fn target(profile: &Profile) -> Result<String, String> {
    let profile = profile
        .clone()
        .normalized()
        .map_err(|_| ERROR.to_string())?;
    if !profile.tls {
        return Err("Saved login requires a TLS profile.".into());
    }
    let account = if profile.account.is_empty() {
        &profile.nick
    } else {
        &profile.account
    };
    let mut hash = Sha256::new();
    for field in [
        profile.host.as_bytes(),
        &profile.port.to_be_bytes(),
        profile.nick.as_bytes(),
        account.as_bytes(),
    ] {
        hash.update((field.len() as u64).to_be_bytes());
        hash.update(field);
    }
    Ok(format!("Iarsee/TLS-SASL/v1/{:x}", hash.finalize()))
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{ffi::c_void, ptr, slice};
    use windows_sys::Win32::{
        Foundation::{ERROR_NOT_FOUND, GetLastError},
        Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
            CredReadW, CredWriteW,
        },
    };

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(Some(0)).collect()
    }

    pub fn save(profile: &Profile, password: &str) -> Result<(), String> {
        let mut name = wide(&target(profile)?);
        if password.is_empty() || password.contains('\0') || password.len() > 2560 {
            return Err("Enter a valid SASL password of at most 2560 bytes.".into());
        }
        let credential = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            Comment: ptr::null_mut(),
            LastWritten: Default::default(),
            CredentialBlobSize: password.len() as u32,
            CredentialBlob: password.as_ptr() as *mut u8,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: ptr::null_mut(),
            TargetAlias: ptr::null_mut(),
            UserName: ptr::null_mut(),
        };
        // CredWriteW copies the blob before returning; it replaces the same target on rotation.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            return Err(ERROR.into());
        }
        Ok(())
    }

    pub fn load(profile: &Profile) -> Result<String, String> {
        let name = wide(&target(profile)?);
        let mut credential: *mut CREDENTIALW = ptr::null_mut();
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
            return Err(ERROR.into());
        }
        // Validate external data before copying it, and free the Windows allocation on every path.
        let result = unsafe {
            let c = &*credential;
            if c.CredentialBlobSize == 0
                || c.CredentialBlobSize > 2560
                || c.CredentialBlob.is_null()
            {
                Err(ERROR.into())
            } else {
                let bytes = slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
                match std::str::from_utf8(bytes) {
                    Ok(value) if !value.contains('\0') => Ok(value.to_owned()),
                    _ => Err(ERROR.into()),
                }
            }
        };
        unsafe { CredFree(credential as *const c_void) };
        result
    }

    pub fn forget(profile: &Profile) -> Result<(), String> {
        if !profile.tls {
            return Ok(());
        }
        let name = wide(&target(profile)?);
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0
            && unsafe { GetLastError() } != ERROR_NOT_FOUND
        {
            return Err(ERROR.into());
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::{ffi::c_void, ptr, slice};

    const SERVICE: &[u8] = b"com.mojomast.iarsee";
    const ERR_SEC_SUCCESS: i32 = 0;
    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
    const KEYCHAIN_ERROR: &str = "macOS Keychain operation failed.";

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainAddGenericPassword(
            keychain: *mut c_void,
            service_name_length: u32,
            service_name: *const u8,
            account_name_length: u32,
            account_name: *const u8,
            password_length: u32,
            password_data: *const c_void,
            item_ref: *mut *mut c_void,
        ) -> i32;

        fn SecKeychainFindGenericPassword(
            keychain_or_array: *const c_void,
            service_name_length: u32,
            service_name: *const u8,
            account_name_length: u32,
            account_name: *const u8,
            password_length: *mut u32,
            password_data: *mut *mut c_void,
            item_ref: *mut *mut c_void,
        ) -> i32;

        fn SecKeychainItemModifyAttributesAndData(
            item_ref: *mut c_void,
            attr_list: *const c_void,
            length: u32,
            data: *const c_void,
        ) -> i32;

        fn SecKeychainItemDelete(item_ref: *mut c_void) -> i32;

        fn SecKeychainItemFreeContent(attr_list: *mut c_void, data: *mut c_void) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    pub fn save(profile: &Profile, password: &str) -> Result<(), String> {
        let account = target(profile)?;
        if password.is_empty() || password.contains('\0') || password.len() > 2560 {
            return Err("Enter a valid SASL password of at most 2560 bytes.".into());
        }
        let mut item: *mut c_void = ptr::null_mut();
        let find_status = unsafe {
            SecKeychainFindGenericPassword(
                ptr::null(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut item,
            )
        };
        if find_status == ERR_SEC_SUCCESS && !item.is_null() {
            let status = unsafe {
                let s = SecKeychainItemModifyAttributesAndData(
                    item,
                    ptr::null(),
                    password.len() as u32,
                    password.as_ptr().cast(),
                );
                CFRelease(item);
                s
            };
            return if status == ERR_SEC_SUCCESS {
                Ok(())
            } else {
                Err(KEYCHAIN_ERROR.into())
            };
        }
        let status = unsafe {
            SecKeychainAddGenericPassword(
                ptr::null_mut(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                password.len() as u32,
                password.as_ptr().cast(),
                ptr::null_mut(),
            )
        };
        if status == ERR_SEC_SUCCESS {
            Ok(())
        } else {
            Err(KEYCHAIN_ERROR.into())
        }
    }

    pub fn load(profile: &Profile) -> Result<String, String> {
        let account = target(profile)?;
        let mut len: u32 = 0;
        let mut data: *mut c_void = ptr::null_mut();
        let status = unsafe {
            SecKeychainFindGenericPassword(
                ptr::null(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                &mut len,
                &mut data,
                ptr::null_mut(),
            )
        };
        if status != ERR_SEC_SUCCESS || data.is_null() {
            return Err(KEYCHAIN_ERROR.into());
        }
        let result = unsafe {
            if len == 0 || len > 2560 {
                Err(KEYCHAIN_ERROR.into())
            } else {
                let bytes = slice::from_raw_parts(data.cast::<u8>(), len as usize);
                match std::str::from_utf8(bytes) {
                    Ok(value) if !value.contains('\0') => Ok(value.to_owned()),
                    _ => Err(KEYCHAIN_ERROR.into()),
                }
            }
        };
        unsafe {
            SecKeychainItemFreeContent(ptr::null_mut(), data);
        }
        result
    }

    pub fn forget(profile: &Profile) -> Result<(), String> {
        if !profile.tls {
            return Ok(());
        }
        let account = target(profile)?;
        let mut item: *mut c_void = ptr::null_mut();
        let status = unsafe {
            SecKeychainFindGenericPassword(
                ptr::null(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut item,
            )
        };
        if status == ERR_SEC_ITEM_NOT_FOUND {
            return Ok(());
        }
        if status != ERR_SEC_SUCCESS || item.is_null() {
            return Err(KEYCHAIN_ERROR.into());
        }
        let del_status = unsafe {
            let s = SecKeychainItemDelete(item);
            CFRelease(item);
            s
        };
        if del_status == ERR_SEC_SUCCESS || del_status == ERR_SEC_ITEM_NOT_FOUND {
            Ok(())
        } else {
            Err(KEYCHAIN_ERROR.into())
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::*;
    pub fn save(_: &Profile, _: &str) -> Result<(), String> {
        Err(ERROR.into())
    }
    pub fn load(_: &Profile) -> Result<String, String> {
        Err(ERROR.into())
    }
    pub fn forget(profile: &Profile) -> Result<(), String> {
        if profile.tls {
            Err(ERROR.into())
        } else {
            Ok(())
        }
    }
}

pub(crate) use platform::{forget, load, save};

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Profile {
        Profile {
            host: "IRC.Example".into(),
            port: 6697,
            tls: true,
            nick: "Nick".into(),
            channels: vec![],
            account: "Account".into(),
        }
    }

    #[test]
    fn targets_bind_every_login_field_without_case_collisions() {
        let p = profile();
        let key = target(&p).unwrap();
        let mut changed = p.clone();
        changed.host = "irc.example".into();
        assert_eq!(key, target(&changed).unwrap());
        changed = p.clone();
        changed.host = "other.example".into();
        assert_ne!(key, target(&changed).unwrap());
        changed = p.clone();
        changed.port = 7000;
        assert_ne!(key, target(&changed).unwrap());
        changed = p.clone();
        changed.nick = "nick".into();
        assert_ne!(key, target(&changed).unwrap());
        changed = p.clone();
        changed.account = "account".into();
        assert_ne!(key, target(&changed).unwrap());
        changed = p.clone();
        changed.tls = false;
        assert!(target(&changed).is_err());
        changed = p.clone();
        changed.channels = vec!["#elsewhere".into()];
        assert_eq!(key, target(&changed).unwrap());
    }

    #[test]
    fn blank_account_uses_nick_as_sasl_identity() {
        let mut p = profile();
        p.account.clear();
        let key = target(&p).unwrap();
        p.account = p.nick.clone();
        assert_eq!(key, target(&p).unwrap());
    }
}
