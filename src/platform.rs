//! Platform-specific directories, permissions, resource discovery and native
//! plugin executable helpers.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const APP_DIR: &str = "iarsee";

#[cfg(unix)]
fn xdg_dir(var: &str, fallback_suffix: &[&str]) -> PathBuf {
    if let Some(value) = env::var_os(var) {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return path.join(APP_DIR);
        }
    }
    if let Some(home) = env::var_os("HOME") {
        let mut path = PathBuf::from(home);
        if path.is_absolute() {
            for part in fallback_suffix {
                path.push(part);
            }
            path.push(APP_DIR);
            return path;
        }
    }
    PathBuf::from("data")
}

#[cfg(unix)]
pub fn config_dir() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", &[".config"])
}

#[cfg(not(unix))]
pub fn config_dir() -> PathBuf {
    PathBuf::from("data")
}

#[cfg(unix)]
pub fn data_dir() -> PathBuf {
    xdg_dir("XDG_DATA_HOME", &[".local", "share"])
}

#[cfg(not(unix))]
pub fn data_dir() -> PathBuf {
    PathBuf::from("data")
}

#[cfg(unix)]
#[allow(dead_code)]
pub fn state_dir() -> PathBuf {
    xdg_dir("XDG_STATE_HOME", &[".local", "state"])
}

#[cfg(not(unix))]
#[allow(dead_code)]
pub fn state_dir() -> PathBuf {
    PathBuf::from("data")
}

#[cfg(unix)]
#[allow(dead_code)]
pub fn cache_dir() -> PathBuf {
    xdg_dir("XDG_CACHE_HOME", &[".cache"])
}

#[cfg(not(unix))]
#[allow(dead_code)]
pub fn cache_dir() -> PathBuf {
    PathBuf::from("data")
}

pub fn database_path() -> PathBuf {
    data_dir().join("iarsee.sqlite3")
}

pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn harden_private_file(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.exists() {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn push_higher_precedence(dirs: &mut Vec<PathBuf>, seen: &mut Vec<PathBuf>, candidate: PathBuf) {
    let key = fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
    if let Some(pos) = seen.iter().position(|existing| existing == &key) {
        dirs.remove(pos);
        seen.remove(pos);
    }
    seen.push(key);
    dirs.push(candidate);
}

/// Resource search directories ordered from lowest to highest precedence
/// (system/bundled first, then executable-relative, then working directory, then user directories).
pub fn resource_dirs(kind: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen = Vec::new();

    #[cfg(unix)]
    {
        let raw = env::var_os("XDG_DATA_DIRS")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let xdg_entries: Vec<_> = env::split_paths(&raw).collect();
        for base in xdg_entries.into_iter().rev() {
            if base.is_absolute() {
                push_higher_precedence(&mut dirs, &mut seen, base.join(APP_DIR).join(kind));
            }
        }
    }

    if let Ok(exe) = env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        #[cfg(unix)]
        if let Some(prefix) = exe_dir.parent() {
            push_higher_precedence(
                &mut dirs,
                &mut seen,
                prefix.join("share").join(APP_DIR).join(kind),
            );
        }
        push_higher_precedence(&mut dirs, &mut seen, exe_dir.join(kind));
    }

    push_higher_precedence(&mut dirs, &mut seen, PathBuf::from(kind));

    #[cfg(unix)]
    {
        push_higher_precedence(&mut dirs, &mut seen, data_dir().join(kind));
        if kind == "themes" {
            push_higher_precedence(&mut dirs, &mut seen, config_dir().join(kind));
        }
    }

    dirs
}

pub fn theme_dirs() -> Vec<PathBuf> {
    resource_dirs("themes")
}

pub fn plugin_dirs() -> Vec<PathBuf> {
    resource_dirs("plugins")
}

pub fn native_component_stem(component: &str) -> Option<&str> {
    #[cfg(windows)]
    {
        component
            .strip_suffix(".exe")
            .or_else(|| (!component.contains('.')).then_some(component))
    }
    #[cfg(not(windows))]
    {
        (!component.contains('.')).then_some(component)
    }
}

pub fn is_native_component(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str());
    !matches!(ext, Some("wasm" | "wat"))
}

pub fn resolve_component_path(package_dir: &Path, component: &str) -> PathBuf {
    #[cfg(windows)]
    {
        if !component.contains('.') {
            return package_dir.join(format!("{component}.exe"));
        }
    }
    package_dir.join(component)
}

pub fn native_auth_hint() -> &'static str {
    #[cfg(windows)]
    {
        "Native app locked. Pass --native-app and the absolute path of the trusted executable."
    }
    #[cfg(not(windows))]
    {
        "Native app locked. Pass --native-app and the absolute path of the trusted ELF executable."
    }
}

pub fn validate_native_executable(path: &Path) -> Result<(), &'static str> {
    let denied = native_auth_hint();
    if !path.is_file() {
        return Err(denied);
    }
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(path).map_err(|_| denied)?;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err("Native app is not executable. Set chmod +x on the trusted binary.");
        }
        let mut magic = [0u8; 4];
        let mut file = fs::File::open(path).map_err(|_| denied)?;
        file.read_exact(&mut magic).map_err(|_| denied)?;
        if magic != [0x7f, b'E', b'L', b'F'] {
            return Err("Native app is not a valid Linux ELF executable.");
        }
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(path).map_err(|_| denied)?;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err("Native app is not executable. Set chmod +x on the trusted binary.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_component_stem_accepts_extensionless_and_rejects_wasm() {
        assert_eq!(native_component_stem("poll"), Some("poll"));
        assert_eq!(native_component_stem("poll.wasm"), None);
        assert_eq!(native_component_stem("poll.wat"), None);
        #[cfg(windows)]
        assert_eq!(native_component_stem("poll.exe"), Some("poll"));
        #[cfg(not(windows))]
        assert_eq!(native_component_stem("poll.exe"), None);
    }

    #[test]
    fn is_native_component_distinguishes_wasm_and_native() {
        assert!(!is_native_component(Path::new("/tmp/pulse.wasm")));
        assert!(!is_native_component(Path::new("/tmp/tally.wat")));
        assert!(is_native_component(Path::new("/tmp/poll")));
        assert!(is_native_component(Path::new("/tmp/poll.exe")));
    }

    #[test]
    fn resource_dirs_include_cwd_and_deduplicate() {
        let dirs = theme_dirs();
        assert!(!dirs.is_empty());
        assert!(dirs.iter().any(|d| d == Path::new("themes")));
        #[cfg(unix)]
        {
            assert!(dirs.iter().any(|d| d == &config_dir().join("themes")));
            assert!(dirs.iter().any(|d| d == &data_dir().join("themes")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn private_dir_and_file_permissions_are_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let root = env::temp_dir().join(format!("iarsee-platform-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        ensure_private_dir(&root).unwrap();
        let dir_mode = fs::metadata(&root).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);

        let file = root.join("secret.sqlite3");
        fs::write(&file, b"test").unwrap();
        harden_private_file(&file).unwrap();
        let file_mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o600);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn validate_native_executable_checks_elf_and_mode() {
        use std::os::unix::fs::PermissionsExt;
        let root = env::temp_dir().join(format!("iarsee-elf-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let script = root.join("not-elf");
        fs::write(&script, b"#!/bin/sh\necho hi\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(validate_native_executable(&script).is_err());

        let non_exec = root.join("no-exec");
        fs::write(&non_exec, b"\x7fELF\x02\x01\x01\x00").unwrap();
        fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(validate_native_executable(&non_exec).is_err());

        let fake_elf = root.join("valid-elf");
        fs::write(&fake_elf, b"\x7fELF\x02\x01\x01\x00").unwrap();
        fs::set_permissions(&fake_elf, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(validate_native_executable(&fake_elf).is_ok());

        let _ = fs::remove_dir_all(&root);
    }
}
