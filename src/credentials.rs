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

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    const LINUX_ERROR: &str = "Linux Secret Service keyring unavailable. Install libsecret-tools and unlock a Secret Service keyring (GNOME Keyring / KWallet).";

    fn secret_tool() -> Command {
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
        if password.is_empty() || password.contains('\0') || password.len() > 2560 {
            return Err("Enter a valid SASL password of at most 2560 bytes.".into());
        }
        let mut child = secret_tool()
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
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(password.as_bytes())
                .map_err(|_| LINUX_ERROR.to_string())?;
        }
        let status = child.wait().map_err(|_| LINUX_ERROR.to_string())?;
        if !status.success() {
            return Err(LINUX_ERROR.into());
        }
        Ok(())
    }

    pub fn load(profile: &Profile) -> Result<String, String> {
        let name = target(profile)?;
        let output = secret_tool()
            .args(["lookup", "service", "iarsee", "target", &name])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|_| LINUX_ERROR.to_string())?;
        if !output.status.success() {
            return Err(LINUX_ERROR.into());
        }
        let value = String::from_utf8(output.stdout).map_err(|_| ERROR.to_string())?;
        let trimmed = value.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() || trimmed.len() > 2560 || trimmed.contains('\0') {
            return Err(ERROR.into());
        }
        Ok(trimmed.to_owned())
    }

    pub(super) fn classify_clear_output(code: Option<i32>, stderr: &[u8]) -> Result<(), String> {
        match code {
            Some(0) => Ok(()),
            // libsecret's `secret-tool clear` exits 1 with empty stderr when no item matched,
            // and prints a diagnostic to stderr on Secret Service / D-Bus errors.
            Some(1) if stderr.is_empty() => Ok(()),
            _ => Err(LINUX_ERROR.into()),
        }
    }

    pub fn forget(profile: &Profile) -> Result<(), String> {
        if !profile.tls {
            return Ok(());
        }
        let name = target(profile)?;
        match secret_tool()
            .args(["clear", "service", "iarsee", "target", &name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .output()
        {
            Ok(out) => classify_clear_output(out.status.code(), &out.stderr),
            // If secret-tool is not installed, no Secret Service login could have been saved.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(LINUX_ERROR.into()),
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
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

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_clear_distinguishes_missing_entry_from_keyring_error() {
        assert!(platform::classify_clear_output(Some(0), b"").is_ok());
        assert!(platform::classify_clear_output(Some(1), b"").is_ok());
        assert!(
            platform::classify_clear_output(Some(1), b"secret-tool: Cannot autolaunch D-Bus\n")
                .is_err()
        );
        assert!(platform::classify_clear_output(Some(2), b"").is_err());
        assert!(platform::classify_clear_output(None, b"").is_err());
    }
}
