use crate::model::{Buffer, Kind, Line, Session};

fn channel(name: &str, topic: &str, users: &[&str], messages: &[(&str, &str)]) -> Buffer {
    Buffer {
        name: name.into(),
        topic: topic.into(),
        users: users.iter().map(|s| (*s).into()).collect(),
        lines: messages
            .iter()
            .enumerate()
            .map(|(i, (nick, text))| Line {
                time: format!("{:02}:{:02}", 10 + i / 60, i % 60),
                nick: (*nick).into(),
                text: (*text).into(),
                kind: if nick.is_empty() {
                    Kind::Event
                } else {
                    Kind::Chat
                },
                highlight: false,
            })
            .collect(),
        ..Default::default()
    }
}

pub fn session() -> Session {
    let lounge = channel(
        "#lounge",
        "A little room for good company, records & works in progress",
        &[
            "@moth", "@sable", "+fern", "+orbit", "ada", "aster", "bloom", "byte", "cinder",
            "dune", "echo", "fable", "fig", "gale", "hazel", "juniper", "rune", "lumen", "marble",
            "nori", "opal", "piper", "quill", "sora",
        ],
        &[
            ("moth", "morning, room. what's on the desk today?"),
            ("fern", "a tiny mixer and a very large cup of tea"),
            (
                "orbit",
                "trying to rescue a turntable with a sticky cue lever",
            ),
            ("sable", "the patient has excellent taste"),
            ("", "juniper joined the conversation"),
            ("juniper", "hello! brought the rain in with me"),
            ("rune", "perfect weather for a listening afternoon"),
            ("nori", "i found a little field recorder at the market"),
            ("fig", "what's the first thing you're recording?"),
            ("nori", "the train bridge at dusk, if the wind behaves"),
            ("lumen", "wind never reads the brief"),
            ("moth", "neither do cats"),
            (
                "aster",
                "i made a sleeve for my headphones from leftover canvas",
            ),
            ("fern", "practical and charming is a powerful combination"),
            ("orbit", "cue lever update: old grease, not a broken spring"),
            ("sable", "a rare hardware repair with a happy middle"),
            ("bloom", "anyone have a favorite small desk speaker?"),
            ("rune", "i'm partial to anything with a proper volume knob"),
            (
                "marble",
                "and a power light that doesn't illuminate the ceiling",
            ),
            ("bloom", "adding both to the requirements document"),
            (
                "nori",
                "bridge recording has a lovely low hum underneath it",
            ),
            ("fig", "leave the hum in. that's the place speaking"),
            ("juniper", "exactly. clean isn't always the same as clear"),
            ("fern", "this is also my philosophy for pencil sketches"),
            ("sora", "the best ones still have the searching lines"),
            (
                "moth",
                "i'd love to see those if you feel like sharing later",
            ),
            ("fern", "deal! once i've found a corner with decent light"),
            (
                "orbit",
                "turntable is spinning again. calling that a good day",
            ),
            ("sable", "small victories club meets here, apparently"),
            ("rune", "best kind of club"),
        ],
    );
    let rust = channel(
        "#rust",
        "Thoughtful code, small tools, and room to ask questions",
        &[
            "@ada", "+quill", "byte", "cinder", "dune", "hazel", "rune", "lumen", "opal", "piper",
        ],
        &[
            ("ada", "what are we making this week?"),
            ("byte", "a little index for my notes, entirely local"),
            ("quill", "nice. plain text underneath?"),
            ("byte", "yes, the index is disposable and the notes aren't"),
            ("hazel", "that's a very comforting distinction"),
            (
                "cinder",
                "i'm learning how to make error messages less mysterious",
            ),
            (
                "rune",
                "show the next useful action, not just what went wrong",
            ),
            ("opal", "and keep the original context nearby"),
            ("", "piper joined the conversation"),
            ("piper", "hello! working on a small color picker"),
            ("lumen", "keyboard friendly?"),
            ("piper", "that's the plan, including the sliders"),
            (
                "ada",
                "test with a long label too. it finds interesting layouts",
            ),
            ("dune", "and a narrow window"),
            ("byte", "my search now handles filenames with spaces"),
            ("quill", "a milestone worth celebrating"),
            (
                "cinder",
                "i changed 'invalid input' to name the actual field",
            ),
            ("hazel", "future you says thank you"),
            ("piper", "trying a warmer neutral for the picker background"),
            ("rune", "does it still let the cool colors feel cool?"),
            ("piper", "good question. comparing against paper white now"),
            (
                "lumen",
                "screenshots side by side beat my color memory every time",
            ),
            ("ada", "same with performance: measure before polishing"),
            ("dune", "and keep the test case around for next time"),
            (
                "byte",
                "the disposable index just rebuilt in under a second",
            ),
            ("quill", "that sounds like a lovely failure recovery story"),
            ("byte", "delete button is suddenly much less intimidating"),
            (
                "cinder",
                "i'm borrowing 'disposable index' as a design principle",
            ),
            ("rune", "durable source, replaceable convenience"),
            ("opal", "put that on a tiny poster above the monitor"),
        ],
    );
    let mut design = channel(
        "#design",
        "Details, drafts, and generous critique",
        &["sable", "piper", "rune"],
        &[
            ("piper", "the new spacing gives the labels room to breathe"),
            ("sable", "the quieter border helps, too"),
        ],
    );
    design.unread = 2;
    let mut hardware = channel(
        "#hardware",
        "Tools on the bench",
        &["orbit", "nori", "rune"],
        &[
            (
                "orbit",
                "cleaned the encoder and the scratchy volume is gone",
            ),
            ("nori", "saving that tip for my little recorder"),
        ],
    );
    hardware.unread = 3;
    let music = channel(
        "#listening",
        "Share what you're hearing",
        &["fern", "fig", "moth", "rune"],
        &[
            ("fig", "today's soundtrack is rain on the window"),
            ("fern", "excellent stereo image"),
        ],
    );
    let garden = channel(
        "#offtopic",
        "The bits between projects",
        &["juniper", "bloom", "rune"],
        &[("bloom", "the windowsill basil has staged a comeback")],
    );
    let query1 = channel(
        "fern",
        "A private conversation",
        &[],
        &[
            ("fern", "i saved you a seat for the listening afternoon"),
            ("rune", "bringing tea and my best headphones"),
        ],
    );
    let query2 = channel(
        "piper",
        "A private conversation",
        &[],
        &[
            ("piper", "thanks for the color picker feedback!"),
            ("rune", "happy to help"),
        ],
    );
    let status = Buffer {
        name: "Status".into(),
        topic: "Offline demo workspace".into(),
        lines: vec![Line {
            time: "10:00".into(),
            text: "Welcome to the offline demo. Conversations are illustrative.".into(),
            kind: Kind::Event,
            ..Default::default()
        }],
        ..Default::default()
    };
    Session {
        name: "iarsee Lab".into(),
        nick: "rune".into(),
        online: false,
        buffers: vec![
            status, lounge, rust, design, hardware, music, garden, query1, query2,
        ],
        ..Default::default()
    }
}
