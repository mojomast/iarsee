use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Default)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub nick: String,
    pub channels: Vec<String>,
    pub sasl: Option<(String, String)>,
}

#[derive(Clone, Debug, Default)]
pub struct Wire {
    pub tags: HashMap<String, String>,
    pub prefix: String,
    pub command: String,
    pub params: Vec<String>,
}

pub enum NetEvent {
    Status(String),
    Online(String),
    Offline,
    Message(Wire),
}
pub enum NetCmd {
    Send(String),
    Quit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Chat,
    Action,
    Notice,
    Event,
    Error,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Line {
    pub time: String, // local HH:MM
    pub nick: String,
    pub text: String,
    pub kind: Kind,
    pub highlight: bool,
}

#[derive(Default)]
pub struct Buffer {
    pub name: String, // "Status", "#channel", or nick
    pub topic: String,
    pub lines: Vec<Line>,
    pub users: Vec<String>, // including status prefixes
    pub unread: usize,
    pub mentions: usize,
}

#[derive(Default)]
pub struct Session {
    pub name: String,
    pub nick: String,
    pub online: bool,
    pub buffers: Vec<Buffer>, // first is always Status
    pub support: HashMap<String, String>,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Connect {
        host: String,
        port: u16,
        tls: bool,
        nick: String,
    },
    Disconnect,
    Send(String), // single IRC wire line, no CRLF
    Query(String),
    Local(String, String), // command without slash and rest
    Print(String),
}
