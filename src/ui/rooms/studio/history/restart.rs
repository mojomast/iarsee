//! Read-only text for local recovery evidence and the separate consent steps.
pub(crate) const MISSING_PEER: &str = "The other device’s recovery copy is unavailable here. Missing edits and conflicts are unknown. Nothing has been merged.";

pub(crate) fn counts(ours: usize, theirs: usize) -> String {
    format!("Edits recorded on this device · Yours: {ours} · From peer: {theirs}")
}

pub(crate) fn next_step(can_retry: bool) -> &'static str {
    if can_retry {
        "Compare device fingerprints and use a fresh invitation. If both devices recover this instance, open Studio · Recovery. Each person must review the project, choose Renew sharing, then choose Sync my earlier edits to send their own history."
    } else {
        "Reconnection is unavailable. Save any history you want to keep. A new project offer will need fresh approval."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locally_recorded_counts_do_not_imply_a_peer_comparison() {
        assert_eq!(
            counts(50, 0),
            "Edits recorded on this device · Yours: 50 · From peer: 0"
        );
        assert!(MISSING_PEER.contains("unavailable here"));
        assert!(MISSING_PEER.contains("conflicts are unknown"));
    }

    #[test]
    fn renewal_precedes_sync_and_expired_retries_offer_neither() {
        let ready = next_step(true);
        let invite = ready.find("fresh invitation").unwrap();
        let renewal = ready.find("Renew sharing").unwrap();
        let sync = ready.find("Sync my earlier edits").unwrap();
        assert!(invite < renewal && renewal < sync);
        let expired = next_step(false);
        assert!(!expired.contains("Renew sharing") && !expired.contains("Sync my earlier edits"));
        assert!(expired.contains("fresh approval"));
    }
}
