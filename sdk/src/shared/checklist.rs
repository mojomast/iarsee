//! Checklist v1 operations in host revision order.

use super::{Error, Participant, SharedApp};

pub const CHECKLIST_SIZE: usize = 32;
pub const LABEL_BYTES: usize = 64;

/// An empty, unchecked label clears the slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub slot: u8,
    pub label: String,
    pub done: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checklist {
    slots: [Option<(Box<str>, bool)>; CHECKLIST_SIZE],
}

impl Checklist {
    pub fn item(&self, slot: u8) -> Option<(&str, bool)> {
        let (label, done) = self.slots.get(slot as usize)?.as_ref()?;
        Some((label, *done))
    }
}

impl SharedApp for Checklist {
    const PACKAGE: &'static str = "iarsee.checklist/1";
    type Operation = Item;

    fn validate_operation(op: &Item) -> Result<(), Error> {
        if op.slot as usize >= CHECKLIST_SIZE
            || op.label.len() > LABEL_BYTES
            || (op.label.is_empty() && op.done)
            || op.label.chars().any(|c| {
                c.is_control()
                    || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{206f}')
            })
        {
            return Err(Error::InvalidOperation);
        }
        Ok(())
    }

    fn transition(&self, _: Participant, op: &Item) -> Result<Self, Error> {
        Self::validate_operation(op)?;
        let mut next = self.clone();
        next.slots[op.slot as usize] =
            (!op.label.is_empty()).then(|| (op.label.as_str().into(), op.done));
        Ok(next)
    }
}
