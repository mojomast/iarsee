//! Native app approval and the ordinary-process command helper.
//! Hold the verified image open through launch to deny concurrent writes/deletes on Windows.
//! On Unix this checks the image but does not lock it against local replacement.
use super::is_link;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};
use tokio::process::Command;

const MAX_EXE: u64 = 128 * 1024 * 1024;

fn inspect(path: &Path) -> io::Result<(File, String)> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ only; don't follow a final reparse point.
        options.share_mode(1).custom_flags(0x0020_0000);
    }
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_link(&metadata) || !(1..=MAX_EXE).contains(&metadata.len()) {
        return Err(io::Error::other("Invalid native app file"));
    }
    let mut hash = Sha256::new();
    #[cfg(unix)]
    let prefix_len = {
        let mode = metadata.permissions().mode();
        if mode & 0o111 == 0 || mode & 0o6000 != 0 {
            return Err(io::Error::other(
                "Expected an executable without setuid or setgid bits",
            ));
        }
        let mut magic = [0; 4];
        file.read_exact(&mut magic)?;
        #[cfg(target_os = "linux")]
        if magic != *b"\x7fELF" {
            return Err(io::Error::other("Expected a Linux ELF executable"));
        }
        #[cfg(target_os = "macos")]
        if !matches!(
            u32::from_be_bytes(magic),
            0xfeed_face
                | 0xcefa_edfe
                | 0xfeed_facf
                | 0xcffa_edfe
                | 0xcafe_babe
                | 0xbeba_feca
                | 0xcafe_babf
                | 0xbfba_feca
        ) {
            return Err(io::Error::other("Expected a macOS Mach-O executable"));
        }
        hash.update(magic);
        magic.len() as u64
    };
    #[cfg(not(unix))]
    let prefix_len = 0;
    let size = prefix_len + io::copy(&mut file.by_ref().take(MAX_EXE + 1 - prefix_len), &mut hash)?;
    if size != metadata.len() {
        return Err(io::Error::other("Native app size changed"));
    }
    Ok((file, format!("{:x}", hash.finalize())))
}

pub(super) fn fingerprint(path: &Path) -> Option<String> {
    inspect(path).ok().map(|(_, digest)| digest)
}

pub(super) fn verified_file(path: &Path, expected: Option<&str>) -> Result<File, String> {
    let (guard, digest) = inspect(path).map_err(|_| "Cannot read native app")?;
    if expected != Some(&digest) {
        return Err("Native app changed. Restart iarsee and review the new file.".into());
    }
    Ok(guard)
}

pub(super) fn command(path: &Path) -> Command {
    let mut command = Command::new(path);
    command.env_clear();
    // No PATH search, parent credentials, proxy settings or developer tokens.
    #[cfg(windows)]
    for key in ["SystemRoot", "WINDIR", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_is_for_one_executable_image() {
        #[cfg(not(unix))]
        let path = Path::new(file!());
        #[cfg(unix)]
        let path = Path::new("/bin/ls");
        let digest = fingerprint(path).unwrap();
        assert_eq!(digest.len(), 64);
        assert!(verified_file(path, Some(&digest)).is_ok());
        assert!(verified_file(path, Some("different")).is_err());
        assert!(verified_file(path, None).is_err());
    }
}
