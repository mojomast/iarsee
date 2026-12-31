use super::*;
use std::time::{Duration, Instant};

fn offline_workspace() -> (Workspace, tokio::runtime::Runtime) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let ws = Workspace {
        links: vec![Link {
            session: demo::session(),
            tx: None,
            rx: mpsc::channel(1).1,
            endpoint: "iarsee Lab".into(),
            tls: false,
        }],
        active: (0, 1),
        other: None,
        hidden: HashSet::new(),
        members: true,
        compact: true,
        appearance: Appearance::default(),
        theme: Theme::default(),
        aliases: HashMap::new(),
        alert: String::new(),
        results: None,
        logging: false,
        plugins: plugins::Host::new(),
        store: Store::open(":memory:".into()),
        runtime: runtime.handle().clone(),
        revision: 0,
    };
    (ws, runtime)
}

fn attach_local_link(ws: &mut Workspace) -> (mpsc::Sender<NetEvent>, mpsc::Receiver<NetCmd>) {
    let (events, rx) = mpsc::channel(16);
    let (tx, commands) = mpsc::channel(16);
    let n = ws.links.len();
    ws.links.push(Link {
        session: Session::new("Local test", "Guest"),
        tx: Some(tx),
        rx,
        endpoint: "local.test:6697".into(),
        tls: true,
    });
    ws.select((n, 0));
    (events, commands)
}

fn inject(events: &mpsc::Sender<NetEvent>, raw: &str) {
    assert!(
        events
            .try_send(NetEvent::Message(network::parse(raw).unwrap()))
            .is_ok()
    );
}

#[test]
fn alias_routes_query_before_echoing_its_message() {
    let (mut ws, _runtime) = offline_workspace();
    let origin = ws.active;
    let original_lines = ws.buffer(origin).lines.len();
    ws.submit("/nick Rook").unwrap();
    ws.submit("/alias /GREET query $1 From $me in $chan: $2-")
        .unwrap();
    ws.submit("/Greet Avery welcome aboard").unwrap();

    let query = ws.buffer(ws.active);
    assert_eq!(query.name, "Avery");
    let [line] = query.lines.as_slice() else {
        panic!("expected one echoed message in the new query");
    };
    assert_eq!(line.nick, "Rook");
    assert_eq!(line.text, "From Rook in #lounge: welcome aboard");
    assert_eq!(line.kind, Kind::Chat);
    assert_eq!((query.unread, query.mentions), (0, 0));
    assert_eq!(ws.buffer(origin).lines.len(), original_lines);

    ws.submit("/unalias GREET").unwrap();
    assert!(ws.submit("/greet Avery another message").is_err());
    assert_eq!(ws.buffer(ws.active).lines.len(), 1);
}

#[test]
fn demo_echoes_chat_actions_and_notices_in_search_order() {
    let (mut ws, _runtime) = offline_workspace();
    ws.submit("/j #test-demo").unwrap();
    assert_eq!(ws.buffer(ws.active).name, "#test-demo");
    ws.submit("Lighthouse sighting").unwrap();
    ws.submit("/me points at the lighthouse").unwrap();
    ws.submit("/notice #test-demo Lighthouse ahead").unwrap();
    ws.submit("/search LIGHTHOUSE").unwrap();

    let (title, found) = ws.results.as_ref().unwrap();
    assert_eq!(title, "#test-demo · LIGHTHOUSE");
    assert_eq!(
        found
            .iter()
            .map(|line| (line.kind, line.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (Kind::Chat, "Lighthouse sighting"),
            (Kind::Action, "points at the lighthouse"),
            (Kind::Notice, "Lighthouse ahead"),
        ]
    );
    assert!(found.iter().all(|line| !line.highlight));
}

#[test]
fn split_switch_and_close_keep_hidden_buffers_out_of_navigation() {
    let (mut ws, _runtime) = offline_workspace();
    let first = ws.active;
    ws.submit("/split").unwrap();
    let second = ws.other.unwrap();
    let name = ws.buffer(second).name.clone();

    ws.submit("/next").unwrap();
    assert_eq!((ws.active, ws.other), (second, Some(first)));
    ws.submit("/close").unwrap();
    assert_eq!((ws.active, ws.other), (first, None));
    assert!(!ws.keys().contains(&second));
    ws.submit("/next").unwrap();
    assert_ne!(ws.active, second);
    ws.submit("/prev").unwrap();
    assert_eq!(ws.active, first);

    ws.submit(&format!("/join {name}")).unwrap();
    assert_eq!(ws.active, second);
    assert!(ws.keys().contains(&second));
}

#[test]
fn injected_events_route_join_state_mentions_and_disconnect() {
    let (mut ws, _runtime) = offline_workspace();
    let (events, mut commands) = attach_local_link(&mut ws);
    assert!(ws.submit("/join #dock").is_err());
    assert!(commands.try_recv().is_err());

    assert!(events.try_send(NetEvent::Online("Rook".into())).is_ok());
    assert!(ws.tick());
    ws.submit("/join #dock").unwrap();
    assert!(matches!(commands.try_recv(), Ok(NetCmd::Send(raw)) if raw == "JOIN #dock"));
    assert_eq!(ws.active, (1, 0));

    inject(&events, ":rook!u@host JOIN #dock");
    inject(&events, ":server 353 Rook = #dock :@Avery Rook");
    inject(&events, ":server 366 Rook #dock :End of names");
    inject(&events, ":server 332 Rook #dock :Harbor reports");
    assert!(ws.tick());
    let dock = ws.active;
    assert_eq!(ws.buffer(dock).name, "#dock");
    assert_eq!(ws.buffer(dock).users, ["@Avery", "Rook"]);
    assert_eq!(ws.buffer(dock).topic, "Harbor reports");

    ws.submit("/close").unwrap();
    inject(&events, ":Avery!u@host PRIVMSG #DOCK :Rook, waves ahead");
    assert!(ws.tick());
    assert_eq!(ws.active, (1, 0));
    assert!(ws.keys().contains(&dock));
    let channel = ws.buffer(dock);
    assert!(channel.lines.last().unwrap().highlight);
    assert_eq!((channel.unread, channel.mentions), (1, 1));
    ws.submit("/next").unwrap();
    assert_eq!(ws.active, dock);
    assert_eq!((ws.buffer(dock).unread, ws.buffer(dock).mentions), (0, 0));

    ws.submit("/disconnect").unwrap();
    assert!(matches!(commands.try_recv(), Ok(NetCmd::Quit)));
    assert!(!ws.links[dock.0].running());
    assert!(!ws.links[dock.0].session.online);
    assert!(events.try_send(NetEvent::Offline).is_ok());
    assert!(ws.tick());
    assert!(ws.buffer(dock).users.is_empty());
    assert_eq!(
        ws.buffer((dock.0, 0)).lines.last().unwrap().text,
        "Disconnected"
    );
}

#[test]
fn appearance_restores_switches_and_preserves_new_defaults() {
    let (mut ws, _runtime) = offline_workspace();
    let preset: Appearance = serde_json::from_str(r#"{"pixel_chat":false,"glow":false}"#).unwrap();
    assert!(preset.pixel_ui && preset.motion && !preset.pixel_chat && !preset.glow);
    ws.set_appearance(preset);
    ws.appearance = Appearance::default();
    ws.store.load("appearance");
    let deadline = Instant::now() + Duration::from_secs(2);
    while ws.appearance != preset && Instant::now() < deadline {
        ws.tick();
        std::thread::yield_now();
    }
    assert_eq!(ws.appearance, preset);
}

#[test]
fn pulse_is_scoped_to_fresh_channel_chat_and_cannot_send() {
    let (mut ws, _runtime) = offline_workspace();
    let (events, mut sent) = attach_local_link(&mut ws);
    assert!(ws.app_scope().is_none());
    assert!(events.try_send(NetEvent::Online("Rook".into())).is_ok());
    inject(&events, ":Rook!u@host JOIN #dock");
    inject(&events, ":Avery!u@host PRIVMSG #dock :before the grant");
    ws.tick();
    let scope = ws.app_scope().unwrap();
    let wait = |ws: &mut Workspace, ready: fn(&plugins::Entry) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            ws.tick();
            if let Some(entry) = ws
                .plugins
                .entries()
                .into_iter()
                .find(|e| e.id == "pulse" && ready(e))
            {
                return entry;
            }
            assert!(Instant::now() < deadline, "Plugin timed out: {}", ws.alert);
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    wait(&mut ws, |_| true);
    assert!(ws.plugins.queue("enable pulse").is_err());
    assert!(ws.plugins.start_app("pulse", None).is_err());
    ws.plugins.start_app("pulse", Some(scope.clone())).unwrap();
    for raw in [
        ":Avery!u@host PRIVMSG #other :unrelated",
        ":Avery!u@host PRIVMSG Rook :private",
        ":Avery!u@host NOTICE #dock :notice",
        "@batch=history :Avery!u@host PRIVMSG #dock :replay",
        ":Avery!u@host PRIVMSG #dock :\x01ACTION waves\x01",
        ":Avery!u@host PRIVMSG #dock :Rook, hello!",
    ] {
        inject(&events, raw);
    }
    ws.tick();
    ws.submit("Hello back!").unwrap();
    assert!(matches!(sent.try_recv(),Ok(NetCmd::Send(line)) if line=="PRIVMSG #dock :Hello back!"));
    assert!(ws.plugins.action("pulse", "Unknown").is_err());
    ws.plugins.action("pulse", "Share").unwrap();
    let view = wait(&mut ws, |e| e.draft.is_some());
    let draft = view.draft.unwrap();
    assert_eq!(draft, "Channel pulse: 002 messages, 001 highlights.");
    assert_eq!(view.panel[1], "Messages: 002");
    assert_eq!(view.panel[2], "Highlights: 001");
    assert!(sent.try_recv().is_err());
    assert!(ws.plugins.check_draft("pulse", &draft, &scope).is_ok());
    ws.select((0, 1));
    assert!(
        ws.plugins
            .check_draft("pulse", &draft, &ws.app_scope().unwrap())
            .is_err()
    );
    inject(&events, ":Rook!u@host PART #dock :bye");
    ws.tick();
    assert!(ws.plugins.check_draft("pulse", &draft, &scope).is_err());
    assert!(ws.plugins.invoke("pulse", "").is_err());
}

#[test]
fn channel_history_returns_logged_incoming_and_outgoing_messages() {
    let (mut ws, _runtime) = offline_workspace();
    let (events, _commands) = attach_local_link(&mut ws);
    ws.toggle_logging();
    assert!(events.try_send(NetEvent::Online("Rook".into())).is_ok());
    inject(&events, ":Rook!u@host JOIN #dock");
    inject(&events, ":Avery!u@host PRIVMSG #dock :Incoming report");
    inject(&events, ":Avery!u@host NOTICE #dock :Unlogged notice");
    assert!(ws.tick());
    ws.submit("/me files the report").unwrap();
    ws.submit("/clear").unwrap();
    ws.submit("/history").unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while ws.results.is_none() {
        ws.tick();
        assert!(ws.alert.is_empty(), "{}", ws.alert);
        if ws.results.is_none() {
            assert!(Instant::now() < deadline, "storage history reply timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let (title, lines) = ws.results.take().unwrap();
    assert_eq!(title, "local.test:6697 · #dock · History");
    assert_eq!(
        lines
            .iter()
            .map(|line| (line.kind, line.nick.as_str(), line.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (Kind::Chat, "Avery", "Incoming report"),
            (Kind::Action, "Rook", "files the report"),
        ]
    );
}
