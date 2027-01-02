/// Local 16×16 pixel board with a palette of 16 entries.
#[derive(Debug)]
pub struct PixelBoard {
    pixels: [[u8; PixelBoard::SIDE]; PixelBoard::SIDE],
}

impl Default for PixelBoard {
    fn default() -> Self {
        Self {
            pixels: [[0; Self::SIDE]; Self::SIDE],
        }
    }
}

impl PixelBoard {
    pub const SIDE: usize = 16;
    pub const PALETTE_SIZE: u8 = 16;

    pub fn pixel(&self, x: usize, y: usize) -> Option<u8> {
        self.pixels.get(y)?.get(x).copied()
    }

    /// Return `None` for an invalid coordinate or palette entry.
    pub fn paint(&mut self, x: usize, y: usize, color: u8) -> Option<()> {
        if color >= Self::PALETTE_SIZE {
            return None;
        }
        *self.pixels.get_mut(y)?.get_mut(x)? = color;
        Some(())
    }
}

/// Local checklist with 32 slots and labels up to 64 UTF-8 bytes each.
#[derive(Debug, Default)]
pub struct Checklist {
    items: [Option<(String, bool)>; Checklist::SLOTS],
}

impl Checklist {
    pub const SLOTS: usize = 32;
    pub const LABEL_BYTES: usize = 64;

    pub fn item(&self, slot: usize) -> Option<(&str, bool)> {
        let (label, checked) = self.items.get(slot)?.as_ref()?;
        Some((label.as_str(), *checked))
    }

    /// An empty, unchecked label clears the slot. Invalid input leaves it intact.
    pub fn set_item(&mut self, slot: usize, label: &str, checked: bool) -> Option<()> {
        if label.len() > Self::LABEL_BYTES || (label.is_empty() && checked) {
            return None;
        }
        *self.items.get_mut(slot)? = (!label.is_empty()).then(|| (label.to_owned(), checked));
        Some(())
    }
}
