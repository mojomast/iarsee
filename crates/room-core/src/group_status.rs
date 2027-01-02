//! Local guidance for a group, independent of transport and storage. The host
//! supplies verified facts and must recheck them at dispatch. A status is not
//! authority to send, admit a device, or resume an interrupted session.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credential {
    Missing,
    ChangedDevice,
    Verified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Membership {
    /// Also use while the freshness of the membership decision is unknown.
    AwaitingConfirmation,
    /// Terminal for this session. A new invitation requires separate approval.
    Removed,
    Conflicted,
    /// Requires a fresh, verified roster. Reconnecting cannot establish this.
    Current,
}

/// An interruption means processing may have advanced without a durable
/// result. Keep it set for the lifetime of that session, even after reconnect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Processing {
    InterruptedSend,
    InterruptedReceive,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum History {
    Incomplete,
    Complete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Offline,
    Online,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupConditions {
    pub credential: Credential,
    pub membership: Membership,
    pub processing: Processing,
    pub history: History,
    pub connection: Connection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupStatus {
    MissingCredential,
    ChangedDevice,
    AwaitingConfirmation,
    Removed,
    ConflictedMembership,
    InterruptedSend,
    InterruptedReceive,
    IncompleteHistory(Connection),
    Current(Connection),
}

impl GroupConditions {
    /// Show the first blocker only. Recompute from all facts after each
    /// change; resolving a warning never clears the other conditions.
    pub fn status(self) -> GroupStatus {
        use GroupStatus::*;
        match (self.credential, self.membership, self.processing) {
            (_, Membership::Removed, _) => Removed,
            (Credential::Missing, _, _) => MissingCredential,
            (Credential::ChangedDevice, _, _) => ChangedDevice,
            (_, Membership::Conflicted, _) => ConflictedMembership,
            (_, _, Processing::InterruptedSend) => InterruptedSend,
            (_, _, Processing::InterruptedReceive) => InterruptedReceive,
            (_, Membership::AwaitingConfirmation, _) => AwaitingConfirmation,
            (Credential::Verified, Membership::Current, Processing::Ready) => match self.history {
                History::Incomplete => IncompleteHistory(self.connection),
                History::Complete => Current(self.connection),
            },
        }
    }
}

/// Explicit user choices only. Reconnect restores transport only. A fresh
/// session requires independent verification and a new membership decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryAction {
    ReviewCredential,
    VerifyDevice,
    WaitForConfirmation,
    ReviewMembership,
    RequestNewSession,
    Reconnect,
    CatchUp,
}

impl GroupStatus {
    pub fn can_send(self) -> bool {
        self == Self::Current(Connection::Online)
    }

    pub fn recovery_action(self) -> Option<RecoveryAction> {
        use RecoveryAction::*;
        match self {
            Self::MissingCredential => Some(ReviewCredential),
            Self::ChangedDevice => Some(VerifyDevice),
            Self::AwaitingConfirmation => Some(WaitForConfirmation),
            Self::Removed | Self::Current(Connection::Online) => None,
            Self::ConflictedMembership => Some(ReviewMembership),
            Self::InterruptedSend | Self::InterruptedReceive => Some(RequestNewSession),
            Self::IncompleteHistory(Connection::Offline) | Self::Current(Connection::Offline) => {
                Some(Reconnect)
            }
            Self::IncompleteHistory(Connection::Online) => Some(CatchUp),
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::MissingCredential => "Device credential missing. Review your saved identity.",
            Self::ChangedDevice => "Device changed. Verify the device before pairing again.",
            Self::AwaitingConfirmation => "Waiting for confirmation of group membership.",
            Self::Removed => "This device was removed from the group. This session has ended.",
            Self::ConflictedMembership => "Membership changes conflict. Review group membership.",
            Self::InterruptedSend => {
                "Send interrupted. Delivery is unknown. Do not resend. Request a new trusted session."
            }
            Self::InterruptedReceive => {
                "Receive interrupted. Do not retry the message. Request a new trusted session."
            }
            Self::IncompleteHistory(Connection::Offline) => {
                "History is incomplete. Reconnect to catch up before sending."
            }
            Self::IncompleteHistory(Connection::Online) => {
                "History is incomplete. Catch up before sending."
            }
            Self::Current(Connection::Offline) => "Offline. Reconnect to check group membership.",
            Self::Current(Connection::Online) => "Online. Membership and history are current.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Connection::*, GroupStatus::*, RecoveryAction::*, *};

    const CURRENT: GroupConditions = GroupConditions {
        credential: Credential::Verified,
        membership: Membership::Current,
        processing: Processing::Ready,
        history: History::Complete,
        connection: Online,
    };

    #[test]
    fn only_verified_current_complete_online_conditions_allow_sending() {
        for credential in [
            Credential::Missing,
            Credential::ChangedDevice,
            Credential::Verified,
        ] {
            for membership in [
                Membership::AwaitingConfirmation,
                Membership::Removed,
                Membership::Conflicted,
                Membership::Current,
            ] {
                for processing in [
                    Processing::InterruptedSend,
                    Processing::InterruptedReceive,
                    Processing::Ready,
                ] {
                    for history in [History::Incomplete, History::Complete] {
                        for connection in [Offline, Online] {
                            let facts = GroupConditions {
                                credential,
                                membership,
                                processing,
                                history,
                                connection,
                            };
                            let status = facts.status();
                            assert_eq!(status.can_send(), facts == CURRENT, "{facts:?}");
                            if membership == Membership::Removed {
                                assert_eq!(status, Removed);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn identity_and_membership_block_reconnect_and_catch_up() {
        for connection in [Offline, Online] {
            let mut facts = GroupConditions {
                credential: Credential::Missing,
                membership: Membership::Conflicted,
                history: History::Incomplete,
                connection,
                ..CURRENT
            };
            assert_eq!(facts.status(), MissingCredential);
            facts.credential = Credential::ChangedDevice;
            assert_eq!(facts.status(), ChangedDevice);
            facts.credential = Credential::Verified;
            assert_eq!(facts.status(), ConflictedMembership);
            facts.membership = Membership::AwaitingConfirmation;
            assert_eq!(facts.status(), AwaitingConfirmation);
            facts.membership = Membership::Current;
            assert_eq!(facts.status(), IncompleteHistory(connection));
            facts.history = History::Complete;
            assert_eq!(facts.status(), Current(connection));
        }
    }

    #[test]
    fn interrupted_processing_precludes_in_place_recovery() {
        for (processing, expected) in [
            (Processing::InterruptedSend, InterruptedSend),
            (Processing::InterruptedReceive, InterruptedReceive),
        ] {
            let mut facts = GroupConditions {
                processing,
                membership: Membership::AwaitingConfirmation,
                connection: Offline,
                history: History::Incomplete,
                ..CURRENT
            };
            assert_eq!(facts.status(), expected);
            facts.connection = Online;
            facts.membership = Membership::Current;
            assert_eq!(facts.status(), expected);
            facts.history = History::Complete;
            assert_eq!(facts.status(), expected);
        }
    }

    #[test]
    fn distinct_local_messages_and_only_the_next_safe_action() {
        let mut messages = std::collections::HashSet::new();
        for (status, action) in [
            (MissingCredential, Some(ReviewCredential)),
            (ChangedDevice, Some(VerifyDevice)),
            (AwaitingConfirmation, Some(WaitForConfirmation)),
            (Removed, None),
            (ConflictedMembership, Some(ReviewMembership)),
            (InterruptedSend, Some(RequestNewSession)),
            (InterruptedReceive, Some(RequestNewSession)),
            (IncompleteHistory(Offline), Some(Reconnect)),
            (IncompleteHistory(Online), Some(CatchUp)),
            (Current(Offline), Some(Reconnect)),
            (Current(Online), None),
        ] {
            assert_eq!(status.recovery_action(), action);
            let message: &'static str = status.message();
            assert!(crate::printable(message, 120));
            assert!(messages.insert(message));
        }
    }
}
