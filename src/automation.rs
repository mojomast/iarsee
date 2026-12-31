//! User-driven automation. Incoming messages never execute commands.
use crate::model::Wire;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const PREFERENCE: &str = "automation";
const LIMIT: usize = 64;
const MAX_TEXT: usize = 300;
const MAX_STEPS: usize = 8;
const EVENT_STEPS: usize = 64;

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
    variables: std::collections::HashMap<String, i64>,
    routines: std::collections::HashMap<String, Vec<LocalAction>>,
    handlers: Vec<Handler>,
}

#[derive(Clone)]
enum LocalAction {
    Notice(String),
    Inc(String),
    Dec(String),
    Set(String, i64),
    Unset(String),
    If(String, Comparison, i64, Box<LocalAction>),
    Run(String),
}

#[derive(Clone, Copy)]
enum Comparison {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

struct Handler {
    name: String,
    connection: u64,
    channel: String,
    needle: String,
    action: LocalAction,
}

fn identifier(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn local_action(s: &str, allow_run: bool) -> Result<LocalAction, String> {
    let (op, value) = s
        .trim()
        .split_once(char::is_whitespace)
        .ok_or("Expected notice, inc, if, or run action")?;
    let value = value.trim();
    match op {
        "notice" | "echo" if safe(value, MAX_TEXT) => Ok(LocalAction::Notice(value.into())),
        "inc" if value.starts_with('%') && identifier(&value[1..]) => {
            Ok(LocalAction::Inc(value[1..].to_ascii_lowercase()))
        }
        "dec" if value.starts_with('%') && identifier(&value[1..]) => {
            Ok(LocalAction::Dec(value[1..].to_ascii_lowercase()))
        }
        "unset" if value.starts_with('%') && identifier(&value[1..]) => {
            Ok(LocalAction::Unset(value[1..].to_ascii_lowercase()))
        }
        "set" => {
            let (name, number) = value
                .split_once(char::is_whitespace)
                .ok_or("Usage: set %name <integer>")?;
            if !name.starts_with('%') || !identifier(&name[1..]) {
                return Err("Invalid variable name".into());
            }
            let number = number.trim().parse().map_err(|_| "Invalid integer")?;
            Ok(LocalAction::Set(name[1..].to_ascii_lowercase(), number))
        }
        "run" if allow_run && identifier(value) => Ok(LocalAction::Run(value.to_ascii_lowercase())),
        "if" => {
            let (condition, body) = value
                .split_once(" then ")
                .ok_or("Usage: if %name >= 3 then notice <text>")?;
            let parts: Vec<_> = condition.split_whitespace().collect();
            if parts.len() != 3 || !parts[0].starts_with('%') || !identifier(&parts[0][1..]) {
                return Err("Invalid counter condition".into());
            }
            let cmp = match parts[1] {
                "==" => Comparison::Eq,
                "!=" => Comparison::Ne,
                "<" => Comparison::Lt,
                "<=" => Comparison::Le,
                ">" => Comparison::Gt,
                ">=" => Comparison::Ge,
                _ => return Err("Invalid counter comparison".into()),
            };
            let number = parts[2].parse().map_err(|_| "Invalid counter value")?;
            // A condition can contain only one primitive action, never another condition or call.
            if !matches!(
                body.split_whitespace().next(),
                Some("notice" | "echo" | "inc" | "dec" | "set" | "unset")
            ) {
                return Err("Condition must contain a primitive local action".into());
            }
            let action = local_action(body, false)?;
            Ok(LocalAction::If(
                parts[0][1..].to_ascii_lowercase(),
                cmp,
                number,
                Box::new(action),
            ))
        }
        _ => Err("Expected notice <text>, inc %name, if, or handler run <name>".into()),
    }
}

fn routine_body(body: &str) -> Result<Vec<LocalAction>, String> {
    if !safe(body, 2048) {
        return Err("Invalid routine body".into());
    }
    let steps = body
        .split(';')
        .map(|s| local_action(s, false))
        .collect::<Result<Vec<_>, _>>()?;
    if steps.len() > MAX_STEPS {
        return Err("Use at most eight routine steps".into());
    }
    Ok(steps)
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
            "script" => self
                .script_command(op, value, connection, channel)
                .map(|output| (output, false)),
            _ => Err("Unknown automation command".into()),
        }
    }

    pub fn cancel_connection(&mut self, connection: u64) {
        self.timers.retain(|t| t.connection != connection);
        self.handlers.retain(|h| h.connection != connection);
    }

    pub fn cancel_channel(&mut self, connection: u64, channel: &str) {
        self.timers
            .retain(|t| t.connection != connection || !t.channel.eq_ignore_ascii_case(channel));
        self.handlers
            .retain(|h| h.connection != connection || !h.channel.eq_ignore_ascii_case(channel));
    }

    fn run_action(&mut self, action: &LocalAction) -> Result<String, String> {
        match action {
            LocalAction::Notice(text) => self.expand_notice(text),
            LocalAction::Inc(name) => {
                if !self.variables.contains_key(name) && self.variables.len() >= LIMIT {
                    return Err("Variable limit reached".into());
                }
                let value = self.variables.entry(name.clone()).or_default();
                *value = value.checked_add(1).ok_or("Counter overflow")?;
                Ok(format!("%{name} = {value}"))
            }
            LocalAction::Dec(name) => {
                if !self.variables.contains_key(name) && self.variables.len() >= LIMIT {
                    return Err("Variable limit reached".into());
                }
                let value = self.variables.entry(name.clone()).or_default();
                *value = value.checked_sub(1).ok_or("Counter overflow")?;
                Ok(format!("%{name} = {value}"))
            }
            LocalAction::Set(name, number) => {
                if !self.variables.contains_key(name) && self.variables.len() >= LIMIT {
                    return Err("Variable limit reached".into());
                }
                self.variables.insert(name.clone(), *number);
                Ok(format!("%{name} = {number}"))
            }
            LocalAction::Unset(name) => {
                self.variables.remove(name);
                Ok(format!("%{name} unset"))
            }
            LocalAction::If(name, cmp, rhs, action) => {
                let lhs = self.variables.get(name).copied().unwrap_or(0);
                let matched = match cmp {
                    Comparison::Eq => lhs == *rhs,
                    Comparison::Ne => lhs != *rhs,
                    Comparison::Lt => lhs < *rhs,
                    Comparison::Le => lhs <= *rhs,
                    Comparison::Gt => lhs > *rhs,
                    Comparison::Ge => lhs >= *rhs,
                };
                if matched {
                    self.run_action(action)
                } else {
                    Ok(String::new())
                }
            }
            LocalAction::Run(_) => Err("Routines cannot call routines".into()),
        }
    }

    fn expand_notice(&self, text: &str) -> Result<String, String> {
        let mut chars = text.chars().peekable();
        let mut output = String::new();
        while let Some(c) = chars.next() {
            if c != '%' {
                output.push(c);
            } else if chars.peek() == Some(&'%') {
                chars.next();
                output.push('%');
            } else {
                let mut name = String::new();
                while chars
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
                {
                    name.push(chars.next().unwrap());
                }
                if name.is_empty() {
                    output.push('%');
                } else if identifier(&name) {
                    output.push_str(
                        &self
                            .variables
                            .get(&name.to_ascii_lowercase())
                            .copied()
                            .unwrap_or(0)
                            .to_string(),
                    );
                } else {
                    return Err("Invalid variable in notice".into());
                }
            }
            if output.len() > 1024 {
                return Err("Notice output exceeded its limit".into());
            }
        }
        Ok(output)
    }

    fn run_routine(&mut self, name: &str) -> Result<Vec<String>, String> {
        let steps = self
            .routines
            .get(&name.to_ascii_lowercase())
            .cloned()
            .ok_or("Unknown routine")?;
        let mut output = Vec::new();
        for step in &steps {
            let result = self.run_action(step)?;
            if !result.is_empty() {
                output.push(result);
            }
        }
        Ok(output)
    }

    fn script_command(
        &mut self,
        op: &str,
        value: &str,
        connection: u64,
        channel: &str,
    ) -> Result<String, String> {
        match op {
            "help" | "" => Ok("Script: set %n 0; get %n; routine count inc %n; if %n >= 3 then notice Count %n (the semicolon separates routine steps); run count; on watch contains urgent => run count; off watch; list; test urgent (Lab only). Prefix each command with /script. Transforms: upper|lower|length|words|sort|unique|reverse|channel <text>.".into()),
            "set" => {
                let (name, number) = value.split_once(char::is_whitespace).ok_or("Usage: /script set %name <integer>")?;
                if !name.starts_with('%') || !identifier(&name[1..]) { return Err("Invalid variable name".into()); }
                let number: i64 = number.trim().parse().map_err(|_| "Invalid integer")?;
                let name = name[1..].to_ascii_lowercase();
                if !self.variables.contains_key(&name) && self.variables.len() >= LIMIT { return Err("Variable limit reached".into()); }
                self.variables.insert(name.clone(), number);
                Ok(format!("%{name} = {number}"))
            }
            "inc" => self.run_action(&local_action(&format!("inc {value}"), false)?),
            "get" => {
                if !value.starts_with('%') || !identifier(&value[1..]) { return Err("Usage: /script get %name".into()); }
                let name = value[1..].to_ascii_lowercase();
                Ok(format!("%{name} = {}", self.variables.get(&name).copied().unwrap_or(0)))
            }
            "routine" => {
                let (name, body) = value.split_once(char::is_whitespace).ok_or("Usage: /script routine <name> <action>")?;
                if !identifier(name) { return Err("Invalid routine name".into()); }
                let name = name.to_ascii_lowercase();
                let action = routine_body(body)?;
                if !self.routines.contains_key(&name) && self.routines.len() >= LIMIT { return Err("Routine limit reached".into()); }
                self.routines.insert(name, action);
                Ok("Routine saved for this session".into())
            }
            "run" => {
                let output = self.run_routine(value)?;
                Ok(if output.is_empty() { "Routine completed".into() } else { output.join(" · ") })
            }
            "on" => {
                let (condition, body) = value.split_once(" => ").ok_or("Usage: /script on <name> contains <word> => <action>")?;
                let parts: Vec<_> = condition.split_whitespace().collect();
                if parts.len() != 3 || !identifier(parts[0]) || parts[1] != "contains" || !safe(parts[2], 128) || !safe(channel, 200) {
                    return Err("Usage: /script on <name> contains <word> => <action> in a channel".into());
                }
                let action = local_action(body, true)?;
                if let LocalAction::Run(name) = &action
                    && !self.routines.contains_key(name)
                {
                    return Err("Unknown routine".into());
                }
                let name = parts[0].to_ascii_lowercase();
                if self.handlers.iter().any(|h| h.name == name && h.connection == connection && h.channel.eq_ignore_ascii_case(channel)) { return Err("Handler already exists; remove it first".into()); }
                if self.handlers.len() >= LIMIT { return Err("Handler limit reached".into()); }
                self.handlers.push(Handler { name, connection, channel: channel.into(), needle: parts[2].to_lowercase(), action });
                Ok("Handler enabled for this channel until leaving or disconnecting".into())
            }
            "off" => {
                self.handlers.retain(|h| !(h.connection == connection && h.channel.eq_ignore_ascii_case(channel) && h.name.eq_ignore_ascii_case(value)));
                Ok("Handler removed".into())
            }
            "list" if value.is_empty() => Ok(format!("{} handler(s), {} routine(s), {} variable(s)", self.handlers.len(), self.routines.len(), self.variables.len())),
            _ => script(op, value, channel),
        }
    }

    /// Process only caller-vetted live channel chat. Never execute message content.
    pub fn channel_message(&mut self, connection: u64, channel: &str, text: &str) -> Vec<String> {
        if text.len() > 4096 {
            return Vec::new();
        }
        let text = text.to_lowercase();
        let actions: Vec<_> = self
            .handlers
            .iter()
            .filter(|h| {
                h.connection == connection
                    && h.channel.eq_ignore_ascii_case(channel)
                    && text.contains(&h.needle)
            })
            .map(|h| h.action.clone())
            .collect();
        let mut output = Vec::new();
        let mut budget = EVENT_STEPS;
        for action in &actions {
            let cost = match action {
                LocalAction::Run(name) => self.routines.get(name).map_or(1, Vec::len),
                _ => 1,
            };
            if cost > budget {
                break;
            }
            budget -= cost;
            match action {
                LocalAction::Run(name) => {
                    if let Ok(results) = self.run_routine(name) {
                        output.extend(results);
                    }
                }
                _ => {
                    if let Ok(result) = self.run_action(action)
                        && !result.is_empty()
                    {
                        output.push(result);
                    }
                }
            }
        }
        output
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

/// A self-contained Studio debugger. It never has access to the application's
/// automation state, a connection, incoming chat, or the command dispatcher.
pub struct ScriptDebug {
    engine: Automation,
    steps: Vec<(usize, String, LocalAction)>,
    next: usize,
    pub trace: Vec<String>,
}

impl ScriptDebug {
    pub fn compile(source: &str) -> Result<Self, String> {
        if source.len() > 8192 {
            return Err("Script exceeds 8192 bytes".into());
        }
        let mut steps = Vec::new();
        for (index, line) in source.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            if steps.len() >= 64 {
                return Err("Use at most 64 script steps".into());
            }
            let command = line.strip_prefix('/').unwrap_or(line);
            let action = local_action(command, false)
                .map_err(|error| format!("Line {}: {error}", index + 1))?;
            steps.push((index + 1, line.to_owned(), action));
        }
        Ok(Self {
            engine: Automation::default(),
            steps,
            next: 0,
            trace: Vec::new(),
        })
    }

    pub fn step(&mut self) -> bool {
        let Some((line, source, action)) = self.steps.get(self.next) else {
            return false;
        };
        self.next += 1;
        match self.engine.run_action(action) {
            Ok(result) => self.trace.push(if result.is_empty() {
                format!("{line}: {source} → skipped")
            } else {
                format!("{line}: {source} → {result}")
            }),
            Err(error) => {
                self.trace
                    .push(format!("{line}: {source} → error: {error}"));
                self.next = self.steps.len();
            }
        }
        true
    }

    pub fn run(&mut self) {
        while self.step() {}
    }

    pub fn finished(&self) -> bool {
        self.next >= self.steps.len()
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

/// Display a generic notification without exposing message or identity data.
#[cfg(target_os = "linux")]
pub fn notify_desktop() {
    use std::process::{Command, Stdio};
    let _ = std::thread::Builder::new()
        .name("iarsee-notify".into())
        .spawn(|| {
            let sent = Command::new("notify-send")
                .args([
                    "--app-name=iarsee",
                    "--icon=iarsee",
                    "--",
                    "iarsee",
                    "New activity",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if !sent {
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
                        "iarsee",
                        "New activity",
                        "[]",
                        "{}",
                        "5000",
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        });
}

/// Display a generic notification without exposing message or identity data.
#[cfg(target_os = "macos")]
pub fn notify_desktop() {
    use std::process::{Command, Stdio};
    let _ = std::thread::Builder::new()
        .name("iarsee-notify".into())
        .spawn(|| {
            let _ = Command::new("/usr/bin/osascript")
                .args([
                    "-e",
                    "display notification \"New activity\" with title \"iarsee\"",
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
    fn studio_debugger_is_isolated_bounded_and_traced() {
        let mut debug = ScriptDebug::compile(
            "; example\n/set %n 2\ninc %n\nif %n >= 3 then echo value %n\ndec %n\nunset %n",
        )
        .unwrap();
        assert!(debug.step());
        assert_eq!(debug.trace[0], "2: /set %n 2 → %n = 2");
        debug.run();
        assert!(debug.finished());
        assert!(debug.trace[2].ends_with("value 3"));
        assert!(!debug.step());
        let mut fresh = ScriptDebug::compile("echo %n").unwrap();
        fresh.run();
        assert!(fresh.trace[0].ends_with("→ 0"));
        assert!(ScriptDebug::compile("echo harmless\n/msg #x nope").is_err());
        assert!(ScriptDebug::compile(&"inc %n\n".repeat(65)).is_err());
        assert!(ScriptDebug::compile(&"x".repeat(8193)).is_err());
        let mut overflow =
            ScriptDebug::compile("set %n 9223372036854775807\ninc %n\necho unreachable").unwrap();
        overflow.run();
        assert_eq!(overflow.trace.len(), 2);
        assert!(overflow.trace[1].contains("overflow"));
    }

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

    #[test]
    fn local_handlers_counters_and_routines_are_bounded_and_scoped() {
        let mut a = Automation::default();
        a.command("script", "set %seen 4", 1, "#lab").unwrap();
        a.command("script", "routine count inc %seen", 1, "#lab")
            .unwrap();
        assert_eq!(
            a.command("script", "run count", 1, "#lab").unwrap().0,
            "%seen = 5"
        );
        a.command("script", "on watch contains alert => inc %seen", 1, "#lab")
            .unwrap();
        a.command(
            "script",
            "on note contains alert => notice Local warning",
            1,
            "#lab",
        )
        .unwrap();
        assert!(a.channel_message(2, "#lab", "alert").is_empty());
        assert!(a.channel_message(1, "#other", "alert").is_empty());
        assert!(a.channel_message(1, "#lab", "ordinary").is_empty());
        assert_eq!(
            a.channel_message(1, "#LAB", "ALERT /quit"),
            vec!["%seen = 6", "Local warning"]
        );
        assert!(
            a.command("script", "routine bad send /quit", 1, "#lab")
                .is_err()
        );
        a.cancel_channel(1, "#LAB");
        assert!(a.channel_message(1, "#lab", "alert").is_empty());
    }

    #[test]
    fn routines_run_bounded_steps_conditions_and_safe_expansion() {
        let mut a = Automation::default();
        a.command(
            "script",
            "routine tally inc %n; if %n >= 3 then notice Seen %n times (%% done)",
            1,
            "#x",
        )
        .unwrap();
        a.command("script", "on count contains ping => run tally", 1, "#x")
            .unwrap();
        assert_eq!(a.channel_message(1, "#x", "ping"), vec!["%n = 1"]);
        assert_eq!(a.channel_message(1, "#x", "ping"), vec!["%n = 2"]);
        assert_eq!(
            a.channel_message(1, "#x", "ping /quit"),
            vec!["%n = 3", "Seen 3 times (% done)"]
        );
        assert_eq!(
            a.command("script", "run tally", 1, "#x").unwrap().0,
            "%n = 4 · Seen 4 times (% done)"
        );
        assert!(
            a.command("script", "routine bad run tally", 1, "#x")
                .is_err()
        );
        assert!(
            a.command("script", "routine bad if %n > 0 then run tally", 1, "#x")
                .is_err()
        );
        assert!(
            a.command(
                "script",
                "routine bad if %n > 0 then if %n > 0 then inc %n",
                1,
                "#x"
            )
            .is_err()
        );
        assert!(
            a.command(
                "script",
                &format!("routine bad {}", ["inc %n"; 9].join("; ")),
                1,
                "#x"
            )
            .is_err()
        );
        assert!(
            a.command("script", "routine tally inc %n; send /quit", 1, "#x")
                .is_err()
        );
        assert_eq!(
            a.command("script", "run tally", 1, "#x").unwrap().0,
            "%n = 5 · Seen 5 times (% done)"
        );
        assert!(
            a.command("script", "on bad contains ping => run missing", 1, "#x")
                .is_err()
        );
    }

    #[test]
    fn handler_event_work_is_bounded_and_counter_overflow_is_checked() {
        let mut a = Automation::default();
        a.command(
            "script",
            &format!("routine many {}", ["inc %n"; 8].join("; ")),
            1,
            "#x",
        )
        .unwrap();
        for i in 0..10 {
            a.command(
                "script",
                &format!("on h{i} contains ping => run many"),
                1,
                "#x",
            )
            .unwrap();
        }
        assert_eq!(a.channel_message(1, "#x", "ping").len(), 64);
        assert_eq!(a.command("script", "get %n", 1, "#x").unwrap().0, "%n = 64");
        a.command("script", "set %n 9223372036854775807", 1, "#x")
            .unwrap();
        assert!(a.command("script", "inc %n", 1, "#x").is_err());
        assert_eq!(
            a.command("script", "get %n", 1, "#x").unwrap().0,
            "%n = 9223372036854775807"
        );
    }
}
