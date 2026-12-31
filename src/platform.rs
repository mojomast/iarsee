//! Platform-specific paths, shortcuts, and OS integration boundaries.

use std::path::{Path, PathBuf};

pub const IS_MACOS: bool = cfg!(target_os = "macos");

pub fn primary_modifier(modifiers: &gpui_kit::Modifiers) -> bool {
    if IS_MACOS {
        modifiers.platform
    } else {
        modifiers.control
    }
}

pub fn about_tagline() -> &'static str {
    if cfg!(target_os = "macos") {
        "An IRC client for macOS. Made for the people behind the nicks."
    } else if cfg!(windows) {
        "An IRC client for Windows. Made for the people behind the nicks."
    } else {
        "An IRC client. Made for the people behind the nicks."
    }
}

pub fn edition_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "MACOS EDITION"
    } else if cfg!(windows) {
        "WINDOWS EDITION"
    } else {
        "DESKTOP EDITION"
    }
}

pub fn native_denied_message() -> &'static str {
    if cfg!(windows) {
        "Native app locked. Pass --native-app and the absolute path of the trusted .exe."
    } else {
        "Native app locked. Pass --native-app and the absolute path of the trusted executable."
    }
}

pub fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Directory for persistent local data (SQLite database, preferences).
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("IARSEE_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("iarsee");
        }
    }
    PathBuf::from("data")
}

/// Path to the local SQLite database for preferences and opt-in channel history.
pub fn database_path() -> PathBuf {
    data_dir().join("iarsee.sqlite3")
}

/// Directory for macOS caches (`~/Library/Caches/iarsee`).
#[allow(dead_code)]
pub fn cache_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(home)
                .join("Library")
                .join("Caches")
                .join("iarsee");
        }
    }
    data_dir().join("cache")
}

/// User-writable themes directory on macOS (`~/Library/Application Support/iarsee/themes`).
pub fn user_themes_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        Some(data_dir().join("themes"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Resolve a bundled resource directory (`themes` or `plugins`) independently of the working directory.
/// On macOS, searches:
/// 1. `<Bundle>.app/Contents/Resources/<subdir>` when launched from an application bundle
/// 2. `<executable_dir>/<subdir>`
/// 3. `./<subdir>` (for `cargo run` / source checkouts)
pub fn resource_dir(subdir: &str) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(found) = resolve_bundle_resource(&exe, subdir) {
                return found;
            }
            if let Some(dir) = exe.parent() {
                let sibling = dir.join(subdir);
                if sibling.is_dir() {
                    return sibling;
                }
            }
        }
    }
    PathBuf::from(subdir)
}

#[cfg(any(target_os = "macos", test))]
fn resolve_bundle_resource(exe: &Path, subdir: &str) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()? != "Contents" {
        return None;
    }
    let candidate = contents_dir.join("Resources").join(subdir);
    candidate.is_dir().then_some(candidate)
}

pub fn themes_dir() -> PathBuf {
    resource_dir("themes")
}

pub fn plugins_dir() -> PathBuf {
    resource_dir("plugins")
}

pub fn user_plugins_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        Some(data_dir().join("plugins"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

pub fn writable_plugins_dir() -> PathBuf {
    user_plugins_dir().unwrap_or_else(plugins_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "iarsee-plat-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn bundle_resource_resolution_finds_contents_resources() {
        let root = temp_dir("bundle");
        let exe = root.join("iarsee.app/Contents/MacOS/iarsee");
        let themes = root.join("iarsee.app/Contents/Resources/themes");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&themes).unwrap();
        assert_eq!(resolve_bundle_resource(&exe, "themes"), Some(themes));
        assert_eq!(resolve_bundle_resource(&exe, "missing"), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_paths_use_library_locations() {
        let db = database_path();
        if std::env::var_os("IARSEE_DATA_DIR").is_none() {
            assert!(
                db.ends_with("Library/Application Support/iarsee/iarsee.sqlite3"),
                "unexpected db path: {}",
                db.display()
            );
        }
        let cache = cache_dir();
        assert!(
            cache.ends_with("Library/Caches/iarsee"),
            "unexpected cache path: {}",
            cache.display()
        );
    }

    #[cfg(unix)]
    #[test]
    fn executable_check_requires_execute_bit() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("exec");
        let file = root.join("plugin");
        std::fs::write(&file, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_executable_file(&file));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(is_executable_file(&file));
        let _ = std::fs::remove_dir_all(root);
    }
}
