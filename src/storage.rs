use crate::model::{Kind, Line};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const QUEUE_CAPACITY: usize = 1024;
const SEARCH_LIMIT: i64 = 200;

#[derive(Default)]
pub(crate) struct SearchFilter {
    pub nick: Option<String>,
    pub mentions: bool,
    pub terms: Vec<String>,
}

impl SearchFilter {
    pub fn parse(raw: &str) -> Self {
        let mut filter = Self::default();
        for token in raw.split_whitespace() {
            if token.eq_ignore_ascii_case("is:mention") {
                filter.mentions = true;
            } else if let Some(nick) = token.strip_prefix("from:").filter(|n| !n.is_empty()) {
                filter.nick = Some(nick.to_owned());
            } else {
                filter.terms.push(token.to_lowercase());
            }
        }
        filter
    }

    pub fn matches(&self, line: &Line) -> bool {
        if self.mentions && !line.highlight
            || self
                .nick
                .as_ref()
                .is_some_and(|nick| !line.nick.eq_ignore_ascii_case(nick))
        {
            return false;
        }
        if self.terms.is_empty() {
            return true;
        }
        let text = line.text.to_lowercase();
        let author = line.nick.to_lowercase();
        self.terms
            .iter()
            .all(|word| text.contains(word) || author.contains(word))
    }
}

#[derive(Debug)]
pub enum Reply {
    Preference(String, String),
    Lines {
        network: String,
        buffer: String,
        query: Option<String>,
        lines: Vec<(i64, Line)>,
    },
    Error(String),
}

enum Request {
    Log(String, String, Line),
    Search(String, String, String),
    History(String, String, Option<i64>, usize),
    Save(String, String),
    Load(String, Option<String>),
}

pub struct Store {
    requests: Option<SyncSender<Request>>,
    replies: Receiver<Reply>,
    worker: Option<JoinHandle<()>>,
    dropped: AtomicUsize,
}

impl Store {
    pub fn open(path: PathBuf) -> Self {
        let (requests, incoming) = mpsc::sync_channel(QUEUE_CAPACITY);
        let (outgoing, replies) = mpsc::channel();
        let worker_replies = outgoing.clone();
        let worker = thread::Builder::new()
            .name("irc-storage".into())
            .spawn(move || run(&path, incoming, worker_replies));

        let (requests, worker) = match worker {
            Ok(worker) => (Some(requests), Some(worker)),
            Err(error) => {
                let _ = outgoing.send(Reply::Error(format!(
                    "Could not start storage worker: {error}"
                )));
                (None, None)
            }
        };

        Self {
            requests,
            replies,
            worker,
            dropped: AtomicUsize::new(0),
        }
    }

    pub fn log(&self, network: &str, buffer: &str, line: &Line) {
        self.enqueue(Request::Log(network.into(), buffer.into(), line.clone()));
    }

    pub fn search(&self, network: &str, buffer: &str, query: &str) {
        self.enqueue(Request::Search(network.into(), buffer.into(), query.into()));
    }

    pub fn history(&self, network: &str, buffer: &str, before: Option<i64>, limit: usize) {
        self.enqueue(Request::History(
            network.into(),
            buffer.into(),
            before,
            limit,
        ));
    }

    pub fn save(&self, key: &str, value: &str) {
        self.enqueue(Request::Save(key.into(), value.into()));
    }

    pub fn load(&self, key: &str) {
        self.enqueue(Request::Load(key.into(), None));
    }

    /// Return a value even on first launch, so a pending load can be
    /// distinguished from a missing setting without a second database query.
    pub fn load_or(&self, key: &str, default: &str) {
        self.enqueue(Request::Load(key.into(), Some(default.into())));
    }

    pub fn drain(&self) -> Vec<Reply> {
        let mut replies: Vec<_> = self.replies.try_iter().collect();
        let dropped = self.dropped.swap(0, Ordering::Relaxed);
        if dropped != 0 {
            replies.push(Reply::Error(format!(
                "Storage queue was full; dropped {dropped} request(s)"
            )));
        }
        replies
    }

    fn enqueue(&self, request: Request) {
        if let Some(requests) = &self.requests
            && let Err(TrySendError::Full(_)) = requests.try_send(request)
        {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // Closing the queue lets the worker finish all accepted requests before exiting.
        drop(self.requests.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(path: &Path, incoming: Receiver<Request>, outgoing: Sender<Reply>) {
    let connection = match open_database(path) {
        Ok(connection) => connection,
        Err(error) => {
            let _ = outgoing.send(Reply::Error(format!(
                "Could not open storage at {}: {error}",
                path.display()
            )));
            return;
        }
    };

    for request in incoming {
        let reply = match handle(&connection, request) {
            Ok(Some(reply)) => reply,
            Ok(None) => continue,
            Err(error) => Reply::Error(format!("Storage request failed: {error}")),
        };
        if outgoing.send(reply).is_err() {
            break;
        }
    }
}

fn open_database(path: &Path) -> Result<Connection, Box<dyn std::error::Error>> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        crate::platform::ensure_private_dir(parent)?;
    }
    let mut connection = Connection::open(path)?;
    let _ = crate::platform::harden_private_file(path);
    connection.busy_timeout(Duration::from_secs(2))?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;

    let schema = connection.transaction()?;
    schema.execute_batch(
        "CREATE TABLE IF NOT EXISTS lines (
            id INTEGER PRIMARY KEY,
            network TEXT NOT NULL,
            buffer TEXT NOT NULL,
            time TEXT NOT NULL,
            nick TEXT NOT NULL,
            text TEXT NOT NULL,
            kind INTEGER NOT NULL,
            highlight INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS lines_buffer ON lines(network, buffer, id);
        CREATE VIRTUAL TABLE IF NOT EXISTS line_search
            USING fts5(nick, text, content='lines', content_rowid='id');
        CREATE TRIGGER IF NOT EXISTS lines_search_insert AFTER INSERT ON lines BEGIN
            INSERT INTO line_search(rowid, nick, text) VALUES (new.id, new.nick, new.text);
        END;
        CREATE TABLE IF NOT EXISTS preferences (
            key TEXT PRIMARY KEY NOT NULL,
            value TEXT NOT NULL
        );",
    )?;
    schema.commit()?;
    Ok(connection)
}

fn handle(connection: &Connection, request: Request) -> rusqlite::Result<Option<Reply>> {
    match request {
        Request::Log(network, buffer, line) => {
            connection
                .prepare_cached(
                    "INSERT INTO lines(network, buffer, time, nick, text, kind, highlight)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )?
                .execute(params![
                    network,
                    buffer,
                    line.time,
                    line.nick,
                    line.text,
                    encode_kind(line.kind),
                    line.highlight
                ])?;
            Ok(None)
        }
        Request::Search(network, buffer, query) => {
            let lines = search_lines(connection, &network, &buffer, &query)?;
            Ok(Some(Reply::Lines {
                network,
                buffer,
                query: Some(query),
                lines,
            }))
        }
        Request::History(network, buffer, before, limit) => {
            let lines = history_lines(connection, &network, &buffer, before, limit)?;
            Ok(Some(Reply::Lines {
                network,
                buffer,
                query: None,
                lines,
            }))
        }
        Request::Save(key, value) => {
            connection
                .prepare_cached(
                    "INSERT INTO preferences(key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                )?
                .execute(params![key, value])?;
            Ok(None)
        }
        Request::Load(key, default) => {
            let value = connection
                .prepare_cached("SELECT value FROM preferences WHERE key = ?1")?
                .query_row([&key], |row| row.get(0))
                .optional()?;
            Ok(value.or(default).map(|value| Reply::Preference(key, value)))
        }
    }
}

fn search_lines(
    connection: &Connection,
    network: &str,
    buffer: &str,
    query: &str,
) -> rusqlite::Result<Vec<(i64, Line)>> {
    // Quote user text so FTS operators and punctuation are not parsed as query syntax.
    let filter = SearchFilter::parse(query);
    let expression = filter
        .terms
        .iter()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ");
    if expression.is_empty() && !filter.mentions && filter.nick.is_none() {
        return Ok(Vec::new());
    }
    // A filter-only query does not need a full-text match.
    let sql = if expression.is_empty() {
        "SELECT id, time, nick, text, kind, highlight FROM lines
         WHERE network = ?2 AND buffer = ?3 AND (?5 IS NULL OR nick = ?5 COLLATE NOCASE)
           AND (NOT ?6 OR highlight)
         ORDER BY id DESC LIMIT ?4"
    } else {
        "SELECT lines.id, lines.time, lines.nick, lines.text, lines.kind, lines.highlight
         FROM line_search JOIN lines ON lines.id = line_search.rowid
         WHERE line_search MATCH ?1 AND network = ?2 AND buffer = ?3
           AND (?5 IS NULL OR lines.nick = ?5 COLLATE NOCASE) AND (NOT ?6 OR lines.highlight)
         ORDER BY lines.id DESC LIMIT ?4"
    };
    let mut statement = connection.prepare_cached(sql)?;
    let mut lines = statement
        .query_map(
            params![
                expression,
                network,
                buffer,
                SEARCH_LIMIT,
                filter.nick,
                filter.mentions
            ],
            read_line,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    lines.reverse();
    Ok(lines)
}

fn history_lines(
    connection: &Connection,
    network: &str,
    buffer: &str,
    before: Option<i64>,
    limit: usize,
) -> rusqlite::Result<Vec<(i64, Line)>> {
    let mut statement = connection.prepare_cached(
        "SELECT id, time, nick, text, kind, highlight FROM lines
         WHERE network = ?1 AND buffer = ?2 AND id <= ?3
         ORDER BY id DESC LIMIT ?4",
    )?;
    // Using an inclusive bound here gives the first page and backfill the same index range scan.
    let last = match before {
        Some(i64::MIN) => return Ok(Vec::new()),
        Some(id) => id - 1,
        None => i64::MAX,
    };
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let mut lines = statement
        .query_map(params![network, buffer, last, limit], read_line)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    lines.reverse();
    Ok(lines)
}

fn read_line(row: &Row<'_>) -> rusqlite::Result<(i64, Line)> {
    let kind = match row.get::<_, i64>(4)? {
        0 => Kind::Chat,
        1 => Kind::Action,
        2 => Kind::Notice,
        3 => Kind::Event,
        4 => Kind::Error,
        value => return Err(rusqlite::Error::IntegralValueOutOfRange(4, value)),
    };
    Ok((
        row.get(0)?,
        Line {
            time: row.get(1)?,
            nick: row.get(2)?,
            text: row.get(3)?,
            kind,
            highlight: row.get(5)?,
        },
    ))
}

fn encode_kind(kind: Kind) -> i64 {
    match kind {
        Kind::Chat => 0,
        Kind::Action => 1,
        Kind::Notice => 2,
        Kind::Event => 3,
        Kind::Error => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path =
                std::env::temp_dir().join(format!("iarsee-irc-{}-{nanos}", std::process::id()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn reply(store: &Store) -> Reply {
        store.replies.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    fn lines(store: &Store, expected_query: Option<&str>) -> Vec<(i64, Line)> {
        let Reply::Lines {
            network,
            buffer,
            query,
            lines,
        } = reply(store)
        else {
            panic!("expected a lines reply");
        };
        assert_eq!(network, "net");
        assert_eq!(buffer, "#chat");
        assert_eq!(query.as_deref(), expected_query);
        lines
    }

    #[test]
    fn history_and_search_are_scoped_and_chronological() {
        let directory = TestDirectory::new();
        let store = Store::open(directory.0.join("nested").join("chat.sqlite"));
        let mut line = Line {
            time: "12:34".into(),
            nick: "Möira".into(),
            text: "First lighthouse sighting".into(),
            kind: Kind::Action,
            highlight: true,
        };
        store.log("net", "#chat", &line);
        store.log("other", "#chat", &line);
        store.log("net", "#other", &line);
        line.text = "Second lighthouse sighting".into();
        store.log("net", "#chat", &line);
        line.text = "Latest message".into();
        store.log("net", "#chat", &line);

        store.history("net", "#chat", None, 2);
        let page = lines(&store, None);
        assert_eq!(page.len(), 2);
        assert_eq!(page[0].1.text, "Second lighthouse sighting");
        assert_eq!(page[1].1.text, "Latest message");

        store.history("net", "#chat", Some(page[0].0), 2);
        let older = lines(&store, None);
        assert_eq!(older.len(), 1);
        assert!(older[0].0 < page[0].0);
        assert_eq!(older[0].1.text, "First lighthouse sighting");
        assert_eq!(older[0].1.time, "12:34");
        assert_eq!(older[0].1.nick, "Möira");
        assert_eq!(older[0].1.kind, Kind::Action);
        assert!(older[0].1.highlight);

        let query = "\"lighthouse\" moira";
        store.search("net", "#chat", query);
        let matches = lines(&store, Some(query));
        assert_eq!(
            matches.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            [older[0].0, page[0].0]
        );

        store.search("net", "#chat", "  ");
        assert!(lines(&store, Some("  ")).is_empty());
        for (query, count) in [
            ("from:Möira is:mention lighthouse", 2),
            ("from:Möira", 3),
            ("is:mention", 3),
            ("from:someone", 0),
            ("from:Möira latest", 1),
        ] {
            store.search("net", "#chat", query);
            assert_eq!(lines(&store, Some(query)).len(), count);
        }
        store.history("net", "#chat", None, 0);
        assert!(lines(&store, None).is_empty());
    }

    #[test]
    fn shutdown_persists_queued_writes_in_wal_mode() {
        let directory = TestDirectory::new();
        let path = directory.0.join("chat.sqlite");
        let store = Store::open(path.clone());
        store.save("theme", "blue");
        store.save("theme", "amber");
        store.log(
            "net",
            "#chat",
            &Line {
                text: "saved".into(),
                ..Line::default()
            },
        );
        drop(store);

        let connection = Connection::open(&path).unwrap();
        let mode: String = connection
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        drop(connection);

        let store = Store::open(path);
        store.load("missing");
        store.load("theme");
        assert!(
            matches!(reply(&store), Reply::Preference(key, value) if key == "theme" && value == "amber")
        );
        store.search("net", "#chat", "saved");
        assert_eq!(lines(&store, Some("saved"))[0].1.text, "saved");
    }

    #[test]
    fn open_failure_is_reported_as_a_reply() {
        let directory = TestDirectory::new();
        let store = Store::open(directory.0.clone());
        assert!(
            matches!(reply(&store), Reply::Error(message) if message.contains("Could not open storage"))
        );
    }

    #[test]
    fn full_queue_reports_dropped_requests_without_blocking() {
        let (requests, incoming) = mpsc::sync_channel(1);
        let (_outgoing, replies) = mpsc::channel();
        let store = Store {
            requests: Some(requests),
            replies,
            worker: None,
            dropped: AtomicUsize::new(0),
        };
        store.load("accepted");
        store.load("dropped");
        assert!(matches!(incoming.try_recv(), Ok(Request::Load(key, None)) if key == "accepted"));
        assert!(
            matches!(store.drain().as_slice(), [Reply::Error(message)] if message.contains("dropped 1 request"))
        );
        assert!(store.drain().is_empty());
    }
}
