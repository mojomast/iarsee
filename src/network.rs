use std::{collections::VecDeque, io, sync::Arc, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    sync::mpsc,
    time::{self, Instant},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, crypto::ring, pki_types::ServerName},
};

use crate::model::{NetCmd, NetEvent, Server, Wire};

const IRC_BODY: usize = 510; // The IRC limit includes the two-byte CRLF.
const IRC_TAGS: usize = 8191; // Includes the leading '@' and trailing space.
const MAX_LINE: usize = IRC_TAGS + IRC_BODY;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const SEND_INTERVAL: Duration = Duration::from_millis(750);
const EVENT_LIMIT: usize = 256;
const OPTIONAL_CAPABILITIES: &[&str] = &[
    "message-tags",
    "server-time",
    "multi-prefix",
    "batch",
    "znc.in/server-time-iso",
];

pub fn parse(line: &str) -> Option<Wire> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    parse_bytes(line.as_bytes())
}

fn valid_frame(line: &[u8]) -> bool {
    if line.is_empty()
        || line.len() > MAX_LINE
        || line.iter().any(|&b| matches!(b, 0 | b'\r' | b'\n'))
    {
        return false;
    }
    if line[0] != b'@' {
        return line.len() <= IRC_BODY;
    }
    line.iter()
        .position(|b| *b == b' ')
        .is_some_and(|separator| {
            (2..IRC_TAGS).contains(&separator) && line.len() - separator - 1 <= IRC_BODY
        })
}

fn parse_bytes(mut line: &[u8]) -> Option<Wire> {
    if !valid_frame(line) {
        return None;
    }
    let mut wire = Wire::default();
    if let Some(tagged) = line.strip_prefix(b"@") {
        let separator = tagged.iter().position(|b| *b == b' ')?;
        for tag in tagged[..separator].split(|b| *b == b';') {
            let Ok(tag) = std::str::from_utf8(tag) else {
                continue;
            };
            let (key, value) = tag.split_once('=').unwrap_or((tag, ""));
            if !key.is_empty() {
                wire.tags.insert(key.to_owned(), unescape_tag(value));
            }
        }
        line = &tagged[separator + 1..];
        while let Some(rest) = line.strip_prefix(b" ") {
            line = rest;
        }
    }
    let body = String::from_utf8_lossy(line);
    let mut line = body.as_ref();
    if let Some(prefixed) = line.strip_prefix(':') {
        let (prefix, rest) = prefixed.split_once(' ')?;
        if prefix.is_empty() {
            return None;
        }
        wire.prefix = prefix.to_owned();
        line = rest.trim_start_matches(' ');
    }
    let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
    if !(command.len() == 3 && command.bytes().all(|b| b.is_ascii_digit())
        || !command.is_empty() && command.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return None;
    }
    wire.command = command.to_ascii_uppercase();
    line = rest.trim_start_matches(' ');
    while !line.is_empty() {
        if wire.params.len() == 15 {
            return None;
        }
        if let Some(trailing) = line.strip_prefix(':') {
            wire.params.push(trailing.to_owned());
            break;
        }
        let (param, rest) = line.split_once(' ').unwrap_or((line, ""));
        wire.params.push(param.to_owned());
        line = rest.trim_start_matches(' ');
    }
    Some(wire)
}

#[cfg(test)]
// Keep the loopback fixtures beside the parser tests in this module.
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    use tokio::net::{
        TcpListener,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    };

    #[test]
    fn parses_tags_prefix_and_trailing_parameter() {
        let wire =
            parse(r"@time=12;key=old;key=a\sb\:c\\d\r\n\q\;flag :bob!u@host privmsg #irc : hello ")
                .unwrap();
        assert_eq!(wire.tags["time"], "12");
        assert_eq!(wire.tags["key"], "a b;c\\d\r\nq");
        assert_eq!(wire.tags["flag"], "");
        assert_eq!(wire.prefix, "bob!u@host");
        assert_eq!(wire.command, "PRIVMSG");
        assert_eq!(wire.params, ["#irc", " hello "]);
        assert_eq!(parse("NOTICE nick :\r\n").unwrap().params, ["nick", ""]);
        let wire = parse_bytes(b"@bad=\xff;good=valid :n NOTICE a :hi \xff").unwrap();
        assert_eq!(wire.tags.len(), 1);
        assert_eq!(wire.params[1], "hi \u{fffd}");
    }

    #[test]
    fn enforces_byte_and_parameter_limits() {
        let body = format!("NOTICE n :{}", "a".repeat(IRC_BODY - 10));
        assert!(parse(&body).is_some());
        assert!(parse(&format!("{body}é")).is_none());
        let tags = "a".repeat(IRC_TAGS - 2);
        assert!(parse(&format!("@{tags} {body}")).is_some());
        assert!(parse(&format!("@{tags}x {body}")).is_none());
        assert!(parse(&format!("MODE{}", " a".repeat(15))).is_some());
        assert!(parse(&format!("MODE{}", " a".repeat(16))).is_none());
        assert!(parse_user_line("PRIVMSG #irc :injected\r\nJOIN #other").is_none());
        assert!(parse(":foo").is_none());
        assert!(parse("NO1").is_none());
    }

    #[tokio::test]
    async fn sasl_plain_uses_400_byte_chunks_and_filters_secrets() {
        let password = "a".repeat(297);
        let sasl = Sasl::new("u", &password).unwrap();
        assert_eq!(sasl.chunks.len(), 1);
        assert_eq!(sasl.chunks[0].len(), 400);
        let (mut client, server) = tokio::io::duplex(1024);
        sasl.authenticate(&mut client).await.unwrap();
        let mut reader = BufReader::new(server);
        assert_line(&mut reader, &format!("AUTHENTICATE {}", sasl.chunks[0])).await;
        assert_line(&mut reader, "AUTHENTICATE +").await;
        assert!(!user_message(
            &parse(&format!("NOTICE n :{password}")).unwrap(),
            Some(&sasl)
        ));
        assert!(!user_message(
            &parse("903 n :Authentication succeeded").unwrap(),
            Some(&sasl)
        ));
        assert!(!user_message(
            &parse("421 n AUTHENTICATE :Unknown command").unwrap(),
            Some(&sasl)
        ));
    }

    async fn assert_line<R: AsyncRead + Unpin>(reader: &mut BufReader<R>, expected: &str) {
        let mut line = String::new();
        time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
            .await
            .expect("timed out waiting for client line")
            .unwrap();
        assert_eq!(line, format!("{expected}\r\n"));
    }

    async fn event(events: &mut mpsc::Receiver<NetEvent>) -> NetEvent {
        time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("timed out waiting for an event")
            .expect("network task ended")
    }

    async fn accept_legacy(listener: &TcpListener) -> (BufReader<OwnedReadHalf>, OwnedWriteHalf) {
        let (socket, _) = time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let (read, mut write) = socket.into_split();
        let mut read = BufReader::new(read);
        assert_line(&mut read, "CAP LS 302").await;
        assert_line(&mut read, "NICK iarsee").await;
        assert_line(&mut read, "USER iarsee 0 * :iarsee IRC").await;
        write
            .write_all(b":srv 421 iarsee CAP :Unknown command\r\n:srv 001 iarsee :Welcome\r\n")
            .await
            .unwrap();
        (read, write)
    }

    #[tokio::test]
    async fn registers_negotiates_and_autojoin_with_a_mock_server() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let server = Server {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            nick: "iarsee".into(),
            channels: vec!["#irc".into()],
            ..Server::default()
        };
        let (cmd, commands) = mpsc::channel(8);
        let (events, mut incoming) = mpsc::channel(8);
        let client = tokio::spawn(run(server, commands, events));

        let (socket, _) = time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let (read, mut write) = socket.into_split();
        let mut read = BufReader::new(read);
        assert_line(&mut read, "CAP LS 302").await;
        assert_line(&mut read, "NICK iarsee").await;
        assert_line(&mut read, "USER iarsee 0 * :iarsee IRC").await;
        write
            .write_all(b":srv CAP * LS * :message-tags echo-message\r\nPING :pre-registration\r\n")
            .await
            .unwrap();
        assert_line(&mut read, "PONG :pre-registration").await;
        write
            .write_all(b":srv CAP * LS :server-time multi-prefix sasl=PLAIN\r\n")
            .await
            .unwrap();
        assert_line(&mut read, "CAP REQ :message-tags server-time multi-prefix").await;
        write.write_all(b":srv CAP * ACK :message-tags server-time multi-prefix\r\n:srv 433 * iarsee :In use\r\n").await.unwrap();
        assert_line(&mut read, "CAP END").await;
        assert_line(&mut read, "NICK iarsee1").await;
        write
            .write_all(b":srv 001 iarsee1 :Welcome\r\n")
            .await
            .unwrap();
        assert_line(&mut read, "JOIN #irc").await;

        write.write_all(&vec![b'x'; MAX_LINE + 20]).await.unwrap();
        write
            .write_all(
                b"\r\n@tag=x\\sy :bob!u@h PRIVMSG #irc :hello\r\n:srv PONG srv :unsolicited\r\n",
            )
            .await
            .unwrap();
        assert!(matches!(event(&mut incoming).await, NetEvent::Status(_)));
        assert!(matches!(event(&mut incoming).await, NetEvent::Online(nick) if nick == "iarsee1"));
        let NetEvent::Message(wire) = event(&mut incoming).await else {
            panic!("expected a chat event");
        };
        assert_eq!(wire.tags["tag"], "x y");
        assert_eq!(wire.params[1], "hello");
        cmd.send(NetCmd::Send("NOTICE #irc :one".into()))
            .await
            .unwrap();
        cmd.send(NetCmd::Send("NOTICE #irc :two".into()))
            .await
            .unwrap();
        assert_line(&mut read, "NOTICE #irc :one").await;
        let first = Instant::now();
        write
            .write_all(b"PING :while-throttling\r\n")
            .await
            .unwrap();
        assert_line(&mut read, "PONG :while-throttling").await;
        assert_line(&mut read, "NOTICE #irc :two").await;
        assert!(first.elapsed() >= SEND_INTERVAL - Duration::from_millis(100));
        cmd.send(NetCmd::Quit).await.unwrap();
        assert_line(&mut read, "QUIT :Client disconnect").await;
        assert!(matches!(event(&mut incoming).await, NetEvent::Offline));
        client.await.unwrap();
    }

    #[tokio::test]
    async fn reconnects_after_eof_but_stops_on_raw_quit() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let server = Server {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            nick: "iarsee".into(),
            ..Server::default()
        };
        let (cmd, commands) = mpsc::channel(8);
        let (events, mut incoming) = mpsc::channel(8);
        let client = tokio::spawn(run(server, commands, events));
        for attempt in 0..2 {
            let (mut read, write) = accept_legacy(&listener).await;
            assert!(matches!(event(&mut incoming).await, NetEvent::Status(_)));
            assert!(
                matches!(event(&mut incoming).await, NetEvent::Online(nick) if nick == "iarsee")
            );
            if attempt == 0 {
                drop(write);
                assert!(matches!(event(&mut incoming).await, NetEvent::Offline));
                assert!(matches!(event(&mut incoming).await, NetEvent::Status(_)));
            } else {
                cmd.send(NetCmd::Send("qUiT :back tomorrow".into()))
                    .await
                    .unwrap();
                assert_line(&mut read, "qUiT :back tomorrow").await;
                assert!(matches!(event(&mut incoming).await, NetEvent::Offline));
            }
        }
        time::timeout(Duration::from_secs(5), client)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn bouncer_restore_skips_duplicate_joins_and_replay_cannot_forget_them() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let server = Server {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            nick: "iarsee".into(),
            channels: vec!["#restore".into()],
            ..Server::default()
        };
        let (cmd, commands) = mpsc::channel(8);
        let (events, mut incoming) = mpsc::channel(16);
        let client = tokio::spawn(run(server, commands, events));
        let (socket, _) = time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let (read, mut write) = socket.into_split();
        let mut read = BufReader::new(read);
        assert_line(&mut read, "CAP LS 302").await;
        assert_line(&mut read, "NICK iarsee").await;
        assert_line(&mut read, "USER iarsee 0 * :iarsee IRC").await;
        write
            .write_all(b":srv CAP * LS :batch znc.in/server-time-iso\r\n")
            .await
            .unwrap();
        assert_line(&mut read, "CAP REQ :batch znc.in/server-time-iso").await;
        write
            .write_all(
                b":srv CAP * ACK :batch znc.in/server-time-iso\r\n\
                  :srv 001 iarsee :welcome\r\n\
                  :iarsee!u@h JOIN #restore\r\n\
                  :srv BATCH +replay chathistory #restore\r\n\
                  @batch=replay :op!u@h KICK #restore iarsee :old\r\n\
                  @batch=replay :friend!u@h PRIVMSG #restore :old chat\r\n\
                  :srv BATCH -replay\r\n",
            )
            .await
            .unwrap();
        assert_line(&mut read, "CAP END").await;
        assert!(matches!(event(&mut incoming).await, NetEvent::Status(_)));
        assert!(matches!(event(&mut incoming).await, NetEvent::Online(_)));
        for expected in ["JOIN", "BATCH", "PRIVMSG", "BATCH"] {
            assert!(matches!(event(&mut incoming).await, NetEvent::Message(wire)
                if wire.command == expected));
        }
        assert!(
            time::timeout(SEND_INTERVAL * 2, read.fill_buf())
                .await
                .is_err()
        );
        drop(write);
        let (mut read, _write) = accept_legacy(&listener).await;
        assert_line(&mut read, "JOIN #restore").await;
        cmd.send(NetCmd::Quit).await.unwrap();
        assert_line(&mut read, "QUIT :Client disconnect").await;
        client.await.unwrap();
    }

    #[tokio::test]
    async fn raw_quit_cancels_a_pending_reconnect() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let server = Server {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            nick: "iarsee".into(),
            ..Server::default()
        };
        let (cmd, commands) = mpsc::channel(8);
        let (events, mut incoming) = mpsc::channel(8);
        let client = tokio::spawn(run(server, commands, events));
        let (_, write) = accept_legacy(&listener).await;
        assert!(matches!(event(&mut incoming).await, NetEvent::Status(_)));
        assert!(matches!(event(&mut incoming).await, NetEvent::Online(_)));
        drop(write);
        assert!(matches!(event(&mut incoming).await, NetEvent::Offline));
        cmd.send(NetCmd::Send("QUIT :stop retrying".into()))
            .await
            .unwrap();
        time::timeout(Duration::from_secs(5), client)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn capability_updates_after_welcome_and_after_reconnect() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let server = Server {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            nick: "iarsee".into(),
            ..Server::default()
        };
        let (cmd, commands) = mpsc::channel(8);
        let (events, mut incoming) = mpsc::channel(16);
        let client = tokio::spawn(run(server, commands, events));
        for attempt in 0..2 {
            let (mut read, mut write) = accept_legacy(&listener).await;
            assert!(matches!(event(&mut incoming).await, NetEvent::Status(_)));
            assert!(matches!(event(&mut incoming).await, NetEvent::Online(_)));
            write
                .write_all(b":srv CAP iarsee NEW :message-tags=one unknown\r\n")
                .await
                .unwrap();
            assert_line(&mut read, "CAP REQ :message-tags").await;
            write.write_all(b":srv CAP iarsee NEW :message-tags=two\r\n:srv CAP iarsee ACK :message-tags\r\n:srv CAP iarsee NEW :message-tags=three\r\nPING :barrier\r\n").await.unwrap();
            assert_line(&mut read, "PONG :barrier").await;
            write
                .write_all(
                    b":srv CAP iarsee DEL :message-tags\r\n:srv CAP iarsee NEW :message-tags\r\n",
                )
                .await
                .unwrap();
            assert_line(&mut read, "CAP REQ :message-tags").await;
            write
                .write_all(
                    b":srv CAP iarsee NAK :message-tags\r\n:srv CAP iarsee NEW :message-tags\r\n",
                )
                .await
                .unwrap();
            assert_line(&mut read, "CAP REQ :message-tags").await;
            if attempt == 0 {
                drop(write);
                assert!(matches!(event(&mut incoming).await, NetEvent::Offline));
                assert!(matches!(event(&mut incoming).await, NetEvent::Status(_)));
            } else {
                cmd.send(NetCmd::Quit).await.unwrap();
                assert_line(&mut read, "QUIT :Client disconnect").await;
            }
        }
        client.await.unwrap();
    }

    #[test]
    fn reconnect_resets_server_case_mapping() {
        let mut rejoin = Rejoin {
            mapping: CaseMapping::Ascii,
            ..Rejoin::default()
        };
        rejoin.start_connection();
        assert!(rejoin.mapping.same("nick[", "nick{"));
    }

    #[tokio::test]
    async fn sasl_reappearing_reauthenticates_without_a_second_cap_end() {
        let sasl = Sasl::new("user", "secret").unwrap();
        let server = Server::default();
        let mut registration = Registration {
            cap: Cap::Done,
            ..Registration::default()
        };
        let (mut client, server_io) = tokio::io::duplex(1024);
        let mut read = BufReader::new(server_io);
        for line in [
            ":srv CAP nick NEW :sasl=EXTERNAL",
            ":srv CAP nick NEW :sasl=PLAIN",
        ] {
            registration
                .handle(
                    &parse(line).unwrap(),
                    &server,
                    Some(&sasl),
                    &mut client,
                    true,
                )
                .await
                .unwrap();
        }
        assert_line(&mut read, "CAP REQ :sasl").await;
        registration
            .handle(
                &parse(":srv CAP nick ACK :sasl").unwrap(),
                &server,
                Some(&sasl),
                &mut client,
                true,
            )
            .await
            .unwrap();
        assert_line(&mut read, "AUTHENTICATE PLAIN").await;
        registration
            .handle(
                &parse("AUTHENTICATE +").unwrap(),
                &server,
                Some(&sasl),
                &mut client,
                true,
            )
            .await
            .unwrap();
        assert_line(&mut read, &format!("AUTHENTICATE {}", sasl.chunks[0])).await;
        registration
            .handle(
                &parse(":srv 903 nick :Success").unwrap(),
                &server,
                Some(&sasl),
                &mut client,
                true,
            )
            .await
            .unwrap();
        assert!(matches!(registration.cap, Cap::Done));
        assert!(
            time::timeout(Duration::from_millis(50), read.fill_buf())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn rejoins_confirmed_channels_without_keys_and_skips_departures() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let server = Server {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            nick: "iarsee".into(),
            channels: vec!["#stay".into(), "#leave".into(), "#kick".into()],
            ..Server::default()
        };
        let (cmd, commands) = mpsc::channel(8);
        let (events, mut incoming) = mpsc::channel(16);
        let client = tokio::spawn(run(server, commands, events));
        let (mut read, mut write) = accept_legacy(&listener).await;
        assert!(matches!(event(&mut incoming).await, NetEvent::Status(_)));
        assert!(matches!(event(&mut incoming).await, NetEvent::Online(_)));
        assert_line(&mut read, "JOIN #stay").await;
        assert_line(&mut read, "JOIN #leave").await;
        assert_line(&mut read, "JOIN #kick").await;
        write
            .write_all(
                b":srv 005 iarsee CASEMAPPING=rfc1459 :supported\r\n:iarsee!u@h NICK :iarsee[\r\n",
            )
            .await
            .unwrap();
        let join = "JOIN #Private,#Other,#Denied secret,otherkey,denied";
        cmd.send(NetCmd::Send(join.into())).await.unwrap();
        assert_line(&mut read, join).await;
        write.write_all(b":iarsee{!u@h JOIN :#Private\r\n:iarsee[!u@h JOIN #Other\r\n:srv 475 iarsee[ #Denied :Bad key\r\n:op!u@h KICK #Other Someone :bye\r\n:op!u@h KICK #KICK IARSEE{ :bye\r\n").await.unwrap();
        cmd.send(NetCmd::Send("PART #LEAVE".into())).await.unwrap();
        assert_line(&mut read, "PART #LEAVE").await;
        drop(write); // No PART acknowledgement.
        loop {
            match event(&mut incoming).await {
                NetEvent::Message(_) => {}
                NetEvent::Offline => break,
                _ => panic!("expected channel events followed by disconnect"),
            }
        }

        let (mut read, _write) = accept_legacy(&listener).await;
        assert_line(&mut read, "JOIN #stay").await;
        assert_line(&mut read, "JOIN #Private").await;
        assert_line(&mut read, "JOIN #Other").await;
        assert!(
            time::timeout(SEND_INTERVAL * 2, read.fill_buf())
                .await
                .is_err(),
            "unexpected extra JOIN after reconnect"
        );
        cmd.send(NetCmd::Quit).await.unwrap();
        assert_line(&mut read, "QUIT :Client disconnect").await;
        time::timeout(Duration::from_secs(5), client)
            .await
            .unwrap()
            .unwrap();
    }
    #[tokio::test]
    async fn tls_connector_rejects_plaintext_peer() {
        let connector = tls_connector().expect("initialize TLS");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let peer = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.write_all(b"NOT_TLS\r\n").await;
        });
        let server = Server {
            host: "127.0.0.1".into(),
            port,
            tls: true,
            ..Server::default()
        };
        assert!(matches!(
            connect(&server, Some(&connector)).await,
            Err("TLS handshake failed")
        ));
        peer.await.unwrap();
    }
}

fn unescape_tag(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            result.push(ch);
            continue;
        }
        match chars.next() {
            Some(':') => result.push(';'),
            Some('s') => result.push(' '),
            Some('r') => result.push('\r'),
            Some('n') => result.push('\n'),
            Some(ch) => result.push(ch),
            None => break,
        }
    }
    result
}

#[derive(Default)]
struct Framer {
    line: Vec<u8>,
    discarding: bool,
}

impl Framer {
    // Partial frames stay in self when the select branch is cancelled.
    async fn read<R: AsyncRead + Unpin>(
        &mut self,
        input: &mut BufReader<R>,
    ) -> io::Result<Option<Wire>> {
        loop {
            let available = input.fill_buf().await?;
            if available.is_empty() {
                return Ok(None);
            }
            let newline = available.iter().position(|b| *b == b'\n');
            let count = newline.unwrap_or(available.len());
            if !self.discarding && self.line.len() + count <= MAX_LINE + 1 {
                self.line.extend_from_slice(&available[..count]);
            } else {
                self.line.clear();
                self.discarding = true;
            }
            input.consume(count + usize::from(newline.is_some()));
            if newline.is_some() {
                let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
                let wire = (!self.discarding).then(|| parse_bytes(line)).flatten();
                self.line.clear();
                self.discarding = false;
                if wire.is_some() {
                    return Ok(wire);
                }
            }
            // Yield even on a continuous stream of rejected input.
            tokio::task::consume_budget().await;
        }
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}
type Connection = Box<dyn Stream>;
type Failure = &'static str;

fn tls_connector() -> Result<TlsConnector, Failure> {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(deprecated)] // Select ring regardless of other dependencies' crypto providers.
    let provider = ring::default_provider();
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|_| "TLS setup failed")?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

async fn connect(server: &Server, tls: Option<&TlsConnector>) -> Result<Connection, Failure> {
    let stream = TcpStream::connect((server.host.as_str(), server.port))
        .await
        .map_err(|_| "TCP connection failed")?;
    let _ = stream.set_nodelay(true);
    if let Some(tls) = tls {
        let name =
            ServerName::try_from(server.host.clone()).map_err(|_| "Invalid TLS host name")?;
        let stream = tls
            .connect(name, stream)
            .await
            .map_err(|_| "TLS handshake failed")?;
        return Ok(Box::new(stream));
    }
    Ok(Box::new(stream))
}

async fn send(writer: &mut (impl AsyncWrite + Unpin), line: &str) -> Result<(), Failure> {
    let frame = format!("{line}\r\n");
    time::timeout(WRITE_TIMEOUT, async {
        writer.write_all(frame.as_bytes()).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| "Write timed out")?
    .map_err(|_| "Connection write failed")
}

fn atom(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(':')
        && !value.bytes().any(|b| b.is_ascii_control() || b == b' ')
}

struct Sasl {
    chunks: Vec<String>,
    password: String,
}

impl Sasl {
    fn new(user: &str, password: &str) -> Option<Self> {
        if user.is_empty() || password.is_empty() || user.contains('\0') || password.contains('\0')
        {
            return None;
        }
        let encoded = STANDARD.encode(format!("\0{user}\0{password}"));
        let chunks = encoded
            .as_bytes()
            .chunks(400)
            .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
            .collect();
        Some(Self {
            chunks,
            password: password.to_owned(),
        })
    }

    fn exposed(&self, value: &str) -> bool {
        value.contains(&self.password) || self.chunks.iter().any(|chunk| value.contains(chunk))
    }

    async fn authenticate(&self, writer: &mut (impl AsyncWrite + Unpin)) -> Result<(), Failure> {
        for chunk in &self.chunks {
            send(writer, &format!("AUTHENTICATE {chunk}")).await?;
        }
        if self.chunks.last().is_some_and(|chunk| chunk.len() == 400) {
            send(writer, "AUTHENTICATE +").await?;
        }
        Ok(())
    }
}

#[derive(Default)]
enum Cap {
    #[default]
    Listing,
    Requesting,
    Authenticating,
    AwaitingSasl,
    Done,
}

#[derive(Default)]
struct Registration {
    cap: Cap,
    offered: Vec<&'static str>,
    enabled: Vec<&'static str>,
    pending: Vec<&'static str>,
    plain: bool,
    fallback: u8,
}

impl Registration {
    async fn end_cap(&mut self, writer: &mut (impl AsyncWrite + Unpin)) -> Result<(), Failure> {
        send(writer, "CAP END").await?;
        self.cap = Cap::Done;
        Ok(())
    }

    async fn handle(
        &mut self,
        wire: &Wire,
        server: &Server,
        sasl: Option<&Sasl>,
        writer: &mut (impl AsyncWrite + Unpin),
        online: bool,
    ) -> Result<(), Failure> {
        let params = &wire.params;
        match wire.command.as_str() {
            "CAP" if params.len() >= 3 => {
                let caps = params.last().map_or("", String::as_str);
                match (params[1].as_str(), &self.cap) {
                    ("LS", Cap::Listing) => {
                        for token in caps.split_ascii_whitespace() {
                            let (name, value) = token.split_once('=').unwrap_or((token, ""));
                            if name == "sasl" {
                                self.plain = !token.contains('=')
                                    || value
                                        .split(',')
                                        .any(|mechanism| mechanism.eq_ignore_ascii_case("PLAIN"));
                            }
                            for &supported in OPTIONAL_CAPABILITIES {
                                if name == supported && !self.offered.contains(&supported) {
                                    self.offered.push(supported);
                                }
                            }
                        }
                        if params.len() == 4 && params[2] == "*" {
                            return Ok(());
                        }
                        if sasl.is_some() {
                            if !self.plain {
                                return Err("Server does not offer SASL PLAIN");
                            }
                            self.offered.push("sasl");
                        }
                        if self.offered.is_empty() {
                            return self.end_cap(writer).await;
                        }
                        send(writer, &format!("CAP REQ :{}", self.offered.join(" "))).await?;
                        self.pending.clone_from(&self.offered);
                        self.cap = Cap::Requesting;
                    }
                    ("NEW", _) => {
                        let mut request = Vec::new();
                        for token in caps.split_ascii_whitespace() {
                            let (name, value) = token.split_once('=').unwrap_or((token, ""));
                            if name == "sasl" {
                                self.plain = !token.contains('=')
                                    || value.split(',').any(|m| m.eq_ignore_ascii_case("PLAIN"));
                            }
                            for supported in OPTIONAL_CAPABILITIES.iter().copied().chain(["sasl"]) {
                                if name == supported
                                    && (supported != "sasl" || sasl.is_some() && self.plain)
                                    && !self.enabled.contains(&supported)
                                    && !self.pending.contains(&supported)
                                    && !request.contains(&supported)
                                {
                                    request.push(supported);
                                }
                            }
                        }
                        if !request.is_empty() && matches!(self.cap, Cap::Done) {
                            send(writer, &format!("CAP REQ :{}", request.join(" "))).await?;
                            self.pending.extend(request);
                        }
                    }
                    ("DEL", _) => {
                        for token in caps.split_ascii_whitespace() {
                            self.enabled.retain(|cap| *cap != token);
                            self.offered.retain(|cap| *cap != token);
                            self.pending.retain(|cap| *cap != token);
                            if token == "sasl" {
                                self.plain = false;
                                if matches!(self.cap, Cap::Authenticating | Cap::AwaitingSasl) {
                                    return Err("SASL became unavailable");
                                }
                                if !online && sasl.is_some() {
                                    return Err("Server does not offer SASL PLAIN");
                                }
                            }
                        }
                    }
                    ("ACK", Cap::Requesting) if sasl.is_some() => {
                        for token in caps.split_ascii_whitespace() {
                            if let Some(cap) = self.pending.iter().find(|cap| **cap == token) {
                                self.enabled.push(*cap);
                            }
                        }
                        self.pending.clear();
                        if !caps.split_ascii_whitespace().any(|cap| cap == "sasl") {
                            return Err("Server did not enable SASL");
                        }
                        send(writer, "AUTHENTICATE PLAIN").await?;
                        self.cap = Cap::Authenticating;
                    }
                    ("NAK", Cap::Requesting) if sasl.is_some() => {
                        return Err("Server rejected requested SASL capabilities");
                    }
                    ("ACK", Cap::Requesting) => {
                        for token in caps.split_ascii_whitespace() {
                            if let Some(cap) = self.pending.iter().find(|cap| **cap == token) {
                                self.enabled.push(*cap);
                            }
                        }
                        self.pending.clear();
                        self.end_cap(writer).await?;
                    }
                    ("NAK", Cap::Requesting) => {
                        self.pending.clear();
                        self.end_cap(writer).await?;
                    }
                    ("ACK", Cap::Done) => {
                        let mut authenticate = false;
                        for token in caps.split_ascii_whitespace() {
                            if let Some(name) = token.strip_prefix('-') {
                                self.enabled.retain(|cap| *cap != name);
                            } else if let Some(cap) = self.pending.iter().find(|cap| **cap == token)
                            {
                                if !self.enabled.contains(cap) {
                                    self.enabled.push(*cap);
                                }
                                authenticate |= *cap == "sasl" && sasl.is_some();
                            }
                            self.pending.retain(|cap| *cap != token);
                        }
                        if authenticate {
                            send(writer, "AUTHENTICATE PLAIN").await?;
                            self.cap = Cap::Authenticating;
                        }
                    }
                    ("NAK", Cap::Done) => {
                        for token in caps.split_ascii_whitespace() {
                            self.pending.retain(|cap| *cap != token);
                        }
                    }
                    _ => {}
                }
            }
            "AUTHENTICATE" if matches!(self.cap, Cap::Authenticating) => {
                if params.first().is_none_or(|challenge| challenge != "+") {
                    return Err("Unexpected SASL PLAIN challenge");
                }
                if let Some(sasl) = sasl {
                    sasl.authenticate(writer).await?;
                    self.cap = Cap::AwaitingSasl;
                }
            }
            "903" | "907" if matches!(self.cap, Cap::Authenticating | Cap::AwaitingSasl) => {
                if online {
                    self.cap = Cap::Done;
                } else {
                    self.end_cap(writer).await?;
                }
            }
            "902" | "904" | "905" | "906" if sasl.is_some() => {
                return Err("SASL authentication failed");
            }
            "421"
                if params
                    .get(1)
                    .is_some_and(|command| command.eq_ignore_ascii_case("CAP")) =>
            {
                if sasl.is_some() {
                    return Err("Server does not support IRCv3 capability negotiation");
                }
                self.cap = Cap::Done;
            }
            "431" | "432" | "433" | "436" | "437" => {
                self.fallback += 1;
                if self.fallback > 9 {
                    return Err("Could not find an available nickname");
                }
                let stem: String = server
                    .nick
                    .chars()
                    .take(8)
                    .filter(|ch| ch.is_ascii_alphanumeric() || "-[]\\`_^{|}".contains(*ch))
                    .collect();
                let stem = if stem.starts_with(|ch: char| ch.is_ascii_digit() || ch == '-')
                    || stem.is_empty()
                {
                    "iarsee"
                } else {
                    &stem
                };
                send(writer, &format!("NICK {stem}{}", self.fallback)).await?;
            }
            "451" | "462" | "463" | "464" | "465" => return Err("Server refused registration"),
            _ => {}
        }
        Ok(())
    }
}

fn user_message(wire: &Wire, sasl: Option<&Sasl>) -> bool {
    let relevant = match wire.command.as_str() {
        "PRIVMSG" | "NOTICE" | "TAGMSG" | "JOIN" | "PART" | "QUIT" | "KICK" | "NICK" | "MODE"
        | "TOPIC" | "INVITE" | "WALLOPS" | "FAIL" | "WARN" | "NOTE" | "BATCH" => true,
        command => command.parse::<u16>().is_ok_and(|numeric| {
            matches!(numeric, 5 | 221 | 251..=255 | 263 | 265 | 266 | 276 | 301..=307
                | 311..=324 | 329..=333 | 335 | 338 | 341 | 346..=349 | 352..=354 | 366..=369
                | 372 | 375 | 376 | 378 | 379 | 396 | 400..=463 | 465..=599 | 671 | 696)
        }),
    };
    relevant
        && !(matches!(wire.command.as_str(), "421" | "461")
            && wire.params.get(1).is_some_and(|param| {
                ["AUTHENTICATE", "CAP", "PASS", "OPER"]
                    .iter()
                    .any(|command| param.eq_ignore_ascii_case(command))
            }))
        && sasl.is_none_or(|sasl| {
            !sasl.exposed(&wire.prefix)
                && !wire.params.iter().any(|param| sasl.exposed(param))
                && !wire
                    .tags
                    .iter()
                    .any(|(name, value)| sasl.exposed(name) || sasl.exposed(value))
        })
}

fn parse_user_line(line: &str) -> Option<Wire> {
    if line.starts_with('@') && line.find(' ').is_none_or(|index| index >= 4096) {
        return None;
    }
    parse_bytes(line.as_bytes()).filter(|wire| wire.prefix.is_empty())
}

#[derive(Clone, Copy, Default)]
enum CaseMapping {
    Ascii,
    Strict,
    #[default]
    Rfc1459,
}

impl CaseMapping {
    fn same(self, left: &str, right: &str) -> bool {
        let fold = |byte: u8| match (self, byte) {
            (Self::Strict | Self::Rfc1459, b'[') => b'{',
            (Self::Strict | Self::Rfc1459, b']') => b'}',
            (Self::Strict | Self::Rfc1459, b'\\') => b'|',
            (Self::Rfc1459, b'^') => b'~',
            _ => byte.to_ascii_lowercase(),
        };
        left.bytes().map(fold).eq(right.bytes().map(fold))
    }
}

fn channel_name(channel: &str) -> bool {
    atom(channel) && !channel.contains(',') && channel.len() <= IRC_BODY - 5
}

fn is_departure(wire: &Wire) -> bool {
    wire.command == "PART"
        || (wire.command == "JOIN" && wire.params.first().is_some_and(|param| param == "0"))
}

#[derive(Default)]
struct Rejoin {
    mapping: CaseMapping,
    wanted: VecDeque<String>,
    autojoin: VecDeque<String>,
    manual: Vec<String>,
}

impl Rejoin {
    fn start_connection(&mut self) {
        self.mapping = CaseMapping::default();
        self.autojoin.clone_from(&self.wanted);
        self.manual.clear();
    }

    fn forget(&mut self, channel: &str) {
        let mapping = self.mapping;
        self.wanted.retain(|name| !mapping.same(name, channel));
        self.autojoin.retain(|name| !mapping.same(name, channel));
        self.manual.retain(|name| !mapping.same(name, channel));
    }

    fn user_command(&mut self, wire: &Wire) {
        let Some(channels) = wire.params.first() else {
            return;
        };
        match wire.command.as_str() {
            "JOIN" if channels == "0" => {
                self.wanted.clear();
                self.autojoin.clear();
                self.manual.clear();
            }
            "JOIN" => {
                for channel in channels.split(',').filter(|channel| channel_name(channel)) {
                    let mapping = self.mapping;
                    self.autojoin.retain(|name| !mapping.same(name, channel));
                    if !self.manual.iter().any(|name| mapping.same(name, channel)) {
                        // Only channel names survive parsing; the second JOIN parameter contains keys.
                        self.manual.push(channel.to_owned());
                    }
                }
            }
            "PART" => {
                for channel in channels.split(',') {
                    // A socket can close before the server echoes our PART.
                    self.forget(channel);
                }
            }
            _ => {}
        }
    }

    fn received(&mut self, wire: &Wire, nick: &mut String) {
        let Some(first) = wire.params.first() else {
            return;
        };
        let sender = wire.prefix.split(['!', '@']).next().unwrap_or("");
        let own = self.mapping.same(sender, nick);
        match wire.command.as_str() {
            "005" => {
                for token in &wire.params[1..] {
                    if let Some(mapping) = token.strip_prefix("CASEMAPPING=") {
                        self.mapping = match mapping {
                            "ascii" => CaseMapping::Ascii,
                            "strict-rfc1459" | "rfc1459-strict" => CaseMapping::Strict,
                            "rfc1459" => CaseMapping::Rfc1459,
                            _ => self.mapping,
                        };
                    } else if token == "-CASEMAPPING" {
                        self.mapping = CaseMapping::default();
                    }
                }
            }
            "JOIN" if own && channel_name(first) => {
                // A bouncer may restore JOINs before our paced autojoin.
                let mapping = self.mapping;
                self.autojoin.retain(|name| !mapping.same(name, first));
                if let Some(index) = self
                    .manual
                    .iter()
                    .position(|name| self.mapping.same(name, first))
                {
                    self.manual.remove(index);
                    if !self
                        .wanted
                        .iter()
                        .any(|name| self.mapping.same(name, first))
                    {
                        self.wanted.push_back(first.clone());
                    }
                }
            }
            "PART" if own => {
                for channel in first.split(',') {
                    self.forget(channel);
                }
            }
            "KICK" => {
                if let Some(targets) = wire.params.get(1) {
                    if first.contains(',') {
                        for (channel, target) in first.split(',').zip(targets.split(',')) {
                            if self.mapping.same(target, nick) {
                                self.forget(channel);
                            }
                        }
                    } else if targets
                        .split(',')
                        .any(|target| self.mapping.same(target, nick))
                    {
                        self.forget(first);
                    }
                }
            }
            "NICK" if own && atom(first) => nick.clone_from(first),
            "403" | "405" | "437" | "471" | "473" | "474" | "475" | "476" | "477" | "489" => {
                if let Some(channel) = wire.params.get(1) {
                    let mapping = self.mapping;
                    self.manual.retain(|name| !mapping.same(name, channel));
                }
            }
            _ => {}
        }
    }
}

struct SessionIo<'a> {
    server: &'a Server,
    sasl: Option<&'a Sasl>,
    commands: &'a mut mpsc::Receiver<NetCmd>,
    events: &'a mpsc::Sender<NetEvent>,
    rejoin: &'a mut Rejoin,
    pending: VecDeque<NetEvent>,
    online_since: Option<Instant>,
}

impl SessionIo<'_> {
    fn queue(&mut self, event: NetEvent) -> Result<(), Failure> {
        if self.pending.len() >= EVENT_LIMIT {
            return Err("IRC event queue is full");
        }
        self.pending.push_back(event);
        Ok(())
    }

    // An error reconnects; normal completion means the caller requested shutdown.
    async fn communicate(&mut self, stream: Connection) -> Result<(), Failure> {
        let (reader, mut writer) = tokio::io::split(stream);
        let mut input = BufReader::new(reader);
        let mut framer = Framer::default();
        let mut registration = Registration::default();
        self.rejoin.start_connection();
        let mut nick = String::new();
        let mut outgoing: Option<String> = None;

        send(&mut writer, "CAP LS 302").await?;
        send(&mut writer, &format!("NICK {}", self.server.nick)).await?;
        send(&mut writer, "USER iarsee 0 * :iarsee IRC").await?;

        let now = Instant::now();
        let registration_deadline = now + Duration::from_secs(30);
        let mut idle_deadline = now + Duration::from_secs(120);
        let mut ping_deadline = None;
        let mut next_send = now;
        loop {
            tokio::select! {
                _ = self.events.closed() => return Ok(()),
                cmd = self.commands.recv(), if outgoing.is_none() => {
                    match cmd {
                        Some(NetCmd::Send(line)) => {
                            if let Some(wire) = parse_user_line(&line) {
                                if wire.command == "QUIT" {
                                    let _ = send(&mut writer, &line).await;
                                    return Ok(());
                                }
                                if self.online_since.is_some() {
                                    self.rejoin.user_command(&wire);
                                    outgoing = Some(line);
                                } else if is_departure(&wire) {
                                    self.rejoin.user_command(&wire);
                                }
                            }
                        }
                        Some(NetCmd::Quit) | None => {
                            let _ = send(&mut writer, "QUIT :Client disconnect").await;
                            return Ok(());
                        }
                    }
                }
                permit = self.events.reserve(), if !self.pending.is_empty() => {
                    let Ok(permit) = permit else { return Ok(()); };
                    if let Some(event) = self.pending.pop_front() {
                        permit.send(event);
                    }
                }
                // Let the UI drain a large LIST without losing the connection.
                result = framer.read(&mut input), if self.pending.len() < EVENT_LIMIT => {
                    let wire = result.map_err(|_| "Connection read failed")?.ok_or("Server closed the connection")?;
                    idle_deadline = Instant::now() + Duration::from_secs(120);
                    if wire.tags.contains_key("batch") {
                        // Batch replay can never drive registration, keepalive,
                        // or channel rejoin state.
                        if self.online_since.is_some()
                            && matches!(wire.command.as_str(), "BATCH" | "PRIVMSG" | "NOTICE")
                            && user_message(&wire, self.sasl)
                        {
                            self.queue(NetEvent::Message(wire))?;
                        }
                        continue;
                    }
                    match wire.command.as_str() {
                        "PING" => {
                            if let Some(param) = wire.params.first() {
                                // The optional second PING parameter is a routing destination;
                                // the connection's server receives the original token.
                                let pong = format!("PONG :{param}");
                                if pong.len() <= IRC_BODY {
                                    send(&mut writer, &pong).await?;
                                } else if atom(param) && param.len() == IRC_BODY - 5 {
                                    send(&mut writer, &format!("PONG {param}")).await?;
                                }
                            }
                        }
                        "PONG" if wire.params.last().is_some_and(|param| param == "iarsee-keepalive") => {
                            ping_deadline = None;
                        }
                        "ERROR" => return Err("Server closed the IRC session"),
                        "001" if self.online_since.is_none() => {
                            if self.sasl.is_some() && !matches!(registration.cap, Cap::Done) {
                                return Err("Server completed registration before SASL");
                            }
                            let welcome_nick = wire.params.first().filter(|nick| atom(nick))
                                .ok_or("Invalid IRC welcome message")?;
                            // The client already knows its requested nickname.
                            if welcome_nick != &self.server.nick && self.sasl.is_some_and(|sasl| sasl.exposed(welcome_nick)) {
                                return Err("Invalid IRC welcome nickname");
                            }
                            nick.clone_from(welcome_nick);
                            registration.cap = Cap::Done;
                            self.online_since = Some(Instant::now());
                            // Leave a brief window for a bouncer to restore its channels.
                            next_send = Instant::now() + SEND_INTERVAL;
                            self.queue(NetEvent::Online(nick.clone()))?;
                        }
                        _ if self.online_since.is_none() => {
                            registration.handle(&wire, self.server, self.sasl, &mut writer, false).await?;
                        }
                        _ => {
                            if matches!(wire.command.as_str(), "CAP" | "AUTHENTICATE" | "902" | "903" | "904" | "905" | "906" | "907") {
                                registration.handle(&wire, self.server, self.sasl, &mut writer, true).await?;
                            }
                            self.rejoin.received(&wire, &mut nick);
                            if user_message(&wire, self.sasl) {
                                self.queue(NetEvent::Message(wire))?;
                            }
                        }
                    }
                }
                _ = time::sleep_until(registration_deadline), if self.online_since.is_none() => {
                    return Err("IRC registration timed out");
                }
                _ = time::sleep_until(ping_deadline.unwrap_or(idle_deadline)), if self.online_since.is_some() => {
                    if ping_deadline.is_some() {
                        return Err("IRC keepalive timed out");
                    }
                    send(&mut writer, "PING :iarsee-keepalive").await?;
                    ping_deadline = Some(Instant::now() + Duration::from_secs(45));
                }
                _ = time::sleep_until(next_send), if self.online_since.is_some() && (outgoing.is_some() || !self.rejoin.autojoin.is_empty()) => {
                    if let Some(line) = outgoing.take() {
                        send(&mut writer, &line).await?;
                    } else if let Some(channel) = self.rejoin.autojoin.pop_front() {
                        send(&mut writer, &format!("JOIN {channel}")).await?;
                    }
                    next_send = Instant::now() + SEND_INTERVAL;
                }
            }
        }
    }
}

async fn quit(commands: &mut mpsc::Receiver<NetCmd>, rejoin: &mut Rejoin) {
    while let Some(NetCmd::Send(line)) = commands.recv().await {
        if let Some(wire) = parse_user_line(&line) {
            if wire.command == "QUIT" {
                return;
            }
            // A departure queued just before the socket failed still cancels rejoin.
            if is_departure(&wire) {
                rejoin.user_command(&wire);
            }
        }
    }
}

async fn deliver(
    events: &mpsc::Sender<NetEvent>,
    commands: &mut mpsc::Receiver<NetCmd>,
    rejoin: &mut Rejoin,
    event: NetEvent,
) -> bool {
    tokio::select! {
        biased;
        result = events.send(event) => result.is_ok(),
        _ = quit(commands, rejoin) => false,
    }
}

pub async fn run(
    server: Server,
    mut commands: mpsc::Receiver<NetCmd>,
    events: mpsc::Sender<NetEvent>,
) {
    let mut rejoin = Rejoin {
        wanted: server
            .channels
            .iter()
            .filter(|channel| channel_name(channel))
            .cloned()
            .collect(),
        ..Rejoin::default()
    };
    let sasl = server
        .sasl
        .as_ref()
        .and_then(|(user, password)| Sasl::new(user, password));
    let configuration = if !atom(&server.nick)
        || server.nick.len() > IRC_BODY - 5
        || server.host.is_empty()
        || server.port == 0
    {
        Err("Invalid IRC connection settings")
    } else if server.sasl.is_some() && !server.tls {
        Err("SASL PLAIN requires TLS")
    } else if server.sasl.is_some() && sasl.is_none() {
        Err("Invalid SASL credentials")
    } else if server.tls {
        tls_connector().map(Some)
    } else {
        Ok(None)
    };
    let tls = match configuration {
        Ok(tls) => tls,
        Err(reason) => {
            if deliver(
                &events,
                &mut commands,
                &mut rejoin,
                NetEvent::Status(reason.into()),
            )
            .await
            {
                let _ = deliver(&events, &mut commands, &mut rejoin, NetEvent::Offline).await;
            }
            return;
        }
    };

    let mut backoff = Duration::from_secs(1);
    loop {
        if !deliver(
            &events,
            &mut commands,
            &mut rejoin,
            NetEvent::Status("Connecting to IRC…".into()),
        )
        .await
        {
            return;
        }
        let connected = tokio::select! {
            biased;
            _ = events.closed() => return,
            _ = quit(&mut commands, &mut rejoin) => {
                let _ = time::timeout(Duration::from_secs(1), events.send(NetEvent::Offline)).await;
                return;
            }
            result = time::timeout(Duration::from_secs(15), connect(&server, tls.as_ref())) => {
                result.unwrap_or(Err("Connection timed out"))
            }
        };

        let failure = match connected {
            Ok(stream) => {
                let mut session = SessionIo {
                    server: &server,
                    sasl: sasl.as_ref(),
                    commands: &mut commands,
                    events: &events,
                    rejoin: &mut rejoin,
                    pending: VecDeque::new(),
                    online_since: None,
                };
                let result = session.communicate(stream).await;
                if session
                    .online_since
                    .is_some_and(|since| since.elapsed() >= Duration::from_secs(60))
                {
                    backoff = Duration::from_secs(1);
                }
                let Err(reason) = result else {
                    let _ =
                        time::timeout(Duration::from_secs(1), events.send(NetEvent::Offline)).await;
                    return;
                };
                for event in session.pending {
                    if !deliver(&events, &mut commands, &mut rejoin, event).await {
                        let _ =
                            time::timeout(Duration::from_secs(1), events.send(NetEvent::Offline))
                                .await;
                        return;
                    }
                }
                reason
            }
            Err(reason) => reason,
        };
        if !deliver(&events, &mut commands, &mut rejoin, NetEvent::Offline).await
            || !deliver(
                &events,
                &mut commands,
                &mut rejoin,
                NetEvent::Status(format!("{failure}; reconnecting in {}s", backoff.as_secs())),
            )
            .await
        {
            return;
        }
        tokio::select! {
            biased;
            _ = events.closed() => return,
            _ = quit(&mut commands, &mut rejoin) => return,
            _ = time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}
