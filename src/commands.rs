use std::collections::HashMap;

use crate::model::Action;

/// Slash-command names exposed for completion (without the leading slash).
pub const COMMANDS: &[&str] = &[
    "help",
    "about",
    "start",
    "channel",
    "bans",
    "layout",
    "effects",
    "settings",
    "float",
    "detach",
    "catalog",
    "rooms",
    "room",
    "peers",
    "peerapps",
    "transfers",
    "friends",
    "studio",
    "list",
    "links",
    "desktop",
    "avatars",
    "keys",
    "unread",
    "nextunread",
    "mentions",
    "app",
    "join",
    "j",
    "msg",
    "me",
    "query",
    "nick",
    "part",
    "quit",
    "whois",
    "op",
    "deop",
    "voice",
    "devoice",
    "kick",
    "topic",
    "mode",
    "invite",
    "notice",
    "server",
    "connect",
    "profiles",
    "disconnect",
    "alias",
    "unalias",
    "highlight",
    "ignore",
    "notify",
    "popup",
    "timer",
    "script",
    "theme",
    "split",
    "close",
    "clear",
    "search",
    "plugin",
    "history",
    "palette",
    "demo",
    "demos",
    "reload",
    "users",
    "next",
    "prev",
];

const MAX_INPUT: usize = 16 * 1024;
const MAX_WIRE: usize = 510;
const MAX_ALIAS_DEPTH: usize = 16;
pub(crate) fn reject_invitation(input: &str) -> Result<(), String> {
    let lower = input.to_ascii_lowercase();
    if lower.contains("iarsee-room-v1.")
        || lower.contains("iarsee-device-v1.")
        || lower.contains("iarsee-outbox-v1.")
    {
        Err(
            "Keep native invitations, outbox codes and device cards out of IRC. Open /rooms."
                .into(),
        )
    } else if lower.contains("iarsee-peer-v1.") {
        Err("Keep peer invitations out of IRC. Open /peers to join privately.".into())
    } else {
        Ok(())
    }
}

/// Parse user input into local actions and complete IRC lines without CRLF.
pub fn parse(
    input: &str,
    target: &str,
    nick: &str,
    aliases: &HashMap<String, String>,
) -> Result<Vec<Action>, String> {
    parse_inner(input, target, nick, aliases, 0)
}

fn safe_text(s: &str) -> bool {
    !s.chars().any(|c| matches!(c, '\r' | '\n' | '\0'))
}

fn atom(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(':')
        && !s
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == ',')
}

fn required_atom<'a>(s: &'a str, what: &str) -> Result<&'a str, String> {
    if atom(s) {
        Ok(s)
    } else {
        Err(format!("Invalid or missing {what}"))
    }
}

fn split_first(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim_start()),
        None => (s, ""),
    }
}

fn wire(line: String) -> Result<Vec<Action>, String> {
    if line.len() > MAX_WIRE {
        Err("IRC line exceeds 510 bytes".into())
    } else {
        Ok(vec![Action::Send(line)])
    }
}

fn messages(command: &str, target: &str, text: &str, action: bool) -> Result<Vec<Action>, String> {
    required_atom(target, "target")?;
    if text.is_empty() {
        return Err("Message cannot be empty".into());
    }
    let prefix = format!(
        "{command} {target} :{}",
        if action { "\x01ACTION " } else { "" }
    );
    let suffix = if action { "\x01" } else { "" };
    let capacity = MAX_WIRE
        .checked_sub(prefix.len() + suffix.len())
        .filter(|&n| n > 0)
        .ok_or_else(|| "Target is too long".to_string())?;
    let mut remaining = text;
    let mut result = Vec::new();
    while !remaining.is_empty() {
        let mut end = remaining.len().min(capacity);
        while !remaining.is_char_boundary(end) {
            end -= 1;
        }
        if end == 0 {
            return Err("Target leaves too little space for message".into());
        }
        result.push(Action::Send(format!(
            "{prefix}{}{suffix}",
            &remaining[..end]
        )));
        remaining = &remaining[end..];
    }
    Ok(result)
}

fn expand_alias(template: &str, args: &str, target: &str, nick: &str) -> String {
    let words: Vec<&str> = args.split_whitespace().collect();
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'$') {
            chars.next();
            out.push('$');
        } else if chars.peek() == Some(&'*') {
            chars.next();
            out.push_str(args);
        } else if chars.peek().is_some_and(|c| c.is_ascii_digit()) {
            let mut digits = String::new();
            while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
                digits.push(chars.next().unwrap());
            }
            let index = digits.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
            let rest = chars.peek() == Some(&'-');
            if rest {
                chars.next();
            }
            if let Some(i) = index {
                if rest {
                    if i < words.len() {
                        out.push_str(&words[i..].join(" "));
                    }
                } else if let Some(word) = words.get(i) {
                    out.push_str(word);
                }
            }
        } else {
            let mut name = String::new();
            while chars.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                name.push(chars.next().unwrap());
            }
            match name.as_str() {
                "chan" => out.push_str(target),
                "me" => out.push_str(nick),
                _ => {
                    out.push('$');
                    out.push_str(&name);
                }
            }
        }
    }
    out
}

fn parse_inner(
    input: &str,
    target: &str,
    nick: &str,
    aliases: &HashMap<String, String>,
    depth: usize,
) -> Result<Vec<Action>, String> {
    if input.len() > MAX_INPUT || !safe_text(input) || !safe_text(target) || !safe_text(nick) {
        return Err("Input contains invalid characters or is too long".into());
    }
    if input.is_empty() {
        return Err("Input is empty".into());
    }
    reject_invitation(input)?;
    let Some(command_line) = input.strip_prefix('/') else {
        return messages("PRIVMSG", target, input, false);
    };
    let (name, rest) = split_first(command_line);
    let name = name.to_ascii_lowercase();
    if name.is_empty() {
        return Err("Missing command".into());
    }
    if let Some(template) = aliases.get(&name) {
        if matches!(name.as_str(), "kick" | "voice" | "op") {
            return Err(format!(
                "Remove the /{name} alias before using this moderation command."
            ));
        }
        if depth >= MAX_ALIAS_DEPTH {
            return Err("Alias expansion limit exceeded".into());
        }
        let expanded = expand_alias(template, rest, target, nick);
        let expanded = if expanded.starts_with('/') {
            expanded
        } else {
            format!("/{expanded}")
        };
        return parse_inner(&expanded, target, nick, aliases, depth + 1);
    }
    match name.as_str() {
        "highlight" | "ignore" | "notify" | "popup" | "timer" | "script" | "alias" | "unalias"
        | "theme" | "split" | "close" | "clear" | "search" | "plugin" | "history" | "palette"
        | "demo" | "reload" | "users" | "next" | "prev" | "nextunread" | "mentions" => {
            Ok(vec![Action::Local(name, rest.to_string())])
        }
        "help" => Ok(vec![Action::Print(format!(
            "Commands: {}. Try /studio for scripts, /list for channels or /keys for shortcuts.",
            COMMANDS.join(", ")
        ))]),
        "server" | "connect" => {
            let args: Vec<&str> = rest.split_whitespace().collect();
            if args.is_empty() || args.len() > 3 {
                return Err("Usage: /server host [+port] [nick]".into());
            }
            let host = required_atom(args[0], "host")?;
            let port = if args.len() > 1 {
                args[1]
                    .strip_prefix('+')
                    .unwrap_or(args[1])
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p != 0)
                    .ok_or("Invalid port")?
            } else {
                6697
            };
            let new_nick = if args.len() > 2 { args[2] } else { nick };
            required_atom(new_nick, "nick")?;
            if host.len() > 253 || new_nick.len() > 128 {
                return Err("Host or nick is too long".into());
            }
            Ok(vec![Action::Connect {
                host: host.into(),
                port,
                tls: true,
                nick: new_nick.into(),
            }])
        }
        "disconnect" => {
            if !rest.is_empty() {
                return Err("Usage: /disconnect".into());
            }
            Ok(vec![Action::Disconnect])
        }
        "msg" | "notice" => {
            let (dest, text) = split_first(rest);
            messages(
                if name == "msg" { "PRIVMSG" } else { "NOTICE" },
                dest,
                text,
                false,
            )
        }
        "me" => messages("PRIVMSG", target, rest, true),
        "query" => {
            let (dest, text) = split_first(rest);
            required_atom(dest, "nick")?;
            if dest.len() > 128 {
                return Err("Nick is too long".into());
            }
            let mut actions = vec![Action::Query(dest.into())];
            if !text.is_empty() {
                actions.extend(messages("PRIVMSG", dest, text, false)?);
            }
            Ok(actions)
        }
        "join" | "j" => {
            let (channel, key) = split_first(rest);
            required_atom(channel, "channel")?;
            if !key.is_empty() {
                required_atom(key, "key")?;
            }
            wire(format!(
                "JOIN {channel}{}",
                if key.is_empty() {
                    String::new()
                } else {
                    format!(" {key}")
                }
            ))
        }
        "nick" | "whois" => {
            required_atom(rest, &name)?;
            wire(format!("{} {rest}", name.to_ascii_uppercase()))
        }
        "part" => {
            let (first, tail) = split_first(rest);
            let (channel, reason) = if first.starts_with(['#', '&', '+', '!']) {
                (first, tail)
            } else {
                (target, rest)
            };
            required_atom(channel, "channel")?;
            wire(format!(
                "PART {channel}{}",
                if reason.is_empty() {
                    String::new()
                } else {
                    format!(" :{reason}")
                }
            ))
        }
        "quit" => wire(if rest.is_empty() {
            "QUIT".into()
        } else {
            format!("QUIT :{rest}")
        }),
        "op" | "deop" | "voice" | "devoice" => {
            let (first, tail) = split_first(rest);
            let (channel, users) = if first.starts_with(['#', '&', '+', '!']) {
                (first, tail)
            } else {
                (target, rest)
            };
            required_atom(channel, "channel")?;
            let users: Vec<&str> = users.split_whitespace().collect();
            if users.is_empty() || users.len() > 4 || users.iter().any(|u| !atom(u)) {
                return Err("Expected one to four nicknames".into());
            }
            let mode = match name.as_str() {
                "op" => "+o",
                "deop" => "-o",
                "voice" => "+v",
                _ => "-v",
            };
            let modes = format!("{}{}", &mode[..1], mode[1..].repeat(users.len()));
            wire(format!("MODE {channel} {modes} {}", users.join(" ")))
        }
        "kick" => {
            let (first, tail) = split_first(rest);
            let (channel, tail) = if first.starts_with(['#', '&', '+', '!']) {
                (first, tail)
            } else {
                (target, rest)
            };
            let (user, reason) = split_first(tail);
            required_atom(channel, "channel")?;
            required_atom(user, "nick")?;
            wire(format!(
                "KICK {channel} {user}{}",
                if reason.is_empty() {
                    String::new()
                } else {
                    format!(" :{reason}")
                }
            ))
        }
        "topic" => {
            let (first, tail) = split_first(rest);
            let (channel, topic) = if first.starts_with(['#', '&', '+', '!']) {
                (first, tail)
            } else {
                (target, rest)
            };
            required_atom(channel, "channel")?;
            wire(format!(
                "TOPIC {channel}{}",
                if topic.is_empty() {
                    String::new()
                } else {
                    format!(" :{topic}")
                }
            ))
        }
        "mode" => {
            let (dest, modes) = split_first(rest);
            required_atom(dest, "target")?;
            if modes.split_whitespace().any(|s| !atom(s)) {
                return Err("Invalid mode parameters".into());
            }
            wire(format!(
                "MODE {dest}{}",
                if modes.is_empty() {
                    String::new()
                } else {
                    format!(" {modes}")
                }
            ))
        }
        "invite" => {
            let (user, channel) = split_first(rest);
            required_atom(user, "nick")?;
            let channel = if channel.is_empty() { target } else { channel };
            required_atom(channel, "channel")?;
            wire(format!("INVITE {user} {channel}"))
        }
        _ => Err(format!("Unknown command: /{name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(input: &str) -> Result<Vec<Action>, String> {
        parse(input, "#room", "alice", &HashMap::new())
    }

    #[test]
    fn peer_invitations_never_become_irc_messages() {
        for input in [
            "IARSEE-ROOM-V1.example",
            "/msg nick iarsee-device-v1.example",
            "/msg nick IARSEE-OUTBOX-V1.example",
        ] {
            assert!(p(input).unwrap_err().contains("/rooms"));
        }
        for input in [
            "iarsee-peer-v1.example",
            "/msg nick IARSEE-PEER-V1.example",
            "/timer add 5 iarsee-peer-v1.example",
        ] {
            assert!(p(input).unwrap_err().contains("/peers"));
        }
    }

    #[test]
    fn common_commands() {
        assert_eq!(
            p("hello").unwrap(),
            vec![Action::Send("PRIVMSG #room :hello".into())]
        );
        assert_eq!(
            p("/j #other").unwrap(),
            vec![Action::Send("JOIN #other".into())]
        );
        assert_eq!(
            p("/me waves").unwrap(),
            vec![Action::Send("PRIVMSG #room :\x01ACTION waves\x01".into())]
        );
        assert_eq!(
            p("/op bob carol").unwrap(),
            vec![Action::Send("MODE #room +oo bob carol".into())]
        );
        assert_eq!(
            p("/query bob hi").unwrap(),
            vec![
                Action::Query("bob".into()),
                Action::Send("PRIVMSG bob :hi".into())
            ]
        );
    }

    #[test]
    fn reviewed_moderation_cannot_be_redirected_by_a_new_alias() {
        for command in ["kick", "voice", "op"] {
            let aliases = HashMap::from([(command.into(), "/quit".into())]);
            assert!(parse(&format!("/{command} #room fern"), "#room", "me", &aliases).is_err());
        }
    }

    #[test]
    fn aliases_and_cycles() {
        let mut aliases = HashMap::new();
        aliases.insert("greet".into(), "msg $1 hello $1- from $me in $chan".into());
        assert_eq!(
            parse("/greet bob friend", "#room", "alice", &aliases).unwrap(),
            vec![Action::Send(
                "PRIVMSG bob :hello bob friend from alice in #room".into()
            )]
        );
        aliases.insert("loop".into(), "/loop".into());
        assert!(parse("/loop", "#room", "alice", &aliases).is_err());
        aliases.insert("sayargs".into(), "msg bob $$ $*".into());
        assert_eq!(
            parse("/sayargs one two", "#room", "alice", &aliases).unwrap(),
            vec![Action::Send("PRIVMSG bob :$ one two".into())]
        );
    }

    #[test]
    fn safety_and_lengths() {
        assert!(p("/msg bob hi\r\nOPER root secret").is_err());
        assert!(p("/raw PASS secret").is_err());
        assert!(p("/join #room key extra").is_err());
        let text = "🦀".repeat(300);
        let actions = p(&text).unwrap();
        assert!(actions.len() > 1);
        let mut rebuilt = String::new();
        for action in actions {
            let Action::Send(line) = action else {
                panic!("expected wire line")
            };
            assert!(line.len() <= 510);
            rebuilt.push_str(line.strip_prefix("PRIVMSG #room :").unwrap());
        }
        assert_eq!(rebuilt, text);
    }

    #[test]
    fn local_and_server() {
        assert_eq!(
            p("/THEME dark blue").unwrap(),
            vec![Action::Local("theme".into(), "dark blue".into())]
        );
        assert_eq!(
            p("/server irc.example +6697 bob").unwrap(),
            vec![Action::Connect {
                host: "irc.example".into(),
                port: 6697,
                tls: true,
                nick: "bob".into()
            }]
        );
        assert!(p("/server irc.example 0").is_err());
    }
}
