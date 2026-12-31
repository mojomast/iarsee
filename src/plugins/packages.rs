//! Signed packages. The installer pins a publisher independently of the
//! installed files, so removing the signature cannot turn a package unsigned.
use super::{MAX_COMPONENT_BYTES, MAX_MANIFEST_BYTES, Manifest, is_link, read_bounded};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::{
    rand::SystemRandom,
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub(crate) mod marketplace;

pub(crate) const MAPLE_KEY: &str = "caaSP0FeG17HSX11i8xH9wofHz6x5bdZzBlYIgTEX08=";
pub(super) const STATE_DIR: &str = ".packages";
const MANIFEST: &str = "plugin.toml";
const SIGNATURE: &str = "package.toml";
const PIN: &str = "publisher.key";
const MAX_SIGNATURE_BYTES: usize = 1024;
const MAX_V3_WASM_BYTES: usize = 4 * 1024 * 1024;
const MAX_V3_EXE_BYTES: usize = 128 * 1024 * 1024;
const DOMAIN_V1: &[u8] = b"iarsee plugin package v1\0";
const DOMAIN_V2: &[u8] = b"iarsee plugin package v2\0";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Signature {
    version: u32,
    publisher: String,
    signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    release: Option<u64>,
}

struct Content {
    manifest: Manifest,
    manifest_bytes: Vec<u8>,
    component_bytes: Vec<u8>,
    component_hash: sha2::digest::Output<Sha256>,
}

/// A discovery snapshot: permissions and the expected component hash must
/// come from the same verified manifest, without reopening it in the caller.
pub(super) struct Verified {
    pub(super) manifest: Manifest,
    pub(super) publisher: String,
    pub(super) component_sha256: String,
}

fn read_content(dir: &Path, expected_id: Option<&str>) -> Result<Content, String> {
    let manifest_bytes = read_bounded(&dir.join(MANIFEST), MAX_MANIFEST_BYTES)?;
    let manifest = parse_manifest(&manifest_bytes, expected_id)?;
    let component_bytes = read_bounded(&dir.join(&manifest.component), component_limit(&manifest))?;
    make_content(manifest, manifest_bytes, component_bytes)
}

fn parse_manifest(bytes: &[u8], expected_id: Option<&str>) -> Result<Manifest, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "manifest is not UTF-8")?;
    let declared;
    let id = match expected_id {
        Some(id) => id,
        None => {
            declared = toml::from_str::<Manifest>(text)
                .map_err(|_| "invalid manifest syntax or fields")?;
            &declared.id
        }
    };
    let manifest = Manifest::parse(text, id)?;
    // These names are devices on Windows, even when followed by an extension.
    if device_name(id) || device_name(manifest.component.split('.').next().unwrap_or_default()) {
        return Err("Package id or component uses a reserved device name.".into());
    }
    Ok(manifest)
}

fn component_limit(manifest: &Manifest) -> usize {
    match manifest.version {
        3 if super::native_component(Path::new(&manifest.component)) => MAX_V3_EXE_BYTES,
        3 => MAX_V3_WASM_BYTES,
        _ => MAX_COMPONENT_BYTES,
    }
}

fn make_content(
    manifest: Manifest,
    manifest_bytes: Vec<u8>,
    component_bytes: Vec<u8>,
) -> Result<Content, String> {
    if component_bytes.is_empty() {
        return Err("Package component is empty.".into());
    }
    let component_hash = Sha256::digest(&component_bytes);
    Ok(Content {
        manifest,
        manifest_bytes,
        component_bytes,
        component_hash,
    })
}

fn device_name(stem: &str) -> bool {
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

fn signed_message(manifest: &[u8], component_hash: &[u8], release: Option<u64>) -> Vec<u8> {
    let mut message = Vec::with_capacity(DOMAIN_V1.len() + 72);
    if let Some(release) = release {
        message.extend_from_slice(DOMAIN_V2);
        message.extend_from_slice(&release.to_be_bytes());
    } else {
        message.extend_from_slice(DOMAIN_V1);
    }
    message.extend_from_slice(&Sha256::digest(manifest));
    message.extend_from_slice(component_hash);
    message
}

fn reviewed_snapshot(manifest: &[u8], component_hash: &[u8], release: Option<u64>) -> String {
    format!(
        "{:x}",
        Sha256::digest(signed_message(manifest, component_hash, release))
    )
}

fn decode<const N: usize>(text: &str, kind: &str) -> Result<[u8; N], String> {
    STANDARD
        .decode(text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| format!("Expected a {N}-byte {kind} in standard base64."))
}

fn parse_signature(bytes: &[u8]) -> Result<Signature, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "package.toml is not UTF-8")?;
    let envelope: Signature = toml::from_str(text).map_err(|_| "Invalid package.toml.")?;
    if !matches!(
        (envelope.version, envelope.release),
        (1, None) | (2, Some(1..))
    ) {
        return Err("Unsupported package signature format.".into());
    }
    Ok(envelope)
}

fn check_signature(
    envelope: &Signature,
    manifest: &[u8],
    component_hash: &[u8],
    key: &[u8; 32],
) -> Result<(), String> {
    if &decode::<32>(&envelope.publisher, "publisher key")? != key {
        return Err("Package publisher does not match the trusted key.".into());
    }
    let signature = decode::<64>(&envelope.signature, "Ed25519 signature")?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(
            &signed_message(manifest, component_hash, envelope.release),
            &signature,
        )
        .map_err(|_| "Invalid package signature: manifest or component may have changed.".into())
}

fn publisher_label(key: &[u8; 32]) -> String {
    let digest = format!("{:x}", Sha256::digest(key));
    format!("Ed25519 {}", &digest[..16])
}

/// A self-signed catalog entry. The publisher is a claim, not an identity.
#[derive(Clone)]
pub(crate) struct CatalogEntry {
    source: Option<PathBuf>,
    pub id: String,
    pub title: String,
    pub permissions: Vec<String>,
    pub runtime: String,
    pub publisher: String,
    pub fingerprint: String,
    pub version: String,
    snapshot: String,
    pub installed: String,
}

fn catalog_entry(source: &Path, root: &Path) -> Result<CatalogEntry, String> {
    let source = local_dir(source)?;
    let signature = read_bounded(&source.join(SIGNATURE), MAX_SIGNATURE_BYTES)?;
    let envelope = parse_signature(&signature)?;
    let key = decode::<32>(&envelope.publisher, "publisher key")?;
    let content = read_content(&source, None)?;
    check_signature(
        &envelope,
        &content.manifest_bytes,
        &content.component_hash,
        &key,
    )?;
    let snapshot = reviewed_snapshot(
        &content.manifest_bytes,
        &content.component_hash,
        envelope.release,
    );
    let id = content.manifest.id.clone();
    let installed = match inspect(&root.join(&id)) {
        Ok(Some(_)) => {
            let same = read_installed(&root.join(&id), &id, &key).ok().is_some_and(
                |(existing, signature)| {
                    reviewed_snapshot(
                        &existing.manifest_bytes,
                        &existing.component_hash,
                        signature.release,
                    ) == snapshot
                },
            );
            if same {
                "Current"
            } else if read_pin(&root.join(STATE_DIR).join(&id)).ok().flatten() == Some(key) {
                "Installed · different contents"
            } else {
                "Installed · different publisher"
            }
        }
        Ok(None) => "Unsigned developer plugin",
        Err(_) if !root.join(&id).exists() => "Not installed",
        Err(_) => "Installed · cannot verify",
    }
    .to_owned();
    let mut entry = catalog_details(content.manifest, key, envelope.release, snapshot, installed);
    entry.source = Some(source);
    Ok(entry)
}

fn catalog_details(
    manifest: Manifest,
    key: [u8; 32],
    release: Option<u64>,
    snapshot: String,
    installed: String,
) -> CatalogEntry {
    use super::Permission;
    let permissions = manifest
        .permissions
        .iter()
        .map(|p| {
            match p {
                Permission::DemoChannelChat => {
                    "demo.channel-chat · read Lab channel messages and nicknames"
                }
                Permission::Read => "channel.read · read new channel messages and nicknames",
                Permission::Activity => {
                    "channel.activity · receive activity types without names or text"
                }
                Permission::Commands => {
                    "channel.commands · receive matching commands and nicknames"
                }
                Permission::Draft => "channel.draft · suggest message drafts",
                Permission::Reply => "channel.reply · send automatic replies",
                Permission::Storage => "app.storage · save local app state",
            }
            .to_owned()
        })
        .collect();
    CatalogEntry {
        source: None,
        id: manifest.id.clone(),
        title: if manifest.title.is_empty() {
            manifest.id
        } else {
            manifest.title
        },
        permissions,
        runtime: if super::native_component(Path::new(&manifest.component)) {
            "Native executable · may have full user access"
        } else {
            "Sandboxed WebAssembly"
        }
        .into(),
        publisher: STANDARD.encode(key),
        fingerprint: publisher_label(&key),
        version: release.map_or_else(
            || format!("Unversioned · manifest v{}", manifest.version),
            |release| format!("Release {release}"),
        ),
        snapshot,
        installed,
    }
}

pub(crate) fn catalog(folder: &Path) -> Result<(Vec<CatalogEntry>, Vec<String>), String> {
    let folder = local_dir(folder)?;
    let root = crate::platform::writable_plugins_dir();
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    for (i, item) in fs::read_dir(&folder)
        .map_err(|e| e.to_string())?
        .enumerate()
    {
        if i == 128 {
            errors.push("Stopped after 128 catalog entries.".into());
            break;
        }
        let item = item.map_err(|e| e.to_string())?;
        let path = item.path();
        if !item.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        match catalog_entry(&path, &root) {
            Ok(entry) => entries.push(entry),
            Err(error) => errors.push(format!("{}: {error}", item.file_name().to_string_lossy())),
        }
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id).then(a.source.cmp(&b.source)));
    Ok((entries, errors))
}

/// Refuse to install if the reviewed content changed, even if still signed.
pub(crate) fn install_reviewed(entry: &CatalogEntry, trusted_key: &str) -> Result<String, String> {
    let root = crate::platform::writable_plugins_dir();
    let source = entry.source.as_ref().ok_or("Expected a local package.")?;
    let current = catalog_entry(source, &root)?;
    if current.snapshot != entry.snapshot || current.publisher != entry.publisher {
        return Err("Package changed since review. Refresh and review it again.".into());
    }
    install_checked(&root, source, trusted_key, Some(&entry.snapshot))
}

fn dir_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => Ok(true),
        Ok(_) => Err(format!("Expected a regular directory: {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("Cannot inspect {}: {error}", path.display())),
    }
}

fn file_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !is_link(&metadata) => Ok(true),
        Ok(_) => Err(format!("Expected a regular file: {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("Cannot inspect {}: {error}", path.display())),
    }
}

fn read_pin(package_state: &Path) -> Result<Option<[u8; 32]>, String> {
    let pin = package_state.join(PIN);
    if !dir_exists(package_state)? || !file_exists(&pin)? {
        return Ok(None);
    }
    let bytes = read_bounded(&pin, 64)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "Invalid local publisher pin.")?;
    decode(text.trim(), "local publisher key").map(Some)
}

fn read_installed(dir: &Path, id: &str, key: &[u8; 32]) -> Result<(Content, Signature), String> {
    let signature = read_bounded(&dir.join(SIGNATURE), MAX_SIGNATURE_BYTES)?;
    let envelope = parse_signature(&signature)?;
    let content = read_content(dir, Some(id))?;
    check_signature(
        &envelope,
        &content.manifest_bytes,
        &content.component_hash,
        key,
    )?;
    for entry in fs::read_dir(dir).map_err(|error| error.to_string())? {
        let name = entry.map_err(|error| error.to_string())?.file_name();
        if name != MANIFEST && name != SIGNATURE && name != content.manifest.component.as_str() {
            return Err("Installed package has an unexpected file.".into());
        }
    }
    Ok((content, envelope))
}

pub(super) fn inspect(dir: &Path) -> Result<Option<Verified>, String> {
    let dir = local_dir(dir)?;
    let id = dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|id| super::valid_id(id) && !device_name(id))
        .ok_or("Invalid package directory name.")?;
    let parent = dir.parent().ok_or("Missing plugin root.")?;
    let state = parent.join(STATE_DIR);
    let package_state = state.join(id);
    let signature_present = file_exists(&dir.join(SIGNATURE))?;
    if !dir_exists(&state)? || !dir_exists(&package_state)? {
        return if signature_present {
            Err(
                "Signed package has no local publisher pin. Install it with an explicit key."
                    .into(),
            )
        } else {
            Ok(None)
        };
    }
    let key = read_pin(&package_state)?.ok_or("Managed package is missing its publisher pin.")?;
    if !signature_present {
        return Err("Pinned package is missing its signature.".into());
    }
    let (content, _) = read_installed(&dir, id, &key)?;
    Ok(Some(Verified {
        manifest: content.manifest,
        publisher: publisher_label(&key),
        component_sha256: format!("{:x}", content.component_hash),
    }))
}

// Discovery uses the full snapshot; this wrapper is for label-only callers.
#[cfg(test)]
pub(super) fn verify(dir: &Path) -> Result<Option<String>, String> {
    Ok(inspect(dir)?.map(|package| package.publisher))
}

/// Use these exact bytes for Wasmtime. Never reopen the path after this check.
pub(super) fn read_component(
    path: &Path,
    limit: usize,
    expected_sha256: Option<&str>,
) -> Result<Vec<u8>, String> {
    let bytes = read_bounded(path, limit)?;
    if let Some(expected) = expected_sha256
        && format!("{:x}", Sha256::digest(&bytes)) != expected
    {
        return Err("Component changed. Use /plugin reload and review the package.".into());
    }
    Ok(bytes)
}

fn absolute_local(path: &Path) -> Result<PathBuf, String> {
    let absolute = std::path::absolute(path).map_err(|error| error.to_string())?;
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        let Some(Component::Prefix(prefix)) = absolute.components().next() else {
            return Err("Expected a local drive path.".into());
        };
        let Prefix::Disk(drive) = prefix.kind() else {
            return Err("Package commands only accept local drive paths.".into());
        };
        let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
        // SAFETY: GetDriveTypeW receives a NUL-terminated UTF-16 drive root.
        if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5 | 6) {
            return Err("Package commands only accept local drives.".into());
        }
    }
    Ok(absolute)
}

fn local_dir(path: &Path) -> Result<PathBuf, String> {
    let absolute = absolute_local(path)?;
    let ancestors = absolute.ancestors().collect::<Vec<_>>();
    for ancestor in ancestors.into_iter().rev().filter(|path| path.has_root()) {
        if !dir_exists(ancestor)? {
            return Err(format!("Directory does not exist: {}", ancestor.display()));
        }
    }
    Ok(absolute)
}

fn make_dir(path: &Path) -> Result<(), String> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && dir_exists(path)? => Ok(()),
        Err(error) => Err(format!("Cannot create {}: {error}", path.display())),
    }
}

fn write_new(path: &Path, bytes: &[u8], private: bool) -> Result<(), String> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut file = options
        .open(path)
        .map_err(|error| format!("Cannot create {}: {error}", path.display()))?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(format!("Cannot save {}: {error}", path.display()));
    }
    Ok(())
}

fn rename(from: &Path, to: &Path) -> Result<(), String> {
    fs::rename(from, to).map_err(|error| {
        format!(
            "Cannot move {} to {}: {error}",
            from.display(),
            to.display()
        )
    })
}

fn remove_staging(path: &Path) -> Result<(), String> {
    fs::remove_dir_all(path).map_err(|error| format!("Cannot clean up {}: {error}", path.display()))
}

fn install_lock(state: &Path) -> Result<File, String> {
    let path = state.join("install.lock");
    file_exists(&path)?;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| format!("Cannot open plugin installation lock: {error}"))?;
    file.try_lock()
        .map_err(|error| format!("Cannot lock plugin installation: {error}"))?;
    Ok(file)
}

pub(crate) fn install(source: &Path, trusted_key: &str) -> Result<String, String> {
    install_at(
        &crate::platform::writable_plugins_dir(),
        source,
        trusted_key,
    )
}

fn install_at(root: &Path, source: &Path, trusted_key: &str) -> Result<String, String> {
    install_checked(root, source, trusted_key, None)
}

fn install_checked(
    root: &Path,
    source: &Path,
    trusted_key: &str,
    snapshot: Option<&str>,
) -> Result<String, String> {
    let key = decode::<32>(trusted_key, "trusted Ed25519 public key")?;
    let source = local_dir(source)?;
    let signature = read_bounded(&source.join(SIGNATURE), MAX_SIGNATURE_BYTES)?;
    let content = read_content(&source, None)?;
    let envelope = parse_signature(&signature)?;
    check_signature(
        &envelope,
        &content.manifest_bytes,
        &content.component_hash,
        &key,
    )?;
    if snapshot.is_some_and(|expected| {
        expected
            != reviewed_snapshot(
                &content.manifest_bytes,
                &content.component_hash,
                envelope.release,
            )
    }) {
        return Err("Package changed since review. Refresh and review it again.".into());
    }
    install_content(root, content, &signature, key, InstallPolicy::Local)
}

#[derive(Clone, Copy)]
enum InstallPolicy {
    Local,
    Online(Option<u64>),
}

// Online updates must be strictly newer. The local CLI/browser remains the
// explicit way to recover or migrate an old package without release metadata.
fn require_newer(installed: Option<u64>, candidate: Option<u64>) -> Result<(), String> {
    match (installed, candidate) {
        (Some(installed), Some(candidate)) if candidate > installed => Ok(()),
        (Some(_), Some(_)) => Err("Online updates require a strictly newer signed release.".into()),
        _ => Err("Cannot order these signed releases. Use the local installer to migrate.".into()),
    }
}

fn install_content(
    root: &Path,
    content: Content,
    signature: &[u8],
    key: [u8; 32],
    policy: InstallPolicy,
) -> Result<String, String> {
    if root == crate::platform::writable_plugins_dir() {
        for other in crate::platform::plugin_dirs() {
            if other != root
                && other
                    .join(&content.manifest.id)
                    .try_exists()
                    .map_err(|e| e.to_string())?
            {
                return Err("Cannot replace a bundled or developer plugin package.".into());
            }
        }
        if let Some(parent) = root.parent().filter(|p| !p.as_os_str().is_empty()) {
            crate::platform::ensure_private_dir(parent).map_err(|e| e.to_string())?;
        }
    }
    let root = absolute_local(root)?;
    local_dir(root.parent().ok_or("Missing parent of plugin root.")?)?;
    make_dir(&root)?;
    let state = root.join(STATE_DIR);
    make_dir(&state)?;
    let _lock = install_lock(&state)?;
    let id = &content.manifest.id;
    let dest = root.join(id);
    let package_state = state.join(id);
    let pin = read_pin(&package_state)?;
    if pin.is_some_and(|pinned| pinned != key) {
        return Err("Update publisher does not match the pinned key.".into());
    }

    let previous = package_state.join("previous");
    let mut updating = dir_exists(&dest)?;
    if updating {
        let pinned = pin.ok_or("Refusing to replace an unsigned developer plugin.")?;
        let (_, installed) = read_installed(&dest, id, &pinned)?;
        if let InstallPolicy::Online(candidate) = policy {
            require_newer(installed.release, candidate)?;
        }
    }
    make_dir(&package_state)?;
    if dir_exists(&previous)? {
        let pinned = pin.ok_or("Interrupted package update is missing its publisher pin.")?;
        if updating {
            remove_staging(&previous)?;
        } else {
            let (_, installed) = read_installed(&previous, id, &pinned)?;
            if let InstallPolicy::Online(candidate) = policy {
                require_newer(installed.release, candidate)?;
            }
            rename(&previous, &dest)?;
            updating = true;
        }
    }

    let stage = package_state.join("next");
    if dir_exists(&stage)? {
        remove_staging(&stage)?;
    }
    make_dir(&stage)?;
    write_new(&stage.join(MANIFEST), &content.manifest_bytes, false)?;
    write_new(
        &stage.join(&content.manifest.component),
        &content.component_bytes,
        false,
    )?;
    #[cfg(unix)]
    if content.manifest.version == 3
        && super::native_component(Path::new(&content.manifest.component))
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            stage.join(&content.manifest.component),
            fs::Permissions::from_mode(0o700),
        )
        .map_err(|error| error.to_string())?;
    }
    write_new(&stage.join(SIGNATURE), signature, false)?;
    if pin.is_none() {
        let pending = package_state.join("publisher.pending");
        if file_exists(&pending)? {
            fs::remove_file(&pending).map_err(|error| error.to_string())?;
        }
        write_new(&pending, STANDARD.encode(key).as_bytes(), false)?;
        rename(&pending, &package_state.join(PIN))?;
    }
    if updating {
        rename(&dest, &previous)?;
    }
    if let Err(error) = rename(&stage, &dest) {
        if updating && let Err(restore) = rename(&previous, &dest) {
            return Err(format!(
                "{error}. Could not restore prior package: {restore}. Retry the install with the same key."
            ));
        }
        return Err(error);
    }

    let verb = if updating { "Updated" } else { "Installed" };
    let mut message = format!("{verb} {id} ({})", publisher_label(&key));
    if updating && let Err(error) = remove_staging(&previous) {
        message.push_str(&format!(". {error}"));
    }
    Ok(message)
}

fn generate(path: &Path) -> Result<String, String> {
    let path = absolute_local(path)?;
    local_dir(path.parent().ok_or("Missing key output directory.")?)?;
    let document = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map_err(|_| "Could not generate an Ed25519 key.")?;
    let key = Ed25519KeyPair::from_pkcs8(document.as_ref())
        .map_err(|_| "Could not load the generated Ed25519 key.")?;
    write_new(&path, document.as_ref(), true)?;
    Ok(STANDARD.encode(key.public_key().as_ref()))
}

fn sign(source: &Path, private_key: &Path) -> Result<String, String> {
    sign_release(source, private_key, None)
}

fn sign_release(source: &Path, private_key: &Path, release: Option<u64>) -> Result<String, String> {
    let dir = local_dir(source)?;
    let path = absolute_local(private_key)?;
    local_dir(path.parent().ok_or("Missing key directory.")?)?;
    let bytes = read_bounded(&path, 1024)?;
    let key =
        Ed25519KeyPair::from_pkcs8(&bytes).map_err(|_| "Invalid Ed25519 PKCS#8 private key.")?;
    let content = read_content(&dir, None)?;
    let publisher = STANDARD.encode(key.public_key().as_ref());
    let envelope = Signature {
        version: if release.is_some() { 2 } else { 1 },
        publisher: publisher.clone(),
        signature: STANDARD.encode(
            key.sign(&signed_message(
                &content.manifest_bytes,
                &content.component_hash,
                release,
            ))
            .as_ref(),
        ),
        release,
    };
    let text = toml::to_string(&envelope).map_err(|_| "Could not encode package signature.")?;
    write_new(&dir.join(SIGNATURE), text.as_bytes(), false)?;
    Ok(format!(
        "Signed {}. Publisher key: {publisher}",
        content.manifest.id
    ))
}

pub(crate) fn cli() -> Option<Result<String, String>> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let (flag, args) = args.split_first()?;
    if flag != "--plugin-package" {
        return None;
    }
    let usage = "Usage: --plugin-package keygen <private-key.der> | sign <source-folder> <private-key.der> [positive-release-number] | install <source-folder> <publisher-key-base64>";
    Some(match args {
        [action, private_key] if action == "keygen" => generate(Path::new(private_key)),
        [action, source, private_key] if action == "sign" => {
            sign(Path::new(source), Path::new(private_key))
        }
        [action, source, private_key, release] if action == "sign" => release
            .to_str()
            .and_then(|number| number.parse::<i64>().ok())
            .filter(|number| *number > 0)
            .ok_or_else(|| "Expected a positive signed release number.".into())
            .and_then(|number| {
                sign_release(
                    Path::new(source),
                    Path::new(private_key),
                    Some(number as u64),
                )
            }),
        [action, source, key] if action == "install" => key
            .to_str()
            .ok_or_else(|| "Expected a standard base64 publisher key.".into())
            .and_then(|key| install(Path::new(source), key)),
        _ => Err(usage.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SecureRandom;

    const ID: &str = "package-test";
    const COMPONENT: &str = "guest.wat";
    const MANIFEST_TEXT: &str = r#"
version = 2
id = "package-test"
component = "guest.wat"
permissions = []
title = "Package test"
"#;
    const ORIGINAL: &[u8] = b"(component)";
    const UPDATE: &[u8] = b"(component (; update ;))";

    struct Area(PathBuf);

    impl Area {
        fn new() -> Self {
            let mut nonce = [0; 16];
            SystemRandom::new().fill(&mut nonce).unwrap();
            let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
            fs::create_dir_all(&parent).unwrap();
            let path = parent.join(format!("package-test-{:032x}", u128::from_be_bytes(nonce)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn key(&self, name: &str) -> (PathBuf, String) {
            let private = self.0.join(name);
            let public = generate(&private).unwrap();
            (private, public)
        }

        fn source(&self, folder: &str, component: &[u8]) -> PathBuf {
            let dir = self.0.join(folder);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join(MANIFEST), MANIFEST_TEXT).unwrap();
            fs::write(dir.join(COMPONENT), component).unwrap();
            dir
        }

        fn root(&self) -> PathBuf {
            self.0.join("plugins")
        }
    }

    impl Drop for Area {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn install_and_update_use_the_explicit_publisher_and_copy_only_signed_files() {
        let area = Area::new();
        let (private, public) = area.key("publisher.der");
        let (other_private, other_public) = area.key("other.der");
        let source = area.source("source folder", ORIGINAL);
        assert!(install_at(&area.root(), &source, &public).is_err());
        sign(&source, &private).unwrap();
        fs::write(source.join("uncopied.txt"), "not a package file").unwrap();
        assert!(install_at(&area.root(), &source, &other_public).is_err());
        assert!(!area.root().exists());
        assert!(
            install_at(&area.root(), &source, &public)
                .unwrap()
                .starts_with("Installed ")
        );
        let dest = area.root().join(ID);
        assert!(!dest.join("uncopied.txt").exists());
        let verified = inspect(&dest).unwrap().unwrap();
        assert_eq!(verified.manifest.id, ID);
        assert_eq!(
            verify(&dest).unwrap().as_deref(),
            Some(verified.publisher.as_str())
        );

        let wrong_update = area.source("wrong update", UPDATE);
        sign(&wrong_update, &other_private).unwrap();
        assert!(install_at(&area.root(), &wrong_update, &other_public).is_err());
        assert_eq!(fs::read(dest.join(COMPONENT)).unwrap(), ORIGINAL);

        let update = area.source("valid update", UPDATE);
        sign(&update, &private).unwrap();
        assert!(
            install_at(&area.root(), &update, &public)
                .unwrap()
                .starts_with("Updated ")
        );
        assert_eq!(
            verify(&dest).unwrap().as_deref(),
            Some(verified.publisher.as_str())
        );
        assert_eq!(fs::read(dest.join(COMPONENT)).unwrap(), UPDATE);
        assert!(
            read_component(
                &dest.join(COMPONENT),
                MAX_COMPONENT_BYTES,
                Some(&verified.component_sha256)
            )
            .is_err()
        );
    }

    #[test]
    fn catalog_requires_independent_key_and_rejects_changed_review() {
        let area = Area::new();
        let (private, public) = area.key("publisher.der");
        let (_, other) = area.key("other.der");
        let source = area.source("source", ORIGINAL);
        sign(&source, &private).unwrap();
        let reviewed = catalog_entry(&source, &area.root()).unwrap();
        assert_eq!(reviewed.publisher, public);
        assert_eq!(reviewed.installed, "Not installed");
        assert!(install_checked(&area.root(), &source, &other, Some(&reviewed.snapshot)).is_err());
        fs::remove_file(source.join(SIGNATURE)).unwrap();
        fs::write(source.join(COMPONENT), UPDATE).unwrap();
        sign(&source, &private).unwrap();
        assert!(install_checked(&area.root(), &source, &public, Some(&reviewed.snapshot)).is_err());
        assert!(!area.root().exists());
        let refreshed = catalog_entry(&source, &area.root()).unwrap();
        install_checked(&area.root(), &source, &public, Some(&refreshed.snapshot)).unwrap();
        assert_eq!(
            catalog_entry(&source, &area.root()).unwrap().installed,
            "Current"
        );
    }

    #[test]
    fn online_install_orders_signed_releases_under_the_install_lock() {
        let area = Area::new();
        let (private, public) = area.key("publisher.der");
        let key = decode::<32>(&public, "publisher").unwrap();
        let root = area.root();
        let original = area.source("original", ORIGINAL);
        sign_release(&original, &private, Some(2)).unwrap();
        install_at(&root, &original, &public).unwrap();

        let online = |source: &Path| {
            let content = read_content(source, None).unwrap();
            let signature = fs::read(source.join(SIGNATURE)).unwrap();
            let envelope = parse_signature(&signature).unwrap();
            check_signature(
                &envelope,
                &content.manifest_bytes,
                &content.component_hash,
                &key,
            )?;
            install_content(
                &root,
                content,
                &signature,
                key,
                InstallPolicy::Online(envelope.release),
            )
        };
        let same = area.source("same", UPDATE);
        sign_release(&same, &private, Some(2)).unwrap();
        assert!(online(&same).is_err());
        let older = area.source("older", UPDATE);
        sign_release(&older, &private, Some(1)).unwrap();
        assert!(online(&older).is_err());
        let legacy = area.source("legacy", UPDATE);
        sign(&legacy, &private).unwrap();
        assert!(online(&legacy).is_err());
        assert_eq!(fs::read(root.join(ID).join(COMPONENT)).unwrap(), ORIGINAL);

        let newer = area.source("newer", UPDATE);
        sign_release(&newer, &private, Some(3)).unwrap();
        online(&newer).unwrap();
        assert_eq!(fs::read(root.join(ID).join(COMPONENT)).unwrap(), UPDATE);
        assert_eq!(catalog_entry(&newer, &root).unwrap().version, "Release 3");

        let signature = newer.join(SIGNATURE);
        let tampered = fs::read_to_string(&signature)
            .unwrap()
            .replace("release = 3", "release = 4");
        fs::write(&signature, tampered).unwrap();
        assert!(online(&newer).is_err());
    }

    #[test]
    fn tampering_and_missing_metadata_fail_closed() {
        let area = Area::new();
        let (private, public) = area.key("publisher.der");
        let source = area.source("source", ORIGINAL);
        sign(&source, &private).unwrap();
        let root = area.root();
        install_at(&root, &source, &public).unwrap();
        let dest = root.join(ID);
        let verified = inspect(&dest).unwrap().unwrap();
        assert_eq!(
            read_component(
                &dest.join(COMPONENT),
                MAX_COMPONENT_BYTES,
                Some(&verified.component_sha256)
            )
            .unwrap(),
            ORIGINAL
        );
        fs::write(dest.join(MANIFEST), format!("# changed\n{MANIFEST_TEXT}")).unwrap();
        assert!(verify(&dest).is_err());
        fs::write(dest.join(MANIFEST), MANIFEST_TEXT).unwrap();
        fs::write(dest.join(COMPONENT), UPDATE).unwrap();
        assert!(verify(&dest).is_err());
        fs::write(dest.join(COMPONENT), ORIGINAL).unwrap();
        fs::write(dest.join(SIGNATURE), "bogus").unwrap();
        assert!(verify(&dest).is_err());
        fs::remove_file(dest.join(SIGNATURE)).unwrap();
        assert!(verify(&dest).is_err());
        fs::remove_file(root.join(STATE_DIR).join(ID).join(PIN)).unwrap();
        assert!(verify(&dest).is_err());
    }

    #[test]
    fn developer_packages_remain_supported_and_cannot_be_replaced() {
        let area = Area::new();
        let (private, public) = area.key("publisher.der");
        let source = area.source("source", UPDATE);
        sign(&source, &private).unwrap();
        assert!(sign(&source, &private).is_err());
        assert!(generate(&private).is_err());
        let root = area.root();
        fs::create_dir(&root).unwrap();
        let dev = area.source(ID, ORIGINAL);
        let dest = root.join(ID);
        fs::rename(dev, &dest).unwrap();
        assert_eq!(verify(&dest).unwrap(), None);
        assert!(install_at(&root, &source, &public).is_err());
        assert_eq!(verify(&dest).unwrap(), None);
        assert_eq!(fs::read(dest.join(COMPONENT)).unwrap(), ORIGINAL);
        fs::copy(source.join(SIGNATURE), dest.join(SIGNATURE)).unwrap();
        assert!(verify(&dest).is_err());
    }

    #[test]
    fn an_interrupted_update_preserves_and_recovers_the_previous_package() {
        let area = Area::new();
        let (private, public) = area.key("publisher.der");
        let source = area.source("source", ORIGINAL);
        let update = area.source("update", UPDATE);
        sign(&source, &private).unwrap();
        sign(&update, &private).unwrap();
        let root = area.root();
        install_at(&root, &source, &public).unwrap();
        let dest = root.join(ID);
        let state = root.join(STATE_DIR);
        let package_state = state.join(ID);
        let previous = package_state.join("previous");
        let next = package_state.join("next");
        fs::create_dir(&next).unwrap();
        fs::write(next.join(MANIFEST), "partial stage").unwrap();
        fs::rename(&dest, &previous).unwrap();
        let lock = install_lock(&state).unwrap();
        assert!(install_at(&root, &update, &public).is_err());
        assert_eq!(fs::read(previous.join(COMPONENT)).unwrap(), ORIGINAL);
        drop(lock);
        install_at(&root, &update, &public).unwrap();
        assert_eq!(fs::read(dest.join(COMPONENT)).unwrap(), UPDATE);
        assert!(!previous.exists());
        assert!(!next.exists());
    }

    #[cfg(unix)]
    #[test]
    fn linked_components_and_source_folders_are_rejected() {
        use std::os::unix::fs::symlink;
        let area = Area::new();
        let (private, public) = area.key("publisher.der");
        let source = area.source("source", ORIGINAL);
        sign(&source, &private).unwrap();
        let alias = area.0.join("alias");
        symlink(&source, &alias).unwrap();
        assert!(install_at(&area.root(), &alias, &public).is_err());
        let component = source.join(COMPONENT);
        let original = area.0.join("original.wat");
        fs::rename(&component, &original).unwrap();
        symlink(&original, &component).unwrap();
        assert!(install_at(&area.root(), &source, &public).is_err());
        assert!(!area.root().exists());
    }
}
