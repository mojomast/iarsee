//! Explicit, identity-bound storage of SASL passwords in the native credential store.
use crate::profiles::Profile;
use sha2::{Digest, Sha256};

const ERROR: &str = "Credential Manager operation failed.";

#[cfg(windows)]
pub const PROVIDER: &str = "Windows Credential Manager";
#[cfg(target_os = "linux")]
pub const PROVIDER: &str = "Secret Service";
#[cfg(target_os = "macos")]
pub const PROVIDER: &str = "macOS Keychain";
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub const PROVIDER: &str = "Unavailable";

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

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    const LINUX_ERROR: &str =
        "Secret Service operation failed; install secret-tool and unlock the keyring.";

    fn tool() -> Command {
        let mut cmd = Command::new("secret-tool");
        cmd.env_clear();
        for key in [
            "PATH",
            "HOME",
            "USER",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
            "DISPLAY",
            "WAYLAND_DISPLAY",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd
    }

    pub fn save(profile: &Profile, password: &str) -> Result<(), String> {
        let name = target(profile)?;
        // secret-tool uses line-oriented input; reject line breaks rather than silently alter a password.
        if password.is_empty() || password.contains(['\0', '\r', '\n']) || password.len() > 2560 {
            return Err(
                "Enter a valid SASL password of at most 2560 bytes without line breaks.".into(),
            );
        }
        let mut child = tool()
            .args([
                "store",
                "--label=iarsee SASL login",
                "service",
                "iarsee",
                "target",
                &name,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| LINUX_ERROR.to_string())?;
        let written = child.stdin.take().ok_or(LINUX_ERROR).and_then(|mut stdin| {
            stdin
                .write_all(password.as_bytes())
                .map_err(|_| LINUX_ERROR)
        });
        let status = child.wait().map_err(|_| LINUX_ERROR.to_string())?;
        if written.is_err() || !status.success() {
            return Err(LINUX_ERROR.into());
        }
        Ok(())
    }

    pub fn load(profile: &Profile) -> Result<String, String> {
        let name = target(profile)?;
        let output = tool()
            .args(["lookup", "service", "iarsee", "target", &name])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|_| LINUX_ERROR.to_string())?;
        if !output.status.success() {
            return Err(LINUX_ERROR.into());
        }
        let mut value = String::from_utf8(output.stdout).map_err(|_| ERROR.to_string())?;
        if value.ends_with('\n') {
            value.pop();
        }
        if value.is_empty() || value.len() > 2560 || value.contains(['\0', '\r', '\n']) {
            return Err(ERROR.into());
        }
        Ok(value)
    }

    pub(super) fn classify_clear_output(code: Option<i32>, stderr: &[u8]) -> Result<(), String> {
        match code {
            Some(0) => Ok(()),
            // No match is a normal outcome when removing a passwordless profile.
            Some(1) if stderr.is_empty() => Ok(()),
            _ => Err(LINUX_ERROR.into()),
        }
    }

    pub fn forget(profile: &Profile) -> Result<(), String> {
        if !profile.tls {
            return Ok(());
        }
        let name = target(profile)?;
        match tool()
            .args(["clear", "service", "iarsee", "target", &name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .output()
        {
            Ok(out) => classify_clear_output(out.status.code(), &out.stderr),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(LINUX_ERROR.into()),
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::{ffi::c_void, ptr, slice};

    const SERVICE: &[u8] = b"com.mojomast.iarsee";
    const NOT_FOUND: i32 = -25300;
    const KEYCHAIN_ERROR: &str = "macOS Keychain operation failed.";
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
        fn SecKeychainItemModifyAttributesAndData(
            item: *mut c_void,
            attributes: *const c_void,
            len: u32,
            data: *const c_void,
        ) -> i32;
        fn SecKeychainItemDelete(item: *mut c_void) -> i32;
        fn SecKeychainItemFreeContent(attributes: *mut c_void, data: *mut c_void) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: *const c_void);
    }

    unsafe fn find(
        account: &str,
        len: *mut u32,
        data: *mut *mut c_void,
        item: *mut *mut c_void,
    ) -> i32 {
        unsafe {
            SecKeychainFindGenericPassword(
                ptr::null(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                len,
                data,
                item,
            )
        }
    }

    pub fn save(profile: &Profile, password: &str) -> Result<(), String> {
        let account = target(profile)?;
        if password.is_empty() || password.contains('\0') || password.len() > 2560 {
            return Err("Enter a valid SASL password of at most 2560 bytes.".into());
        }
        let mut item = ptr::null_mut();
        let status = unsafe { find(&account, ptr::null_mut(), ptr::null_mut(), &mut item) };
        let status = if status == 0 && !item.is_null() {
            unsafe {
                let status = SecKeychainItemModifyAttributesAndData(
                    item,
                    ptr::null(),
                    password.len() as u32,
                    password.as_ptr().cast(),
                );
                CFRelease(item);
                status
            }
        } else if status == NOT_FOUND {
            unsafe {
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
            }
        } else {
            return Err(KEYCHAIN_ERROR.into());
        };
        if status == 0 {
            Ok(())
        } else {
            Err(KEYCHAIN_ERROR.into())
        }
    }

    pub fn load(profile: &Profile) -> Result<String, String> {
        let account = target(profile)?;
        let mut len = 0;
        let mut data = ptr::null_mut();
        let status = unsafe { find(&account, &mut len, &mut data, ptr::null_mut()) };
        if status != 0 || data.is_null() {
            return Err(KEYCHAIN_ERROR.into());
        }
        let result = unsafe {
            if len == 0 || len > 2560 {
                Err(KEYCHAIN_ERROR.into())
            } else {
                match std::str::from_utf8(slice::from_raw_parts(data.cast::<u8>(), len as usize)) {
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
        let mut item = ptr::null_mut();
        let status = unsafe { find(&account, ptr::null_mut(), ptr::null_mut(), &mut item) };
        if status == NOT_FOUND {
            return Ok(());
        }
        if status != 0 || item.is_null() {
            return Err(KEYCHAIN_ERROR.into());
        }
        let status = unsafe {
            let status = SecKeychainItemDelete(item);
            CFRelease(item);
            status
        };
        if status == 0 || status == NOT_FOUND {
            Ok(())
        } else {
            Err(KEYCHAIN_ERROR.into())
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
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
    #[cfg(target_os = "linux")]
    fn linux_clear_distinguishes_missing_entry_from_keyring_error() {
        assert!(platform::classify_clear_output(Some(0), b"").is_ok());
        assert!(platform::classify_clear_output(Some(1), b"").is_ok());
        assert!(platform::classify_clear_output(Some(1), b"Keyring locked").is_err());
        assert!(platform::classify_clear_output(Some(2), b"").is_err());
        assert!(platform::classify_clear_output(None, b"").is_err());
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
