//! Compare complete ordered logs, never just the final counter or vote.
use std::ops::RangeInclusive;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditRelation {
    /// No independently recovered peer copy was supplied.
    MissingPeer,
    Equal,
    /// The local copy lacks a suffix present in the peer copy.
    LocalPrefix,
    /// The peer copy lacks a suffix present in the local copy.
    PeerPrefix,
    /// Different edits occupy the same actor sequence.
    Conflict,
}

/// One actor's log, viewed from the device requesting review. Counts include
/// replaced votes. All reported sequence numbers are one-based.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EditComparison {
    pub local_count: usize,
    pub peer_count: Option<usize>,
    pub common_prefix: usize,
    pub relation: EditRelation,
}

impl EditComparison {
    pub(crate) fn compare<T: Eq>(local: &[T], peer: Option<&[T]>) -> Self {
        let local_count = local.len();
        let Some(peer) = peer else {
            return Self {
                local_count,
                peer_count: None,
                common_prefix: 0,
                relation: EditRelation::MissingPeer,
            };
        };
        let common_prefix = local.iter().zip(peer).take_while(|(a, b)| a == b).count();
        let relation = match (common_prefix == local_count, common_prefix == peer.len()) {
            (true, true) => EditRelation::Equal,
            (true, false) => EditRelation::LocalPrefix,
            (false, true) => EditRelation::PeerPrefix,
            (false, false) => EditRelation::Conflict,
        };
        Self {
            local_count,
            peer_count: Some(peer.len()),
            common_prefix,
            relation,
        }
    }

    pub fn missing_locally(&self) -> Option<RangeInclusive<usize>> {
        let end = self.peer_count?;
        (self.relation == EditRelation::LocalPrefix && self.common_prefix < end)
            .then(|| self.common_prefix + 1..=end)
    }

    pub fn missing_on_peer(&self) -> Option<RangeInclusive<usize>> {
        (self.relation == EditRelation::PeerPrefix && self.common_prefix < self.local_count)
            .then(|| self.common_prefix + 1..=self.local_count)
    }

    pub fn first_conflict(&self) -> Option<usize> {
        (self.relation == EditRelation::Conflict && self.common_prefix < self.local_count)
            .then(|| self.common_prefix + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absence_is_distinct_from_an_empty_log() {
        let absent = EditComparison::compare(&[1], None);
        assert_eq!(absent.relation, EditRelation::MissingPeer);
        assert_eq!(absent.peer_count, None);
        assert_eq!(absent.missing_on_peer(), None);
        let empty = EditComparison::compare(&[1], Some(&[]));
        assert_eq!(empty.peer_count, Some(0));
        assert_eq!(empty.missing_on_peer(), Some(1..=1));
    }

    #[test]
    fn all_bounded_prefix_lengths_report_exact_missing_sequences() {
        let log = [0; 50];
        for a in 0..=50 {
            for b in 0..=50 {
                let result = EditComparison::compare(&log[..a], Some(&log[..b]));
                assert_eq!(result.common_prefix, a.min(b));
                assert_eq!(result.first_conflict(), None);
                assert_eq!(result.relation == EditRelation::Equal, a == b);
                assert_eq!(result.missing_locally(), (a < b).then_some(a + 1..=b));
                assert_eq!(result.missing_on_peer(), (b < a).then_some(b + 1..=a));
            }
        }
    }

    #[test]
    fn unequal_overlap_is_never_a_missing_suffix_even_if_the_end_matches() {
        for i in 0..50 {
            let mut peer = [0; 50];
            peer[i] = 1;
            let c = EditComparison::compare(&[0; 50], Some(&peer));
            assert_eq!(c.first_conflict(), Some(i + 1));
            assert_eq!(c.common_prefix, i);
            assert_eq!(c.missing_locally(), None);
            assert_eq!(c.missing_on_peer(), None);
        }
        assert_eq!(
            EditComparison::compare(&[1, 2], Some(&[1, 3, 4])).first_conflict(),
            Some(2)
        );
    }
}
