use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
};
use zeroize::Zeroizing;

use super::{Checkpoint, Error, MAX_BODY_BYTES, REPLAY_WINDOW};

const MAGIC: &[u8] = b"IARD";
const VERSION: u8 = 1;

/// Bounded opaque message or draft bytes returned by the checkpoint.
#[derive(PartialEq, Eq)]
pub struct Body(Zeroizing<Vec<u8>>);

impl Body {
    pub(super) fn new(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_BODY_BYTES {
            return Err(Error::BodyTooLarge);
        }
        Ok(Self(Zeroizing::new(bytes.to_vec())))
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl Serialize for Body {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(self.as_bytes())
    }
}

impl<'de> Deserialize<'de> for Body {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let bytes = <&[u8]>::deserialize(deserializer)?;
        Self::new(bytes).map_err(de::Error::custom)
    }
}

// The format is decoded only after the store authenticates it. Enforce the
// allocation bounds during decoding even for malformed authenticated payloads.
pub(super) fn bounded_vec<'de, T, const LIMIT: usize, D>(
    deserializer: D,
) -> Result<Vec<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    struct Bounded<T, const LIMIT: usize>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>, const LIMIT: usize> Visitor<'de> for Bounded<T, LIMIT> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(formatter, "at most {LIMIT} entries")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Vec<T>, A::Error> {
            let expected = sequence.size_hint().unwrap_or_default();
            if expected > LIMIT {
                return Err(de::Error::invalid_length(expected, &self));
            }
            let mut items = Vec::with_capacity(expected);
            while let Some(item) = sequence.next_element()? {
                if items.len() == LIMIT {
                    return Err(de::Error::invalid_length(LIMIT + 1, &self));
                }
                items.push(item);
            }
            Ok(items)
        }
    }

    deserializer.deserialize_seq(Bounded::<T, LIMIT>(PhantomData))
}

pub(super) fn encode(checkpoint: &Checkpoint) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut bytes = MAGIC.to_vec();
    bytes.push(VERSION);
    postcard::to_extend(checkpoint, bytes)
        .map(Zeroizing::new)
        .map_err(|_| Error::InvalidCheckpoint)
}

pub(super) fn decode(bytes: &[u8]) -> Result<Checkpoint, Error> {
    let Some((version, contents)) = bytes.strip_prefix(MAGIC).and_then(<[u8]>::split_first) else {
        return Err(Error::InvalidCheckpoint);
    };
    if *version != VERSION {
        return Err(Error::UnsupportedVersion(*version));
    }
    let (checkpoint, remaining) =
        postcard::take_from_bytes(contents).map_err(|_| Error::InvalidCheckpoint)?;
    if !remaining.is_empty() || !valid(&checkpoint) {
        return Err(Error::InvalidCheckpoint);
    }
    Ok(checkpoint)
}

fn valid(checkpoint: &Checkpoint) -> bool {
    let ack = checkpoint.acknowledged_through;
    let inbound = checkpoint.inbound_through;
    ack <= checkpoint.submitted_through
        && checkpoint.submitted_through < checkpoint.next_sequence
        && contiguous(
            checkpoint.pending.iter().map(|item| item.sequence),
            ack,
            checkpoint.next_sequence - 1,
        )
        && contiguous(
            checkpoint.receipts.iter().map(|item| item.sequence),
            ack.saturating_sub(REPLAY_WINDOW as u64),
            ack,
        )
        && contiguous(
            checkpoint.inbound_replay.iter().map(|item| item.sequence),
            inbound.saturating_sub(REPLAY_WINDOW as u64),
            inbound,
        )
}

fn contiguous(sequences: impl ExactSizeIterator<Item = u64>, after: u64, through: u64) -> bool {
    sequences.len() as u64 == through - after
        && sequences.eq((after..through).map(|sequence| sequence + 1))
}
