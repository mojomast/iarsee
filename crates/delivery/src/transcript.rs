//! Immutable, offline transcript for display. Use a dedicated store and vault
//! key for each save. Source labels are historical and carry no delivery state.

use iarsee_private_store::Store;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{Binding, Error, format};

const MAGIC: &[u8; 4] = b"IART";
const VERSION: u8 = 1;
const MAX_LINES: usize = 128;
const MAX_TEXT_BYTES: usize = 4096;

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum Source {
    Peer,
    /// Submitted to the stream; no device receipt observed.
    LocalUnconfirmed,
    LocalDelivered,
    /// No submission event observed. A write may still have occurred.
    LocalQueued,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Line {
    pub source: Source,
    pub text: Zeroizing<String>,
}

// Borrow plaintext during validation, including when only inspecting the binding.
#[derive(Serialize, Deserialize)]
struct Snapshot<'a> {
    binding: Binding,
    #[serde(borrow, deserialize_with = "format::bounded_vec::<_, MAX_LINES, _>")]
    lines: Vec<(Source, &'a str)>,
}

impl Snapshot<'_> {
    fn validate(&self) -> Result<(), Error> {
        if self.lines.is_empty() || !self.lines.iter().all(|(_, text)| printable(text)) {
            return Err(Error::InvalidCheckpoint);
        }
        Ok(())
    }
}

// Match room-core's printable text policy without depending on the live room.
fn printable(text: &str) -> bool {
    text.len() <= MAX_TEXT_BYTES
        && !text.trim().is_empty()
        && !text.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

/// Save 1–128 lines in order, each at most 4096 UTF-8 bytes. An occupied
/// store always conflicts, even when its binding matches.
pub fn create(mut store: Store, binding: Binding, lines: &[Line]) -> Result<(), Error> {
    if lines.len() > MAX_LINES {
        return Err(Error::InvalidCheckpoint);
    }
    let snapshot = Snapshot {
        binding,
        lines: lines
            .iter()
            .map(|line| (line.source, line.text.as_str()))
            .collect(),
    };
    snapshot.validate()?;
    // Size the buffer first so growing it never leaves plaintext behind.
    let payload = (MAGIC, VERSION, snapshot);
    let size =
        postcard::experimental::serialized_size(&payload).map_err(|_| Error::InvalidCheckpoint)?;
    let mut bytes = Zeroizing::new(vec![0; size]);
    let encoded = postcard::to_slice(&payload, &mut bytes).map_err(|_| Error::InvalidCheckpoint)?;
    store.commit(0, encoded)?;
    Ok(())
}

/// Authenticate and validate the entire save. Independently verify the room
/// and both pins before using the returned binding with [`read`].
pub fn inspect(store: &Store) -> Result<Binding, Error> {
    Ok(decode(&load(store)?)?.binding)
}

/// Return display lines only for the exact room and role-specific pins.
pub fn read(store: Store, binding: Binding) -> Result<Vec<Line>, Error> {
    let bytes = load(&store)?;
    let snapshot = decode(&bytes)?;
    if snapshot.binding != binding {
        return Err(Error::BindingMismatch);
    }
    Ok(snapshot
        .lines
        .into_iter()
        .map(|(source, text)| Line {
            source,
            text: Zeroizing::new(text.to_owned()),
        })
        .collect())
}

fn load(store: &Store) -> Result<Zeroizing<Vec<u8>>, Error> {
    let (revision, bytes) = store.read()?.ok_or(Error::NotInitialized)?;
    let bytes = Zeroizing::new(bytes);
    if revision != 1 {
        return Err(Error::InvalidCheckpoint);
    }
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> Result<Snapshot<'_>, Error> {
    let Some((&version, contents)) = bytes.strip_prefix(MAGIC).and_then(<[u8]>::split_first) else {
        return Err(Error::InvalidCheckpoint);
    };
    if version != VERSION {
        return Err(Error::UnsupportedVersion(version));
    }
    let (snapshot, trailing) =
        postcard::take_from_bytes::<Snapshot>(contents).map_err(|_| Error::InvalidCheckpoint)?;
    if !trailing.is_empty() {
        return Err(Error::InvalidCheckpoint);
    }
    snapshot.validate()?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests;
