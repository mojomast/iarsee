//! Test-only three-member transcript. The fixed roster supplies sender slots;
//! the payload records which prior chat lines the author had observed.
use std::collections::BTreeMap;

pub(super) const PREFIX: &[u8] = b"chat-v2";
const MAX: usize = 128;

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Chat {
    // Sender and one-based sequence identify a line. Include held lines in
    // the same bound as visible ones. Replay rebuilds both from MLS history.
    records: BTreeMap<(usize, u8), ([u8; 3], String)>,
    through: [u8; 3],
    required: [u8; 3],
}

impl Chat {
    pub(super) fn progress(&self) -> ([u8; 3], [u8; 3], usize) {
        (self.through, self.required, self.records.len())
    }

    pub(super) fn missing(&self) -> usize {
        total(self.required) - self.records.len()
    }

    pub(super) fn compose(&self, me: usize, text: &str) -> Result<Vec<u8>, &'static str> {
        if self.records.len() != total(self.through) {
            return Err("missing chat history");
        }
        if self.records.len() >= MAX || !iarsee_room_core::printable(text, 4096) {
            return Err("invalid chat or full history");
        }
        let mut stamp = self.through;
        stamp[me] += 1;
        Ok([PREFIX, &stamp, text.as_bytes()].concat())
    }

    fn accept(&mut self, sender: usize, body: &[u8]) -> Result<(), &'static str> {
        self.accept_with_space(sender, body, MAX - self.records.len())
    }

    pub(super) fn accept_with_space(
        &mut self,
        sender: usize,
        body: &[u8],
        remaining: usize,
    ) -> Result<(), &'static str> {
        let (stamp, text) = body.split_first_chunk::<3>().ok_or("short chat header")?;
        let text = std::str::from_utf8(text).map_err(|_| "invalid UTF-8")?;
        let seq = stamp[sender];
        if seq == 0
            || total(*stamp) > MAX
            || self.records.len() >= MAX
            || !iarsee_room_core::printable(text, 4096)
        {
            return Err("invalid chat or full history");
        }
        if self.records.contains_key(&(sender, seq)) {
            return Err("repeated chat sequence");
        }
        // Reserve space for missing predecessors even when delivery is reversed.
        let required = std::array::from_fn(|i| self.required[i].max(stamp[i]));
        if total(required) > MAX {
            return Err("chat dependencies exceed capacity");
        }
        // Include this line and all gaps in the shared chat/board budget.
        // A missing predecessor can use its slot without growing `required`.
        if total(required) - self.records.len() > remaining {
            return Err("capacity");
        }
        // Check both directions, including when a prerequisite arrives late.
        // Cycles and omitted transitive dependencies are inconsistent history.
        for (&(author, index), (prior, _)) in &self.records {
            let follows = stamp[author] >= index;
            let precedes = prior[sender] >= seq;
            if (follows && precedes)
                || (follows && !includes(stamp, prior))
                || (precedes && !includes(prior, stamp))
            {
                return Err("inconsistent chat history");
            }
        }
        self.required = required;
        self.records
            .insert((sender, seq), (*stamp, text.to_owned()));
        // A missing predecessor stays hidden, including after restart. Bound
        // the work by the number of accepted records, even for cyclic claims.
        loop {
            let before = self.through;
            for author in 0..3 {
                let mut candidate = self.through;
                candidate[author] += 1;
                if let Some((stamp, _)) = self.records.get(&(author, candidate[author]))
                    && includes(&candidate, stamp)
                {
                    self.through = candidate;
                }
            }
            if before == self.through {
                return Ok(());
            }
        }
    }

    pub(super) fn visible(&self) -> Vec<(usize, &str)> {
        let mut lines = self
            .records
            .iter()
            .filter(|((author, seq), _)| *seq <= self.through[*author])
            .collect::<Vec<_>>();
        // Honest causally later lines have larger totals. Concurrent ties
        // use the immutable, verified roster order, never arrival order.
        lines.sort_by_key(|(id, (stamp, _))| (total(*stamp), **id));
        lines
            .into_iter()
            .map(|(&(author, _), (_, text))| (author, text.as_str()))
            .collect()
    }
}

fn total(stamp: [u8; 3]) -> usize {
    stamp.into_iter().map(usize::from).sum()
}

fn includes(after: &[u8; 3], before: &[u8; 3]) -> bool {
    after.iter().zip(before).all(|(a, b)| a >= b)
}

#[tokio::test]
async fn concurrent_chat_and_missing_predecessor_converge_after_restart() {
    use super::{AppReview, group};
    let ([mut a, mut b, mut c], pins) = group();
    let first = a.say("red");
    let second = a.say("gold");
    let concurrent = b.say("blue");
    c.deliver(&b, &pins, &concurrent).await;
    c.deliver(&a, &pins, &second).await;
    assert_eq!(c.chat.visible(), [(1, "blue")]);
    let mut c = c
        .suspend()
        .unwrap()
        .resume(&pins, [None; 3], AppReview::Enabled)
        .unwrap();
    assert_eq!(c.chat.compose(2, "wait"), Err("missing chat history"));
    b.deliver(&a, &pins, &first).await;
    b.deliver(&a, &pins, &second).await;
    a.deliver(&b, &pins, &concurrent).await;
    assert_eq!(c.deliver(&b, &pins, &first).await, 0);
    let response = c.say("done");
    b.deliver(&c, &pins, &response).await;
    a.deliver(&c, &pins, &response).await;
    assert_eq!(
        a.chat.visible(),
        [(0, "red"), (1, "blue"), (0, "gold"), (2, "done")]
    );
    assert_eq!(a.chat, b.chat);
    assert_eq!(b.chat, c.chat);
}

#[test]
fn duplicate_or_regressed_dependencies_cannot_rewrite_an_accepted_line() {
    let mut chat = Chat::default();
    chat.accept(0, b"\x01\x01\x00held").unwrap();
    for bad in [
        &b"\x01\x01\x00conflict"[..],
        b"\x02\x00\x00regressed",
        b"\xff\x00\x00full",
    ] {
        assert!(chat.accept(0, bad).is_err());
    }
    assert!(chat.visible().is_empty());
    chat.accept(1, b"\x00\x01\x00first").unwrap();
    assert_eq!(chat.visible(), [(1, "first"), (0, "held")]);
}

#[test]
fn late_dependencies_cannot_create_cycles_or_invert_causal_order() {
    for reverse in [false, true] {
        let mut chat = Chat::default();
        let mut lines = [(0, b"\x01\x01\x00a"), (1, b"\x00\x01\x01b")];
        if reverse {
            lines.reverse();
        }
        chat.accept(lines[0].0, lines[0].1).unwrap();
        assert_eq!(
            chat.accept(lines[1].0, lines[1].1),
            Err("inconsistent chat history")
        );
        assert!(chat.visible().is_empty());
    }
    let mut chat = Chat::default();
    chat.accept(0, b"\x01\x01\x00a").unwrap();
    assert_eq!(
        chat.accept(1, b"\x01\x01\x00b"),
        Err("inconsistent chat history")
    );
}

#[test]
fn held_lines_reserve_capacity_for_missing_predecessors() {
    let mut chat = Chat::default();
    for i in 2..=128 {
        chat.accept(0, &[i, 0, 0, b'a']).unwrap();
    }
    assert_eq!(
        chat.accept(1, b"\x00\x01\x00b"),
        Err("chat dependencies exceed capacity")
    );
    chat.accept(0, b"\x01\x00\x00first").unwrap();
    assert_eq!(chat.visible().len(), MAX);
}
