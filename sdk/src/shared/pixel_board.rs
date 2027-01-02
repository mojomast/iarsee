//! Pixel Board v1 operations in host revision order.

use super::{Error, Participant, SharedApp};

pub const BOARD_SIDE: usize = 16;
pub const PALETTE_SIZE: u8 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pixel {
    pub x: u8,
    pub y: u8,
    pub color: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PixelBoard {
    rows: [[u8; BOARD_SIDE]; BOARD_SIDE],
}

impl PixelBoard {
    /// Blank cells have palette index zero.
    pub fn pixel(&self, x: u8, y: u8) -> Option<u8> {
        self.rows.get(y as usize)?.get(x as usize).copied()
    }
}

impl SharedApp for PixelBoard {
    const PACKAGE: &'static str = "iarsee.pixel-board/1";
    type Operation = Pixel;

    fn validate_operation(op: &Pixel) -> Result<(), Error> {
        if op.x as usize >= BOARD_SIDE || op.y as usize >= BOARD_SIDE || op.color >= PALETTE_SIZE {
            return Err(Error::InvalidOperation);
        }
        Ok(())
    }

    fn transition(&self, _: Participant, op: &Pixel) -> Result<Self, Error> {
        Self::validate_operation(op)?;
        let mut next = self.clone();
        next.rows[op.y as usize][op.x as usize] = op.color;
        Ok(next)
    }
}
