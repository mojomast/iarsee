//! Opt-in client for the official Ritz release index. The index supplies
//! locations and hashes; only the package signature and independent key
//! establish the identity and contents of an installable release.
use super::*;
use image::{ImageFormat, ImageReader, Limits, RgbaImage};
use reqwest::{Client, StatusCode, redirect::Policy};
use std::{collections::HashSet, io::Cursor, time::Duration};

const ORIGIN: &str = "https://raw.githubusercontent.com/mojomast/iarsee";
const INDEX: &str = "feature/ritz/marketplace/releases.json";
const MAX_INDEX: usize = 32 * 1024;
const MAX_ENTRIES: usize = 16;
const MAX_COMPONENT: usize = 16 * 1024 * 1024;
const MAX_SCREENSHOT: usize = 512 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    format: u32,
    releases: Vec<Listing>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Listing {
    id: String,
    revision: String,
    component_sha256: String,
    screenshot_sha256: Option<String>,
}

impl Listing {
    fn validate(&self) -> Result<(), String> {
        if !super::super::valid_id(&self.id) || device_name(&self.id) {
            return Err("Invalid marketplace package ID.".into());
        }
        if !lower_hex(&self.revision, 40) {
            return Err(format!("{}: expected a full Git commit ID.", self.id));
        }
        digest(&self.component_sha256)?;
        if let Some(screenshot) = &self.screenshot_sha256 {
            digest(screenshot)?;
        }
        Ok(())
    }

    fn package_path(&self, filename: &str) -> String {
        // Callers use fixed filenames or the filename validated by Manifest.
        format!("{}/catalog/{}/{}", self.revision, self.id, filename)
    }

    fn screenshot_path(&self) -> String {
        format!("{}/docs/screenshots/{}.png", self.revision, self.id)
    }
}

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn digest(text: &str) -> Result<[u8; 32], String> {
    if !lower_hex(text, 64) {
        return Err("Expected a lowercase SHA-256 digest.".into());
    }
    let mut bytes = [0; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("validated hex");
    }
    Ok(bytes)
}

fn parse_index(bytes: &[u8]) -> Result<Index, String> {
    let index: Index = serde_json::from_slice(bytes).map_err(|_| "Invalid marketplace index.")?;
    if index.format != 1 || index.releases.len() > MAX_ENTRIES {
        return Err("Unsupported marketplace index format or too many releases.".into());
    }
    let mut ids = HashSet::new();
    for listing in &index.releases {
        listing.validate()?;
        if !ids.insert(&listing.id) {
            return Err("Duplicate marketplace package ID.".into());
        }
    }
    Ok(index)
}

fn client() -> Result<Client, String> {
    Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| "Cannot initialize marketplace HTTPS.".into())
}

async fn fetch(client: &Client, path: &str, limit: usize) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(format!("{ORIGIN}/{path}"))
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(|error| format!("Marketplace HTTPS request failed: {}", error.without_url()))?;
    if response.status() != StatusCode::OK {
        return Err(format!(
            "Marketplace returned HTTP {}.",
            response.status().as_u16()
        ));
    }
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err("Marketplace response exceeds its size limit.".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Incomplete marketplace download.")?
    {
        if chunk.len() > limit - bytes.len() {
            return Err("Marketplace response exceeds its size limit.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Clone)]
pub(crate) struct Entry {
    pub details: CatalogEntry,
    pub can_install: bool,
    pub trusted_key: Option<String>,
    listing: Listing,
    manifest: Vec<u8>,
    signature: Vec<u8>,
}

impl Entry {
    pub fn has_screenshot(&self) -> bool {
        self.listing.screenshot_sha256.is_some()
    }
}

fn status(
    root: &Path,
    id: &str,
    key: &[u8; 32],
    release: Option<u64>,
    snapshot: &str,
) -> Result<(&'static str, bool, bool), String> {
    if !dir_exists(root)? {
        return Ok(("Not installed", true, false));
    }
    local_dir(root)?;
    let state = root.join(STATE_DIR);
    let dest = root.join(id);
    let exists = dir_exists(&dest)?;
    let pin = if dir_exists(&state)? {
        read_pin(&state.join(id))?
    } else {
        None
    };
    let Some(pin) = pin else {
        return Ok(if exists {
            ("Installed · no publisher pin", false, false)
        } else {
            ("Not installed", true, false)
        });
    };
    if pin != *key {
        return Ok(("Different pinned publisher", false, false));
    }
    let installed_path = if exists {
        dest
    } else {
        let previous = state.join(id).join("previous");
        if !dir_exists(&previous)? {
            return Ok(("Not installed · publisher pinned", true, true));
        }
        previous
    };
    let (installed, signature) = read_installed(&installed_path, id, &pin)?;
    if reviewed_snapshot(
        &installed.manifest_bytes,
        &installed.component_hash,
        signature.release,
    ) == snapshot
    {
        return Ok(if exists {
            ("Current", false, true)
        } else {
            ("Interrupted install · recover locally", false, true)
        });
    }
    Ok(if require_newer(signature.release, release).is_ok() {
        ("Update available", true, true)
    } else if signature.release.is_none() || release.is_none() {
        ("Unordered release · update locally", false, true)
    } else {
        ("Installed release is as new or newer", false, true)
    })
}

fn review(
    listing: Listing,
    manifest_bytes: Vec<u8>,
    signature: Vec<u8>,
    root: &Path,
) -> Result<Entry, String> {
    let manifest = parse_manifest(&manifest_bytes, Some(&listing.id))?;
    let envelope = parse_signature(&signature)?;
    let key = decode::<32>(&envelope.publisher, "publisher key")?;
    let hash = digest(&listing.component_sha256)?;
    let maple = listing.id == "maple" && envelope.publisher == MAPLE_KEY;
    if envelope.release.is_none() && !maple {
        return Err("Marketplace releases require a signed release number.".into());
    }
    check_signature(&envelope, &manifest_bytes, &hash, &key)?;
    let snapshot = reviewed_snapshot(&manifest_bytes, &hash, envelope.release);
    let (installed, can_install, pinned) =
        status(root, &listing.id, &key, envelope.release, &snapshot).unwrap_or((
            "Installed · cannot verify",
            false,
            false,
        ));
    let trusted_key = (maple || pinned).then(|| STANDARD.encode(key));
    Ok(Entry {
        details: catalog_details(
            manifest,
            key,
            envelope.release,
            snapshot,
            installed.to_owned(),
        ),
        can_install,
        trusted_key,
        listing,
        manifest: manifest_bytes,
        signature,
    })
}

async fn check_index() -> Result<(Vec<Entry>, Vec<String>), String> {
    let client = client()?;
    let index = parse_index(&fetch(&client, INDEX, MAX_INDEX).await?)?;
    let root = crate::platform::writable_plugins_dir();
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    for listing in index.releases {
        let id = listing.id.clone();
        let result = async {
            let manifest =
                fetch(&client, &listing.package_path(MANIFEST), MAX_MANIFEST_BYTES).await?;
            let signature = fetch(
                &client,
                &listing.package_path(SIGNATURE),
                MAX_SIGNATURE_BYTES,
            )
            .await?;
            let root = root.clone();
            tokio::task::spawn_blocking(move || review(listing, manifest, signature, &root))
                .await
                .map_err(|_| "Cannot review marketplace release.".to_owned())?
        }
        .await;
        match result {
            Ok(entry) => entries.push(entry),
            Err(error) => errors.push(format!("{id}: {error}")),
        }
    }
    entries.sort_by(|a, b| a.details.id.cmp(&b.details.id));
    Ok((entries, errors))
}

pub(crate) async fn check() -> Result<(Vec<Entry>, Vec<String>), String> {
    tokio::time::timeout(Duration::from_secs(25), check_index())
        .await
        .map_err(|_| "Marketplace check timed out.".to_owned())?
}

pub(crate) async fn install(entry: Entry, trusted_key: String) -> Result<String, String> {
    if !entry.can_install {
        return Err("This release is not eligible for online installation.".into());
    }
    let key = decode::<32>(&trusted_key, "trusted Ed25519 public key")?;
    let manifest = parse_manifest(&entry.manifest, Some(&entry.listing.id))?;
    let envelope = parse_signature(&entry.signature)?;
    let expected = digest(&entry.listing.component_sha256)?;
    // Verify the chosen key before making another request.
    check_signature(&envelope, &entry.manifest, &expected, &key)?;
    let component = fetch(
        &client()?,
        &entry.listing.package_path(&manifest.component),
        component_limit(&manifest).min(MAX_COMPONENT),
    )
    .await?;
    tokio::task::spawn_blocking(move || {
        let content = make_content(manifest, entry.manifest, component)?;
        if content.component_hash.as_slice() != expected
            || reviewed_snapshot(
                &content.manifest_bytes,
                &content.component_hash,
                envelope.release,
            ) != entry.details.snapshot
        {
            return Err("Downloaded package differs from the reviewed release.".into());
        }
        install_content(
            &crate::platform::writable_plugins_dir(),
            content,
            &entry.signature,
            key,
            InstallPolicy::Online(envelope.release),
        )
    })
    .await
    .map_err(|_| "Cannot install marketplace release.".to_owned())?
}

fn decode_screenshot(bytes: &[u8]) -> Result<RgbaImage, String> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "Invalid or oversized PNG screenshot.")?;
    Ok(image.thumbnail(344, 176).into_rgba8())
}

pub(crate) async fn screenshot(entry: Entry) -> Result<RgbaImage, String> {
    let sha = entry
        .listing
        .screenshot_sha256
        .as_deref()
        .ok_or("No screenshot listed.")?;
    let expected = digest(sha)?;
    let bytes = fetch(&client()?, &entry.listing.screenshot_path(), MAX_SCREENSHOT).await?;
    tokio::task::spawn_blocking(move || {
        if Sha256::digest(&bytes).as_slice() != expected {
            return Err("Screenshot differs from the marketplace listing.".into());
        }
        decode_screenshot(&bytes)
    })
    .await
    .map_err(|_| "Cannot load marketplace screenshot.".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX_BYTES: &[u8] = include_bytes!("../../../marketplace/releases.json");
    const MAPLE_MANIFEST: &[u8] = include_bytes!("../../../catalog/maple/plugin.toml");
    const MAPLE_SIGNATURE: &[u8] = include_bytes!("../../../catalog/maple/package.toml");
    const MAPLE_COMPONENT: &[u8] = include_bytes!("../../../catalog/maple/maple.wat");
    const MAPLE_SCREENSHOT: &[u8] = include_bytes!("../../../docs/screenshots/maple.png");

    #[test]
    fn unchanged_maple_fixture_matches_the_official_listing() {
        let listing = parse_index(INDEX_BYTES).unwrap().releases.remove(0);
        assert_eq!(
            listing.component_sha256,
            format!("{:x}", Sha256::digest(MAPLE_COMPONENT))
        );
        assert_eq!(
            listing.screenshot_sha256.as_deref(),
            Some(format!("{:x}", Sha256::digest(MAPLE_SCREENSHOT)).as_str())
        );
        let preview = decode_screenshot(MAPLE_SCREENSHOT).unwrap();
        assert!(preview.width() <= 344 && preview.height() <= 176);
        let entry = review(
            listing.clone(),
            MAPLE_MANIFEST.to_vec(),
            MAPLE_SIGNATURE.to_vec(),
            Path::new("uninstalled-marketplace-fixture"),
        )
        .unwrap();
        assert_eq!(entry.trusted_key.as_deref(), Some(MAPLE_KEY));
        assert!(entry.can_install);
        assert!(entry.details.version.starts_with("Unversioned"));

        let mut bad = listing;
        bad.component_sha256 = "00".repeat(32);
        assert!(
            review(
                bad,
                MAPLE_MANIFEST.to_vec(),
                MAPLE_SIGNATURE.to_vec(),
                Path::new("unused")
            )
            .is_err()
        );
    }

    #[test]
    fn index_disallows_url_injection_and_duplicate_packages() {
        let text = std::str::from_utf8(INDEX_BYTES).unwrap();
        for invalid in [
            "../maple",
            "%2fmaple",
            "https://some-host",
            "maple?x",
            "con",
        ] {
            assert!(
                parse_index(
                    text.replace("\"maple\"", &format!("\"{invalid}\""))
                        .as_bytes()
                )
                .is_err()
            );
        }
        let mut duplicate: serde_json::Value = serde_json::from_slice(INDEX_BYTES).unwrap();
        let releases = duplicate["releases"].as_array_mut().unwrap();
        releases.push(releases[0].clone());
        assert!(parse_index(&serde_json::to_vec(&duplicate).unwrap()).is_err());
    }

    #[test]
    fn screenshot_rejects_non_png_and_oversized_dimensions() {
        let too_wide = RgbaImage::new(2049, 1);
        let mut bytes = Cursor::new(Vec::new());
        too_wide.write_to(&mut bytes, ImageFormat::Png).unwrap();
        assert!(decode_screenshot(bytes.get_ref()).is_err());
        assert!(decode_screenshot(b"not an image").is_err());
    }
}
