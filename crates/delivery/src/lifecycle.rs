//! Display evidence for one outgoing protected message. These labels carry
//! no send permission and do not change the queue or retry schedule.

use crate::{OutboundStatus, schedule::Evidence};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lifecycle {
    QueuedLocally,
    DeliveryUnconfirmed,
    /// The peer acknowledged the message; the local receipt is unconfirmed.
    ReceiptUnconfirmed,
    DeliveredToDevice,
}

impl From<OutboundStatus> for Lifecycle {
    fn from(status: OutboundStatus) -> Self {
        match status {
            OutboundStatus::Queued => Self::QueuedLocally,
            OutboundStatus::Submitted => Self::DeliveryUnconfirmed,
            OutboundStatus::Acknowledged => Self::DeliveredToDevice,
        }
    }
}

impl Lifecycle {
    /// Use only for a row in the same validated checkpoint's `pending` list.
    /// For a recovered save, use the exact [`crate::Checkpoint::enqueue_status`]
    /// result instead. A sequence alone cannot identify a saved attempt.
    pub fn pending(submitted_through: u64, sequence: u64) -> Self {
        if sequence <= submitted_through {
            Self::DeliveryUnconfirmed
        } else {
            Self::QueuedLocally
        }
    }

    /// Observations for the schedule's own reviewed message, even after
    /// cancellation or expiry. A start alone says nothing about delivery,
    /// including whether an earlier exchange already offered the message.
    pub fn from_evidence(evidence: Evidence) -> Option<Self> {
        if evidence.receipt_confirmed {
            Some(Self::DeliveredToDevice)
        } else if evidence.peer_acknowledged {
            Some(Self::ReceiptUnconfirmed)
        } else if evidence.offered {
            Some(Self::DeliveryUnconfirmed)
        } else {
            None
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::QueuedLocally => "Queued locally",
            Self::DeliveryUnconfirmed => {
                "Needs attention · Delivery unconfirmed · May have arrived"
            }
            Self::ReceiptUnconfirmed => "Peer acknowledged · Local receipt unconfirmed",
            Self::DeliveredToDevice => "Delivered to device · No read receipt",
        }
    }

    /// Guidance for the first message in the manual exchange view.
    pub fn retry_hint(self, selected: bool) -> Option<&'static str> {
        match self {
            Self::QueuedLocally | Self::DeliveredToDevice => None,
            Self::ReceiptUnconfirmed => Some(
                "Check the original outbox entry before retrying. The other device already acknowledged this message.",
            ),
            Self::DeliveryUnconfirmed if selected => Some(
                "Retry selected. Check with your peer before confirming. Their device may have acknowledged this message even if the receipt wasn’t saved.",
            ),
            Self::DeliveryUnconfirmed => Some(
                "A failed exchange can still deliver text. Check with your peer before retrying. Use Include first message; retyping creates a new message.",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_intent_never_proves_delivery() {
        let queued = Lifecycle::from(OutboundStatus::Queued);
        let submitted = Lifecycle::from(OutboundStatus::Submitted);
        assert_eq!(Lifecycle::pending(4, 5), queued);
        assert_eq!(Lifecycle::pending(5, 5), submitted);
        assert_eq!(Lifecycle::pending(6, 5), submitted);
        assert_eq!(queued.label(), "Queued locally");
        assert!(submitted.label().contains("May have arrived"));
        assert!(
            submitted
                .retry_hint(false)
                .unwrap()
                .contains("Include first message")
        );
        assert!(
            submitted
                .retry_hint(true)
                .unwrap()
                .contains("before confirming")
        );
        for selected in [false, true] {
            assert_eq!(queued.retry_hint(selected), None);
        }
    }

    #[test]
    fn a_start_cannot_establish_or_clear_a_submission() {
        assert_eq!(Lifecycle::from_evidence(Evidence::default()), None);
        let started = Evidence {
            starts: 1,
            ..Evidence::default()
        };
        assert_eq!(Lifecycle::from_evidence(started), None);
        let offered = Evidence {
            offered: true,
            ..started
        };
        assert_eq!(
            Lifecycle::from_evidence(offered),
            Some(Lifecycle::DeliveryUnconfirmed)
        );
    }

    #[test]
    fn saved_receipt_outweighs_peer_ack_and_peer_ack_outweighs_offer() {
        let ack = Evidence {
            starts: 1,
            offered: true,
            peer_acknowledged: true,
            receipt_confirmed: false,
        };
        let observed = Lifecycle::from_evidence(ack).unwrap();
        assert_eq!(observed, Lifecycle::ReceiptUnconfirmed);
        assert!(observed.label().contains("Local receipt unconfirmed"));
        assert!(
            observed
                .retry_hint(false)
                .unwrap()
                .contains("already acknowledged")
        );
        assert_eq!(observed.retry_hint(true), observed.retry_hint(false));

        let delivered = Lifecycle::from(OutboundStatus::Acknowledged);
        // Reconciliation may also find a receipt before the first flight.
        for prior in [ack, Evidence::default()] {
            let saved = Evidence {
                peer_acknowledged: true,
                receipt_confirmed: true,
                ..prior
            };
            assert_eq!(Lifecycle::from_evidence(saved), Some(delivered));
        }
        assert!(delivered.label().contains("No read receipt"));
        assert_eq!(delivered.retry_hint(true), None);
    }
}
