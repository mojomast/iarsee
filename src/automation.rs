//! User-driven automation. Incoming messages never execute commands.
use crate::model::Wire;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const PREFERENCE: &str = "automation";
const LIMIT: usize = 64;
const MAX_TEXT: usize = 300;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub highlights: Vec<String>,
    pub ignores: Vec<String>,
    pub flash: bool,
    /// Built-in nickname menu entries, not executable templates.
    pub popup: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            highlights: Vec::new(),
            ignores: Vec::new(),
            flash: true,
            popup: ["message", "mention", "copy", "whois", "kick", "voice", "op"]
                .into_iter()
                .map(str::to_string)
                .collect(),
        }
    }
}

#[derive(Default)]
pub struct Automation {
    pub config: Config,
    timers: Vec<Timer>,
    last_fire: Option<Instant>,
}

struct Timer {
    id: u64,
    connection: u64,
    channel: String,
    text: String,
    due: Instant,
}

/// A timer payload is plain text only; the caller must send it as a channel message,
/// never feed it into the command parser.
pub struct Due {
    pub connection: u64,
    pub channel: String,
    pub text: String,
}

fn safe(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

fn popup_name(s: &str) -> bool {
    matches!(
        s,
        "message" | "mention" | "copy" | "whois" | "kick" | "voice" | "op"
    )
}

impl Automation {
    pub fn load(&mut self, value: &str) -> Result<(), String> {
        let config: Config =
            serde_json::from_str(value).map_err(|_| "Invalid automation preferences")?;
        if config.highlights.len() > LIMIT
            || config.ignores.len() > LIMIT
            || config.popup.len() > 7
            || config.highlights.iter().any(|s| !safe(s, 128))
            || config.ignores.iter().any(|s| !safe(s, 128))
            || config.popup.iter().any(|s| !popup_name(s))
        {
            return Err("Invalid automation preferences".into());
        }
        self.config = config;
        Ok(())
    }

    pub fn save(&self) -> Result<String, String> {
        serde_json::to_string(&self.config)
            .map_err(|_| "Could not serialize automation preferences".into())
    }

    /// Match only chat messages, so ignores cannot suppress connection or membership state.
    pub fn ignored(&self, wire: &Wire) -> bool {
        if !matches!(wire.command.as_str(), "PRIVMSG" | "NOTICE") {
            return false;
        }
        let nick = wire.prefix.split('!').next().unwrap_or("");
        !nick.is_empty() && self.config.ignores.iter().any(|mask| wildcard(mask, nick))
    }

    #[cfg(test)]
    pub fn highlighted(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        self.config
            .highlights
            .iter()
            .any(|s| text.contains(&s.to_lowercase()))
    }

    pub fn popup_enabled(&self, name: &str) -> bool {
        self.config.popup.iter().any(|s| s == name)
    }

    /// Locally invoked commands only. Returns a non-sensitive status; true means save config.
    pub fn command(
        &mut self,
        name: &str,
        args: &str,
        connection: u64,
        channel: &str,
    ) -> Result<(String, bool), String> {
        let (op, value) = args
            .trim()
            .split_once(char::is_whitespace)
            .unwrap_or((args.trim(), ""));
        let value = value.trim();
        match name {
            "highlight" | "ignore" => {
                let list = if name == "highlight" {
                    &mut self.config.highlights
                } else {
                    &mut self.config.ignores
                };
                match op {
                    "add" if safe(value, 128) => {
                        if list.len() >= LIMIT {
                            return Err("Rule limit reached".into());
                        }
                        if !list.iter().any(|v| v.eq_ignore_ascii_case(value)) {
                            list.push(value.into());
                        }
                        Ok(("Rule added".into(), true))
                    }
                    "remove" if safe(value, 128) => {
                        list.retain(|v| !v.eq_ignore_ascii_case(value));
                        Ok(("Rule removed".into(), true))
                    }
                    "list" | "" if value.is_empty() => {
                        Ok((format!("{} rule(s)", list.len()), false))
                    }
                    _ => Err(format!("Usage: /{name} add|remove <rule>, or /{name} list")),
                }
            }
            "notify" => match args.trim() {
                "on" | "off" => {
                    self.config.flash = args.trim() == "on";
                    Ok(("Notification preference updated".into(), true))
                }
                _ => Err("Usage: /notify on|off".into()),
            },
            "popup" => {
                if !popup_name(value) || !matches!(op, "on" | "off") {
                    return Err(
                        "Usage: /popup on|off message|mention|copy|whois|kick|voice|op".into(),
                    );
                }
                self.config.popup.retain(|v| v != value);
                if op == "on" {
                    self.config.popup.push(value.into());
                }
                Ok(("Nickname menu updated".into(), true))
            }
            "timer" => {
                if op == "cancel" {
                    let id: u64 = value.parse().map_err(|_| "Usage: /timer cancel <id>")?;
                    self.timers.retain(|t| t.id != id);
                    return Ok(("Timer cancelled".into(), false));
                }
                if op == "list" && value.is_empty() {
                    return Ok((format!("{} timer(s)", self.timers.len()), false));
                }
                let (seconds, text) = value
                    .split_once(char::is_whitespace)
                    .ok_or("Usage: /timer add <seconds> <message>")?;
                let seconds: u64 = seconds.parse().map_err(|_| "Invalid timer delay")?;
                if op != "add"
                    || !(1..=86400).contains(&seconds)
                    || !safe(text.trim(), MAX_TEXT)
                    || text.trim().starts_with('/')
                    || !safe(channel, 200)
                    || !channel.starts_with(['#', '&', '+', '!'])
                    || connection == 0
                {
                    return Err(
                        "Invalid timer: use a channel, delay 1–86400 seconds, and plain text"
                            .into(),
                    );
                }
                if self.timers.len() >= LIMIT {
                    return Err("Timer limit reached".into());
                }
                let id = (1..=u64::MAX)
                    .find(|id| self.timers.iter().all(|t| t.id != *id))
                    .unwrap();
                self.timers.push(Timer {
                    id,
                    connection,
                    channel: channel.into(),
                    text: text.trim().into(),
                    due: Instant::now() + Duration::from_secs(seconds),
                });
                Ok((format!("Timer {id} scheduled"), false))
            }
            "script" => script(op, value, channel).map(|output| (output, false)),
            _ => Err("Unknown automation command".into()),
        }
    }

    pub fn cancel_connection(&mut self, connection: u64) {
        self.timers.retain(|t| t.connection != connection);
    }

    pub fn cancel_channel(&mut self, connection: u64, channel: &str) {
        self.timers
            .retain(|t| t.connection != connection || !t.channel.eq_ignore_ascii_case(channel));
    }

    /// At most one message per two seconds globally; overdue timers do not burst.
    pub fn tick(&mut self, now: Instant) -> Option<Due> {
        if self
            .last_fire
            .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_secs(2))
        {
            return None;
        }
        let index = self.timers.iter().position(|t| t.due <= now)?;
        let timer = self.timers.remove(index);
        self.last_fire = Some(now);
        Some(Due {
            connection: timer.connection,
            channel: timer.channel,
            text: timer.text,
        })
    }

    #[cfg(test)]
    pub(crate) fn make_timers_due(&mut self) {
        for timer in &mut self.timers {
            timer.due = Instant::now();
        }
    }
}

/// Compose local transforms. The operation list is separate from the data;
/// output is displayed as a notice and never parsed as another command.
fn script(operations: &str, input: &str, channel: &str) -> Result<String, String> {
    const USAGE: &str =
        "Usage: /script upper|lower|length|words|sort|unique|reverse|channel <text>";
    if !safe(input, MAX_TEXT) || operations.len() > 96 {
        return Err(USAGE.into());
    }
    let mut value = input.to_owned();
    for (index, op) in operations.split('|').enumerate() {
        if index >= 8 {
            return Err("Use at most eight script operations".into());
        }
        value = match op {
            "upper" => value.to_uppercase(),
            "lower" => value.to_lowercase(),
            "length" => format!("{} characters", value.chars().count()),
            "words" => format!("{} words", value.split_whitespace().count()),
            "sort" | "unique" | "reverse" => {
                let mut words = value.split_whitespace().collect::<Vec<_>>();
                if op == "reverse" {
                    words.reverse();
                } else if op == "unique" {
                    let mut seen = std::collections::HashSet::new();
                    words.retain(|word| seen.insert(*word));
                } else {
                    words.sort_unstable();
                }
                words.join(" ")
            }
            "channel" if safe(channel, 200) => format!("{channel}: {value}"),
            _ => return Err(USAGE.into()),
        };
        if !safe(&value, 1024) {
            return Err("Script output exceeded its limit".into());
        }
    }
    Ok(value)
}

// ASCII case-insensitive glob with bounded memory and no recursive backtracking.
fn wildcard(pattern: &str, text: &str) -> bool {
    let p = pattern.to_ascii_lowercase().into_bytes();
    let t = text.to_ascii_lowercase().into_bytes();
    let (mut i, mut j, mut star, mut retry) = (0, 0, None, 0);
    while j < t.len() {
        if i < p.len() && (p[i] == b'?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == b'*' {
            star = Some(i);
            i += 1;
            retry = j;
        } else if let Some(s) = star {
            retry += 1;
            j = retry;
            i = s + 1;
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == b'*' {
        i += 1;
    }
    i == p.len()
}

/// Pass the application's own valid HWND, never a handle derived from IRC data.
#[cfg(windows)]
pub fn flash_window(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx,
    };
    if hwnd == 0 {
        return;
    }
    let info = FLASHWINFO {
        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
        hwnd: hwnd as _,
        dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
        uCount: 3,
        dwTimeout: 0,
    };
    unsafe {
        FlashWindowEx(&info);
    }
}

/// Send a native desktop notification on Linux via `notify-send` or `gdbus`
/// (`org.freedesktop.Notifications`). Safe against shell interpolation; never blocks.
#[cfg(target_os = "linux")]
pub fn notify_desktop(title: &str, body: &str) {
    use std::process::{Command, Stdio};

    let clean = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_control() || *c == ' ')
            .take(200)
            .collect()
    };
    let title = clean(title);
    let body = clean(body);
    if title.is_empty() && body.is_empty() {
        return;
    }

    let _ = std::thread::Builder::new()
        .name("iarsee-notify".into())
        .spawn(move || {
            let sent = Command::new("notify-send")
                .args(["--app-name=iarsee", "--icon=iarsee", "--", &title, &body])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if sent {
                return;
            }
            let _ = Command::new("gdbus")
                .args([
                    "call",
                    "--session",
                    "--dest",
                    "org.freedesktop.Notifications",
                    "--object-path",
                    "/org/freedesktop/Notifications",
                    "--method",
                    "org.freedesktop.Notifications.Notify",
                    "iarsee",
                    "0",
                    "iarsee",
                    &title,
                    &body,
                    "[]",
                    "{}",
                    "5000",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scripts_only_transform_local_text() {
        assert_eq!(
            script("lower|unique|sort|channel", "Tea Coffee tea", "#lab").unwrap(),
            "#lab: coffee tea"
        );
        assert_eq!(script("upper", "/quit", "#lab").unwrap(), "/QUIT");
        assert!(script("upper|send", "hello", "#lab").is_err());
        assert!(script(&"upper|".repeat(9), "hello", "#lab").is_err());
    }
    #[test]
    fn matching_and_filter_scope() {
        let mut a = Automation::default();
        a.command("ignore", "add bot*", 1, "#x").unwrap();
        a.command("highlight", "add urgent", 1, "#x").unwrap();
        let mut w = Wire {
            prefix: "Bot123!u@h".into(),
            command: "PRIVMSG".into(),
            ..Default::default()
        };
        assert!(a.ignored(&w));
        w.command = "JOIN".into();
        assert!(!a.ignored(&w));
        assert!(a.highlighted("URGENT news"));
        assert!(!a.highlighted("ordinary"));
    }
    #[test]
    fn timers_are_scoped_bounded_and_rate_limited() {
        let mut a = Automation::default();
        assert!(a.command("timer", "add 1 /quit", 1, "#x").is_err());
        a.command("timer", "add 1 hello", 1, "#x").unwrap();
        a.command("timer", "add 1 world", 1, "#x").unwrap();
        let now = Instant::now() + Duration::from_secs(2);
        assert_eq!(a.tick(now).unwrap().text, "hello");
        assert!(a.tick(now).is_none());
        a.cancel_channel(1, "#X");
        assert!(a.tick(now + Duration::from_secs(3)).is_none());
    }
    #[test]
    fn preferences_are_validated() {
        let mut a = Automation::default();
        let saved = a.save().unwrap();
        assert!(a.load(&saved).is_ok());
        assert!(a.load(r#"{"popup":["arbitrary command"]}"#).is_err());
    }
}
