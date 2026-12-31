use std::collections::HashMap;
use std::io;

use iarsee_sdk::{Event, View, serve};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Vote {
    A,
    B,
}

struct Poll {
    question: String,
    votes: HashMap<String, Vote>,
    missed: u64,
}

impl Poll {
    fn handle(&mut self, event: Event) -> View {
        let mut draft = None;
        match event {
            Event::Open | Event::Restore { .. } => {}
            Event::Command { input } if !input.trim().is_empty() => {
                self.question = input
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(70)
                    .collect();
                self.reset();
            }
            Event::Action { label } => match label.as_str() {
                "A" => draft = Some("vote A".to_owned()),
                "B" => draft = Some("vote B".to_owned()),
                "Reset" => self.reset(),
                "Results" => {
                    let (a, b) = self.tally();
                    draft = Some(format!("Poll: {} — A: {a}, B: {b}", self.question));
                }
                _ => {}
            },
            Event::Chat { nick, text, .. } => {
                let text = text.trim();
                let vote = if text.eq_ignore_ascii_case("vote A") {
                    Some(Vote::A)
                } else if text.eq_ignore_ascii_case("vote B") {
                    Some(Vote::B)
                } else {
                    None
                };
                if let Some(vote) = vote {
                    self.votes.insert(nick.to_ascii_lowercase(), vote);
                }
            }
            Event::Gap { missed } => self.missed = self.missed.saturating_add(missed),
            Event::Command { .. } | Event::Request { .. } | Event::Activity { .. } => {}
        }

        let (a, b) = self.tally();
        let mut view = View::new()
            .line(&self.question)
            .line(format!("A: {a}   B: {b}"))
            .line("Vote in chat with vote A or vote B.");
        if self.missed > 0 {
            view = view.line(format!(
                "Missed {} chat events; the tally may be incomplete.",
                self.missed
            ));
        }
        if let Some(draft) = draft {
            view = view.draft(draft);
        }
        view
    }

    fn reset(&mut self) {
        self.votes.clear();
        self.missed = 0;
    }

    fn tally(&self) -> (usize, usize) {
        let a = self.votes.values().filter(|&&vote| vote == Vote::A).count();
        (a, self.votes.len() - a)
    }
}

fn main() -> io::Result<()> {
    let mut poll = Poll {
        question: "Which option should win?".to_owned(),
        votes: HashMap::new(),
        missed: 0,
    };
    serve(|event| poll.handle(event))
}
