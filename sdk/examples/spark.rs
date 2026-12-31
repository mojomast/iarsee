// Spark's fixed-point tick calculation is ported from holman/spark, MIT:
// https://github.com/holman/spark/blob/5ef0299542776a180179fef32ccc175179f69709/spark
use std::collections::VecDeque;
use std::io;

use iarsee_sdk::{Event, View, serve};

const LIMIT: usize = 32;
const TICKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

fn chart(values: &VecDeque<i64>) -> String {
    let Some(&min) = values.iter().min() else {
        return String::new();
    };
    let max = *values.iter().max().unwrap();
    if min == max {
        return "▅".repeat(values.len());
    }
    // Upstream uses eight ticks and 8-bit fixed-point integer division.
    // i128 prevents overflow for the entire i64 input range.
    let step = (((i128::from(max) - i128::from(min)) << 8) / 7).max(1);
    values
        .iter()
        .map(|&n| {
            let index = (((i128::from(n) - i128::from(min)) << 8) / step) as usize;
            TICKS[index.min(7)]
        })
        .collect()
}

fn parse_values(input: &str) -> Option<Vec<i64>> {
    let tokens = input
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty());
    let mut values = Vec::new();
    for token in tokens {
        // Like upstream, truncate the decimal portion before parsing.
        let integer = token.split_once('.').map_or(token, |(head, _)| head);
        values.push(integer.parse().ok()?);
    }
    (!values.is_empty()).then_some(values)
}

#[derive(Default)]
struct Spark {
    values: VecDeque<i64>,
    undo: Option<VecDeque<i64>>,
    missed: u64,
    error: bool,
}

impl Spark {
    fn add(&mut self, values: impl IntoIterator<Item = i64>) {
        self.undo = Some(self.values.clone());
        for value in values {
            if self.values.len() == LIMIT {
                self.values.pop_front();
            }
            self.values.push_back(value);
        }
    }

    fn handle(&mut self, event: Event) -> View {
        let mut share = false;
        match event {
            Event::Command { input } if !input.trim().is_empty() => {
                if let Some(values) = parse_values(&input) {
                    self.add(values);
                    self.error = false;
                } else {
                    self.error = true;
                }
            }
            Event::Chat { text, .. } => {
                let mut words = text.split_whitespace();
                if words
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("sample"))
                    && let (Some(value), None) = (words.next(), words.next())
                    && let Ok(value) = value.parse::<i64>()
                {
                    self.add([value]);
                }
            }
            Event::Action { label } => match label.as_str() {
                "Demo" => {
                    self.add([1, 5, 22, 13, 5]);
                    self.error = false;
                }
                "Undo" => {
                    if let Some(previous) = self.undo.take() {
                        self.values = previous;
                    }
                }
                "Clear" => {
                    self.undo = Some(self.values.clone());
                    self.values.clear();
                    self.missed = 0;
                    self.error = false;
                }
                "Share" => share = true,
                _ => {}
            },
            Event::Gap { missed } => self.missed = self.missed.saturating_add(missed),
            Event::Open
            | Event::Restore { .. }
            | Event::Command { .. }
            | Event::Request { .. }
            | Event::Activity { .. } => {}
        }

        let mut view = View::new().line("Channel sparkline — last 32 samples");
        if let (Some(min), Some(max), Some(latest)) = (
            self.values.iter().min(),
            self.values.iter().max(),
            self.values.back(),
        ) {
            let graph = chart(&self.values);
            let summary = format!("{graph}  min: {min}  max: {max}  latest: {latest}");
            view = view.line(graph).line(format!(
                "min: {min}  max: {max}  latest: {latest}  count: {}",
                self.values.len()
            ));
            if share {
                view = view.draft(format!("Spark: {summary}"));
            }
        } else {
            view = view.line("No samples yet.");
        }
        view = view.line("Use /app spark 1 2 3 4 or chat: sample 17");
        if self.error {
            view = view.line("Invalid input; enter comma- or space-separated numbers.");
        }
        if self.missed > 0 {
            view = view.line(format!(
                "Missed {} chat events; samples may be incomplete.",
                self.missed
            ));
        }
        view
    }
}

fn main() -> io::Result<()> {
    let mut spark = Spark::default();
    serve(|event| spark.handle(event))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_examples() {
        for (values, expected) in [
            ("1,5,22,13,5", "▁▂█▅▂"),
            ("0 30 55 80 33 150", "▁▂▃▄▂█"),
            ("5.5,20", "▁█"),
            ("1,2,3,4,100,5,10,20,50,300", "▁▁▁▁▃▁▁▁▂█"),
            ("1,50,100", "▁▄█"),
            ("2,4,8", "▁▃█"),
            ("1,2,3,4,5", "▁▂▄▆█"),
            ("1,1,1,1", "▅▅▅▅"),
        ] {
            assert_eq!(chart(&parse_values(values).unwrap().into()), expected);
        }
    }

    #[test]
    fn bounded_history_and_undo() {
        let mut app = Spark::default();
        app.add(0..32);
        app.add([32]);
        assert_eq!(app.values.front(), Some(&1));
        app.handle(Event::Action {
            label: "Undo".into(),
        });
        assert_eq!(app.values.front(), Some(&0));
        assert_eq!(app.values.len(), 32);
    }

    #[test]
    fn chat_command_and_share() {
        let mut app = Spark::default();
        app.handle(Event::Command {
            input: "1 2 3 4".into(),
        });
        app.handle(Event::Chat {
            nick: "a".into(),
            text: "sample 17".into(),
            highlight: false,
        });
        assert_eq!(app.values.back(), Some(&17));
        let view = app.handle(Event::Action {
            label: "Share".into(),
        });
        assert!(view.draft.unwrap().contains("latest: 17"));
        app.handle(Event::Command {
            input: "3 nope".into(),
        });
        assert_eq!(app.values.len(), 5);
        assert!(chart(&VecDeque::from([i64::MIN, i64::MAX])).ends_with('█'));
    }

    #[test]
    fn opt_in_channel_events_leave_the_view_unchanged() {
        let mut app = Spark::default();
        let initial = app.handle(Event::Open);
        assert_eq!(
            app.handle(Event::Request {
                nick: "ada".into(),
                input: "1 2 3".into(),
            }),
            initial
        );
        assert_eq!(
            app.handle(Event::Activity {
                kind: "message".into(),
            }),
            initial
        );
    }
}
