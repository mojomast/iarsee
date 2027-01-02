//! Local presentation only. This format is independent of portable templates
//! and launcher snapshots.
use crate::BundledTemplate;

// v1: magic + version, preset ID, presence bits, zero, Board, Checklist.
// Each slot is four little-endian 32-bit fields, all zero when absent.
const HEADER: &[u8; 5] = b"IRPL\x01";
const BOARD: u8 = 1;
const CHECKLIST: u8 = 2;
const LENGTH: usize = 40;

/// Normal window bounds in logical pixels, including negative monitor origins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl WindowRect {
    pub fn valid(&self) -> bool {
        self.x.unsigned_abs() <= 1_000_000
            && self.y.unsigned_abs() <= 1_000_000
            && (1..=65_535).contains(&self.width)
            && (1..=65_535).contains(&self.height)
    }
}

/// A starting view and optional placements for manually opened windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersonalLayout {
    pub preset: BundledTemplate,
    pub board: Option<WindowRect>,
    pub checklist: Option<WindowRect>,
}

impl Default for PersonalLayout {
    fn default() -> Self {
        Self {
            preset: BundledTemplate::Classic,
            board: None,
            checklist: None,
        }
    }
}

impl PersonalLayout {
    pub fn valid(&self) -> bool {
        self.board.as_ref().is_none_or(WindowRect::valid)
            && self.checklist.as_ref().is_none_or(WindowRect::valid)
    }

    /// Encode exactly 40 bytes. Check `valid()` before saving: invalid fields
    /// are preserved at full width so decoding rejects them instead of truncating.
    pub fn encode(&self) -> Vec<u8> {
        let preset = match self.preset {
            BundledTemplate::Classic => 1,
            BundledTemplate::Friends => 2,
            BundledTemplate::CreativeStudio => 3,
            BundledTemplate::Developer => 4,
        };
        let mut bytes = Vec::with_capacity(LENGTH);
        bytes.extend_from_slice(HEADER);
        bytes.extend_from_slice(&[preset, 0, 0]);
        for (bit, slot) in [(BOARD, self.board), (CHECKLIST, self.checklist)] {
            if let Some(rect) = slot {
                bytes[6] |= bit;
                bytes.extend_from_slice(&rect.x.to_le_bytes());
                bytes.extend_from_slice(&rect.y.to_le_bytes());
                bytes.extend_from_slice(&rect.width.to_le_bytes());
                bytes.extend_from_slice(&rect.height.to_le_bytes());
            } else {
                bytes.extend_from_slice(&[0; 16]);
            }
        }
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() != LENGTH || !bytes.starts_with(HEADER) {
            return Err("invalid or unsupported personal layout");
        }
        let preset = match bytes[5] {
            1 => BundledTemplate::Classic,
            2 => BundledTemplate::Friends,
            3 => BundledTemplate::CreativeStudio,
            4 => BundledTemplate::Developer,
            _ => return Err("unknown personal layout preset"),
        };
        let flags = bytes[6];
        if flags & !(BOARD | CHECKLIST) != 0 || bytes[7] != 0 {
            return Err("invalid personal layout flags or padding");
        }
        let read = |bit, slot: &[u8]| {
            if flags & bit == 0 {
                return if slot == [0; 16] {
                    Ok(None)
                } else {
                    Err("nonzero padding in absent window slot")
                };
            }
            // Both slices below are exactly 16 bytes after the length check.
            let field = |i: usize| slot[i..i + 4].try_into().unwrap();
            Ok(Some(WindowRect {
                x: i32::from_le_bytes(field(0)),
                y: i32::from_le_bytes(field(4)),
                width: u32::from_le_bytes(field(8)),
                height: u32::from_le_bytes(field(12)),
            }))
        };
        let layout = Self {
            preset,
            board: read(BOARD, &bytes[8..24])?,
            checklist: read(CHECKLIST, &bytes[24..40])?,
        };
        if !layout.valid() {
            return Err("invalid personal window bounds");
        }
        Ok(layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDGE: WindowRect = WindowRect {
        x: -1_000_000,
        y: 1_000_000,
        width: 1,
        height: 65_535,
    };

    #[test]
    fn v1_bytes_are_stable() {
        let default = PersonalLayout::default();
        assert_eq!(default.preset, BundledTemplate::Classic);
        assert_eq!((default.board, default.checklist), (None, None));
        let mut expected = [0; 40];
        expected[..8].copy_from_slice(b"IRPL\x01\x01\x00\x00");
        assert_eq!(default.encode(), expected);

        let layout = PersonalLayout {
            preset: BundledTemplate::CreativeStudio,
            board: Some(WindowRect {
                x: -2,
                y: 0x12345,
                width: 256,
                height: 65_535,
            }),
            checklist: None,
        };
        expected[5..7].copy_from_slice(&[3, 1]);
        expected[8..24].copy_from_slice(&[
            0xfe, 0xff, 0xff, 0xff, 0x45, 0x23, 1, 0, 0, 1, 0, 0, 0xff, 0xff, 0, 0,
        ]);
        assert_eq!(layout.encode(), expected);
        assert_eq!(PersonalLayout::decode(&expected), Ok(layout));
    }

    #[test]
    fn every_preset_supports_independent_window_slots() {
        let other = WindowRect {
            x: EDGE.y,
            y: EDGE.x,
            width: EDGE.height,
            height: EDGE.width,
        };
        for (preset, id) in [
            (BundledTemplate::Classic, 1),
            (BundledTemplate::Friends, 2),
            (BundledTemplate::CreativeStudio, 3),
            (BundledTemplate::Developer, 4),
        ] {
            for flags in 0..=3 {
                let layout = PersonalLayout {
                    preset,
                    board: (flags & 1 != 0).then_some(EDGE),
                    checklist: (flags & 2 != 0).then_some(other),
                };
                assert!(layout.valid());
                let bytes = layout.encode();
                assert_eq!(bytes.len(), 40);
                assert_eq!(&bytes[5..8], &[id, flags, 0]);
                assert_eq!(PersonalLayout::decode(&bytes), Ok(layout));
            }
        }
    }

    #[test]
    fn rejects_bad_headers_lengths_and_every_unused_byte() {
        let bytes = PersonalLayout::default().encode();
        for len in 0..bytes.len() {
            assert!(PersonalLayout::decode(&bytes[..len]).is_err());
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(PersonalLayout::decode(&longer).is_err());
        for (index, value) in [(0, 0), (4, 2), (5, 0), (5, 5), (6, 4), (6, 1)] {
            let mut bad = bytes.clone();
            bad[index] = value;
            assert!(PersonalLayout::decode(&bad).is_err());
        }
        for index in 7..40 {
            let mut bad = bytes.clone();
            bad[index] = 1;
            assert!(PersonalLayout::decode(&bad).is_err());
        }
    }

    #[test]
    fn rejects_out_of_range_rectangles_in_either_slot_without_narrowing() {
        for rect in [
            WindowRect {
                x: i32::MIN,
                ..EDGE
            },
            WindowRect {
                x: 1_000_001,
                ..EDGE
            },
            WindowRect {
                y: -1_000_001,
                ..EDGE
            },
            WindowRect {
                y: i32::MAX,
                ..EDGE
            },
            WindowRect { width: 0, ..EDGE },
            WindowRect { height: 0, ..EDGE },
            WindowRect {
                width: 65_536,
                ..EDGE
            },
            WindowRect {
                height: u32::MAX,
                ..EDGE
            },
        ] {
            assert!(!rect.valid());
            for (board, checklist) in [(rect, EDGE), (EDGE, rect)] {
                let layout = PersonalLayout {
                    board: Some(board),
                    checklist: Some(checklist),
                    ..PersonalLayout::default()
                };
                assert!(!layout.valid());
                assert!(PersonalLayout::decode(&layout.encode()).is_err());
            }
        }
    }
}
