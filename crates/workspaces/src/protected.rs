//! Fixed-size native snapshots. Only the random nonce and authentication tag
//! accompany the ciphertext. The host owns the vault key and atomic replacement.
use super::{Arrangement, LaunchError, Launcher};
use crate::{
    Checklist, PersonalPreferences, PixelBoard, Theme, Version, Workspace, WorkspaceManifest,
};
use chacha20poly1305::{aead::AeadInPlace, KeyInit, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"iarsee/workspaces/local/v1";
const NONCE: usize = 24;
// Even 32 full labels consisting entirely of JSON-escaped control bytes
// fit, along with a full board, manifest and all five detached windows.
const PADDED: usize = 16 * 1024;
pub const SEALED_BYTES: usize = NONCE + PADDED + 16;

// Private allowlist, deliberately independent of the public template format.
// Borrow labels when saving so the encoder does not clone their contents.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot<T> {
    version: Version,
    manifest: WorkspaceManifest,
    arrangement: Arrangement,
    theme_override: Option<Theme>,
    compact: bool,
    pixels: [[u8; PixelBoard::SIDE]; PixelBoard::SIDE],
    items: [Option<(T, bool)>; Checklist::SLOTS],
}

impl Launcher {
    /// Use an independent random 32-byte vault key per saved workspace. Persist
    /// only the returned blob under an opaque slot name. Never store the key here.
    pub fn seal(&self, key: &[u8; 32]) -> Result<Vec<u8>, LaunchError> {
        let snapshot = Snapshot {
            version: Version,
            manifest: self.manifest().clone(),
            arrangement: self.arrangement.clone(),
            theme_override: self.preferences().theme_override,
            compact: self.preferences().compact,
            pixels: std::array::from_fn(|y| {
                std::array::from_fn(|x| self.workspace.pixel_board.pixel(x, y).unwrap())
            }),
            items: std::array::from_fn(|i| self.workspace.checklist.item(i)),
        };
        let mut body = Zeroizing::new(vec![b' '; PADDED]);
        serde_json::to_writer(&mut body[..], &snapshot).map_err(|_| LaunchError::ProtectedState)?;
        let mut nonce = [0; NONCE];
        getrandom::fill(&mut nonce).map_err(|_| LaunchError::Randomness)?;
        let tag = XChaCha20Poly1305::new(key.into())
            .encrypt_in_place_detached(XNonce::from_slice(&nonce), DOMAIN, &mut body)
            .map_err(|_| LaunchError::ProtectedState)?;
        Ok([nonce.as_slice(), &body, &tag].concat())
    }

    /// Authenticate before decoding. Restore local choices and contents, with
    /// every app pending review. This cannot detect replay of an older valid blob.
    pub fn open(key: &[u8; 32], sealed: &[u8]) -> Result<Self, LaunchError> {
        let invalid = LaunchError::ProtectedState;
        if sealed.len() != SEALED_BYTES {
            return Err(invalid);
        }
        let (nonce, rest) = sealed.split_at(NONCE);
        let (ciphertext, tag) = rest.split_at(PADDED);
        let mut body = Zeroizing::new(ciphertext.to_vec());
        XChaCha20Poly1305::new(key.into())
            .decrypt_in_place_detached(XNonce::from_slice(nonce), DOMAIN, &mut body, tag.into())
            .map_err(|_| invalid)?;
        let saved: Snapshot<String> = serde_json::from_slice(&body).map_err(|_| invalid)?;
        if !saved.arrangement.matches(&saved.manifest.shared().layout) {
            return Err(invalid);
        }
        let mut workspace = Workspace::from_manifest(saved.manifest);
        workspace.preferences = PersonalPreferences {
            theme_override: saved.theme_override,
            compact: saved.compact,
        };
        for (y, row) in saved.pixels.into_iter().enumerate() {
            for (x, color) in row.into_iter().enumerate() {
                workspace.pixel_board.paint(x, y, color).ok_or(invalid)?;
            }
        }
        for (i, item) in saved.items.into_iter().enumerate() {
            if let Some((label, checked)) = item {
                workspace
                    .checklist
                    .set_item(i, &label, checked)
                    .ok_or(invalid)?;
            }
        }
        Ok(Self {
            workspace,
            arrangement: saved.arrangement,
            reviews: Default::default(),
        })
    }
}
