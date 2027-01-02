//! Silent shared grid. Cells contain only boolean data.

use super::{Error, Participant, SharedApp};

pub const ROWS: usize = 8;
pub const STEPS: usize = 16;

/// Assign an explicit value so retries never invert the cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetCell {
    pub row: u8,
    pub step: u8,
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sequencer {
    cells: [[bool; STEPS]; ROWS],
}

impl Sequencer {
    pub fn cell(&self, row: u8, step: u8) -> Option<bool> {
        self.cells.get(row as usize)?.get(step as usize).copied()
    }
}

impl SharedApp for Sequencer {
    const PACKAGE: &'static str = "iarsee.sequencer/1";
    type Operation = SetCell;

    fn validate_operation(op: &SetCell) -> Result<(), Error> {
        if op.row as usize >= ROWS || op.step as usize >= STEPS {
            return Err(Error::InvalidOperation);
        }
        Ok(())
    }

    fn transition(&self, _: Participant, op: &SetCell) -> Result<Self, Error> {
        Self::validate_operation(op)?;
        let mut next = self.clone();
        next.cells[op.row as usize][op.step as usize] = op.active;
        Ok(next)
    }
}
