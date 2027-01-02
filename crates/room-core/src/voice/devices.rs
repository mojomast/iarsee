//! Synthetic inventory only. The host assigns unique, stable IDs across
//! both directions and must never recycle an ID for a different endpoint.
//! Enumeration and selection have no stream or device side effects.

use crate::{Error, printable};

pub const MAX_ENDPOINTS: usize = 64;
pub const MAX_LABEL_BYTES: usize = 128;

/// Local opaque token, unrelated to a room member's DeviceId.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EndpointId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Endpoint<'a> {
    pub id: EndpointId,
    pub direction: Direction,
    pub label: &'a str,
    pub is_default: bool,
}

/// Borrows a complete snapshot. An empty list and absent defaults are valid.
#[derive(Default)]
pub struct Inventory<'a> {
    endpoints: &'a [Endpoint<'a>],
    selected: Option<EndpointId>,
}

impl<'a> Inventory<'a> {
    pub fn endpoints(&self) -> &[Endpoint<'a>] {
        self.endpoints
    }

    /// A default is a display hint only, never a fallback route.
    pub fn default_for(&self, direction: Direction) -> Option<EndpointId> {
        self.endpoints
            .iter()
            .find(|item| item.direction == direction && item.is_default)
            .map(|item| item.id)
    }

    /// Replace all facts. Reject ambiguous snapshots and discard stale routes
    /// even on error. A returning endpoint requires another local selection.
    pub fn refresh(&mut self, endpoints: &'a [Endpoint<'a>]) -> Result<(), Error> {
        let previous = self.selected.take();
        self.endpoints = &[];
        if endpoints.len() > MAX_ENDPOINTS {
            return Err(Error::Full);
        }
        for (index, item) in endpoints.iter().enumerate() {
            if !printable(item.label, MAX_LABEL_BYTES)
                || endpoints[..index].iter().any(|prior| {
                    prior.id == item.id
                        || (item.is_default
                            && prior.is_default
                            && prior.direction == item.direction)
                })
            {
                return Err(Error::Invalid);
            }
        }
        self.endpoints = endpoints;
        self.selected = previous.filter(|&id| self.is_output(id));
        Ok(())
    }

    fn is_output(&self, id: EndpointId) -> bool {
        self.endpoints
            .iter()
            .any(|item| item.id == id && item.direction == Direction::Output)
    }

    /// Only an explicit local selection can establish a new output route.
    pub fn select_output(&mut self, id: EndpointId) -> Result<(), Error> {
        self.selected = self.is_output(id).then_some(id);
        self.selected.ok_or(Error::Invalid).map(|_| ())
    }

    /// The host must also check VoiceCall::may_play and stop on route loss.
    pub fn selected_output(&self) -> Option<EndpointId> {
        self.selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIC: Endpoint<'static> = Endpoint {
        id: EndpointId(1),
        direction: Direction::Input,
        label: "Headset",
        is_default: true,
    };
    const A: Endpoint<'static> = Endpoint {
        id: EndpointId(2),
        direction: Direction::Output,
        ..MIC
    };
    const B: Endpoint<'static> = Endpoint {
        id: EndpointId(3),
        is_default: false,
        ..A
    };

    #[test]
    fn duplicate_labels_are_distinct_and_only_outputs_are_selectable() {
        let mut inventory = Inventory::default();
        inventory.refresh(&[MIC, A, B]).unwrap();
        assert_eq!(inventory.endpoints().len(), 3);
        assert_eq!(inventory.default_for(Direction::Input), Some(MIC.id));
        inventory.select_output(B.id).unwrap();
        assert_eq!(inventory.selected_output(), Some(B.id));
        for id in [MIC.id, EndpointId(99)] {
            assert_eq!(inventory.select_output(id), Err(Error::Invalid));
            assert_eq!(inventory.selected_output(), None);
        }
    }

    #[test]
    fn duplicate_ids_or_defaults_invalidate_the_entire_snapshot() {
        for invalid in [
            [A, Endpoint { id: A.id, ..B }],
            [MIC, Endpoint { id: MIC.id, ..A }],
            [
                A,
                Endpoint {
                    is_default: true,
                    ..B
                },
            ],
        ] {
            let mut inventory = Inventory::default();
            inventory.refresh(&[A]).unwrap();
            inventory.select_output(A.id).unwrap();
            assert_eq!(inventory.refresh(&invalid), Err(Error::Invalid));
            assert!(inventory.endpoints().is_empty());
            assert_eq!(inventory.selected_output(), None);
        }
    }

    #[test]
    fn default_change_and_reordering_do_not_redirect_playback() {
        let changed = [
            Endpoint {
                is_default: true,
                ..B
            },
            Endpoint {
                is_default: false,
                ..A
            },
        ];
        let mut inventory = Inventory::default();
        inventory.refresh(&[A, B]).unwrap();
        assert_eq!(inventory.default_for(Direction::Output), Some(A.id));
        inventory.select_output(A.id).unwrap();
        inventory.refresh(&changed).unwrap();
        assert_eq!(inventory.default_for(Direction::Output), Some(B.id));
        assert_eq!(inventory.selected_output(), Some(A.id));
    }

    #[test]
    fn unplug_or_direction_change_requires_explicit_reselection() {
        let input = [Endpoint {
            direction: Direction::Input,
            ..B
        }];
        for snapshot in [&[A][..], &[], &input] {
            let mut inventory = Inventory::default();
            inventory.refresh(&[A, B]).unwrap();
            inventory.select_output(B.id).unwrap();
            inventory.refresh(snapshot).unwrap();
            assert_eq!(inventory.selected_output(), None);
            inventory.refresh(&[A, B]).unwrap();
            assert_eq!(inventory.selected_output(), None);
            inventory.select_output(B.id).unwrap();
            assert_eq!(inventory.selected_output(), Some(B.id));
        }
    }

    #[test]
    fn enumeration_alone_requests_zero_stream_opens() {
        let mut inventory = Inventory::default();
        let mut routes = Vec::new();
        for snapshot in [&[][..], &[MIC], &[B], &[MIC, A, B], &[]] {
            inventory.refresh(snapshot).unwrap();
            routes.extend(inventory.selected_output());
        }
        assert!(routes.is_empty());
        assert_eq!(inventory.default_for(Direction::Output), None);
    }

    #[test]
    fn endpoint_and_label_limits_are_enforced() {
        let label = "x".repeat(MAX_LABEL_BYTES + 1);
        let oversized = [Endpoint { label: &label, ..A }];
        let mut inventory = Inventory::default();
        assert_eq!(inventory.refresh(&[B; MAX_ENDPOINTS + 1]), Err(Error::Full));
        assert_eq!(inventory.refresh(&oversized), Err(Error::Invalid));
    }
}
