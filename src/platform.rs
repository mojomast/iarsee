//! Platform-specific directories, shortcuts, and native executable checks.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

#[cfg(unix)]
const APP_DIR: &str = "iarsee";

pub const IS_MACOS: bool = cfg!(target_os = "macos");

pub fn primary_modifier(modifiers: &gpui_kit::Modifiers) -> bool {
    if IS_MACOS {
        modifiers.platform
    } else {
        modifiers.control
    }
}

#[cfg(unix)]
fn absolute_env(var: &str) -> Option<PathBuf> {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn xdg_dir(var: &str, home_suffix: &str) -> PathBuf {
    absolute_env(var)
        .or_else(|| absolute_env("HOME").map(|home| home.join(home_suffix)))
        .map_or_else(|| PathBuf::from("data"), |base| base.join(APP_DIR))
}

pub fn data_dir() -> PathBuf {
    if let Some(dir) = env::var_os("IARSEE_DATA_DIR").filter(|value| !value.is_empty()) {
        return PathBuf::from(dir);
    }
    #[cfg(target_os = "macos")]
    {
        absolute_env("HOME").map_or_else(
            || PathBuf::from("data"),
            |home| {
                home.join("Library")
                    .join("Application Support")
                    .join(APP_DIR)
            },
        )
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        xdg_dir("XDG_DATA_HOME", ".local/share")
    }
    #[cfg(not(unix))]
    {
        PathBuf::from("data")
    }
}

pub fn database_path() -> PathBuf {
    data_dir().join("iarsee.sqlite3")
}

pub fn writable_plugins_dir() -> PathBuf {
    #[cfg(unix)]
    {
        data_dir().join("plugins")
    }
    #[cfg(not(unix))]
    {
        PathBuf::from("plugins")
    }
}

/// Plugin roots in descending priority, starting with the install destination.
pub fn plugin_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![writable_plugins_dir()];
    dirs.extend(bundled_dirs("plugins"));
    deduplicate(dirs)
}

/// Theme roots in descending priority, starting with user overrides on Unix.
pub fn theme_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(all(unix, not(target_os = "macos")))]
    dirs.push(xdg_dir("XDG_CONFIG_HOME", ".config").join("themes"));
    #[cfg(unix)]
    dirs.push(data_dir().join("themes"));
    dirs.extend(bundled_dirs("themes"));
    deduplicate(dirs)
}

pub fn catalog_dir() -> PathBuf {
    bundled_dirs("catalog")
        .into_iter()
        .find(|dir| dir.is_dir())
        .unwrap_or_else(|| PathBuf::from("catalog"))
}

fn deduplicate(mut dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|dir| seen.insert(fs::canonicalize(dir).unwrap_or_else(|_| dir.clone())));
    dirs
}

#[cfg(target_os = "macos")]
fn bundled_dirs(kind: &str) -> Vec<PathBuf> {
    let bundled = env::current_exe().ok().and_then(|exe| {
        bundle_resource(&exe, kind).or_else(|| {
            exe.parent()
                .map(|dir| dir.join(kind))
                .filter(|dir| dir.is_dir())
        })
    });
    vec![bundled.unwrap_or_else(|| PathBuf::from(kind))]
}

#[cfg(any(target_os = "macos", test))]
fn bundle_resource(exe: &Path, kind: &str) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    if macos.file_name()? != "MacOS" || contents.file_name()? != "Contents" {
        return None;
    }
    let resource = contents.join("Resources").join(kind);
    resource.is_dir().then_some(resource)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn bundled_dirs(kind: &str) -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from(kind)];
    if let Ok(exe) = env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        dirs.push(exe_dir.join(kind));
        if let Some(prefix) = exe_dir.parent() {
            dirs.push(prefix.join("share").join(APP_DIR).join(kind));
        }
    }
    let data_dirs = env::var_os("XDG_DATA_DIRS")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(
        env::split_paths(&data_dirs)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(APP_DIR).join(kind)),
    );
    dirs
}

#[cfg(not(unix))]
fn bundled_dirs(kind: &str) -> Vec<PathBuf> {
    vec![PathBuf::from(kind)]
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

pub fn validate_native_executable(path: &Path) -> Result<(), &'static str> {
    let denied = if cfg!(target_os = "linux") {
        "Native app locked. Pass --native-app and the absolute path of the trusted ELF executable."
    } else {
        "Native app locked. Pass --native-app and the absolute path of the trusted executable."
    };
    let metadata = fs::metadata(path).map_err(|_| denied)?;
    if !metadata.is_file() {
        return Err(denied);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err("Native app is not executable. Set chmod +x on the trusted binary.");
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        let mut magic = [0; 4];
        fs::File::open(path)
            .and_then(|mut file| file.read_exact(&mut magic))
            .map_err(|_| denied)?;
        if magic != *b"\x7fELF" {
            return Err("Native app is not a valid Linux ELF executable.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_resource_resolution_finds_contents_resources() {
        let root =
            PathBuf::from("target").join(format!("iarsee-bundle-test-{}", std::process::id()));
        let exe = root.join("iarsee.app/Contents/MacOS/iarsee");
        let catalog = root.join("iarsee.app/Contents/Resources/catalog");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::create_dir_all(&catalog).unwrap();
        assert_eq!(bundle_resource(&exe, "catalog"), Some(catalog));
        assert_eq!(bundle_resource(&exe, "missing"), None);
        fs::remove_dir_all(root).unwrap();
    }
}
