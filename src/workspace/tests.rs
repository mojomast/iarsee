use super::*;
use std::time::{Duration, Instant};

fn offline_workspace() -> (Workspace, tokio::runtime::Runtime) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let ws = Workspace::with_store(runtime.handle().clone(), Store::open(":memory:".into()));
    (ws, runtime)
}

fn attach_local_link(ws: &mut Workspace) -> (mpsc::Sender<NetEvent>, mpsc::Receiver<NetCmd>) {
    let (events, rx) = mpsc::channel(16);
    let (tx, commands) = mpsc::channel(16);
    let n = ws.links.len();
    let connection_id = ws.next_connection_id;
    ws.next_connection_id += 1;
    ws.links.push(Link {
        session: Session::new("Local test", "Guest"),
        tx: Some(tx),
        rx,
        endpoint: "local.test:6697".into(),
        tls: true,
        connection_id,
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

fn wait_for_automation(ws: &mut Workspace) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while matches!(ws.automation_storage, ProfileStorage::Loading) && Instant::now() < deadline {
        ws.tick();
        std::thread::yield_now();
    }
    assert!(matches!(ws.automation_storage, ProfileStorage::Ready));
}

#[test]
fn unread_navigation_prioritizes_mentions_and_skips_hidden_buffers() {
    let (mut ws, _runtime) = offline_workspace();
    let link = &mut ws.links[0].session;
    for buffer in &mut link.buffers {
        buffer.unread = 0;
        buffer.mentions = 0;
    }
    let first = link.ensure("#first-unread");
    let second = link.ensure("#important");
    let hidden = link.ensure("#closed");
    link.buffers[first].unread = 3;
    link.buffers[second].mentions = 1;
    link.buffers[hidden].mentions = 5;
    ws.hidden.insert((0, hidden));
    assert_eq!(ws.unread(), vec![(0, second), (0, first)]);
    ws.submit("/nextunread").unwrap();
    assert_eq!(ws.active, (0, second));
    ws.next_unread();
    assert_eq!(ws.active, (0, first));
    assert!(ws.unread().is_empty());
}

#[test]
fn local_history_filters_pages_and_clears_when_switching() {
    let (mut ws, _runtime) = offline_workspace();
    let b = ws.active.1;
    let lines = &mut ws.links[0].session.buffers[b].lines;
    lines.clear();
    lines.extend((0..120).map(|i| Line {
        nick: "Fern".into(),
        text: format!("Tea time {i}"),
        highlight: i % 2 == 0,
        ..Line::default()
    }));
    ws.search("from:fern is:mention time TEA");
    assert_eq!(ws.results.as_ref().unwrap().1.len(), 60);
    for _ in 0..4 {
        ws.search_page(true);
    }
    assert_eq!(ws.result_page(), 2);
    ws.search_page(false);
    assert_eq!(ws.result_page(), 1);
    ws.submit("/mentions").unwrap();
    assert_eq!(ws.result_page(), 0);
    assert_eq!(ws.search_text(), "is:mention");
    ws.select((0, 0));
    assert!(ws.results.is_none());
}

#[test]
fn bindings_cycle_through_unassigned_and_reset() {
    let (mut ws, _runtime) = offline_workspace();
    ws.change_binding(0, false);
    assert_eq!(ws.bindings[0], 0);
    ws.change_binding(0, false);
    assert_eq!(ws.bindings[0] as usize, KEY_LABELS.len() - 1);
    ws.change_binding(0, true);
    assert_eq!(ws.bindings[0], 0);
    ws.reset_bindings();
    assert_eq!(ws.bindings, DEFAULT_BINDINGS);
}

#[test]
fn scripts_observe_only_live_joined_nonignored_channel_messages() {
    let (mut ws, _runtime) = offline_workspace();
    let (events, mut commands) = attach_local_link(&mut ws);
    events.try_send(NetEvent::Online("Guest".into())).unwrap();
    inject(&events, ":Guest!u@h JOIN #lab");
    ws.tick();
    ws.submit("/script on warning contains danger => notice Local warning")
        .unwrap();
    inject(&events, ":Alice!u@h PRIVMSG #lab :danger ahead");
    ws.tick();
    assert!(
        ws.buffer(ws.active)
            .lines
            .iter()
            .any(|l| l.text == "Local warning" && l.kind == Kind::Notice)
    );
    let count = ws
        .buffer(ws.active)
        .lines
        .iter()
        .filter(|l| l.text == "Local warning")
        .count();
    ws.automation
        .command("ignore", "add Alice", 1, "#lab")
        .unwrap();
    inject(&events, ":Alice!u@h PRIVMSG #lab :danger again");
    inject(&events, "@batch=old :Bob!u@h PRIVMSG #lab :danger history");
    ws.tick();
    assert_eq!(
        ws.buffer(ws.active)
            .lines
            .iter()
            .filter(|l| l.text == "Local warning")
            .count(),
        count
    );
    assert!(commands.try_recv().is_err());
    ws.automation
        .cancel_channel(ws.links[ws.active.0].connection_id, "#lab");
    inject(&events, ":Bob!u@h PRIVMSG #lab :danger after cancellation");
    ws.tick();
    assert_eq!(
        ws.buffer(ws.active)
            .lines
            .iter()
            .filter(|l| l.text == "Local warning")
            .count(),
        count
    );
}

#[test]
fn lab_script_test_exercises_scoped_handlers_without_sending() {
    let (mut ws, _runtime) = offline_workspace();
    ws.submit("/script set %seen 1").unwrap();
    ws.submit("/script routine tally inc %seen; if %seen >= 2 then notice Total %seen")
        .unwrap();
    ws.submit("/script on watch contains urgent => run tally")
        .unwrap();
    ws.submit("/script test urgent /quit").unwrap();
    assert!(
        ws.buffer(ws.active)
            .lines
            .iter()
            .any(|l| l.text == "Total 2" && l.kind == Kind::Notice)
    );
    ws.submit("/script test ordinary").unwrap();
    assert!(
        ws.buffer(ws.active)
            .lines
            .iter()
            .any(|l| l.text == "Script test: no local output")
    );
    ws.submit("/j #other").unwrap();
    ws.submit("/script test urgent").unwrap();
    assert!(
        ws.buffer(ws.active)
            .lines
            .iter()
            .any(|l| l.text == "Script test: no local output")
    );
    let (events, mut commands) = attach_local_link(&mut ws);
    events.try_send(NetEvent::Online("Guest".into())).unwrap();
    inject(&events, ":Guest!u@h JOIN #lab");
    ws.tick();
    assert!(ws.submit("/script test urgent").is_err());
    assert!(commands.try_recv().is_err());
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
fn automation_filters_and_highlights_only_live_nonself_chat() {
    let (mut ws, _runtime) = offline_workspace();
    wait_for_automation(&mut ws);
    let (events, _commands) = attach_local_link(&mut ws);
    assert!(events.try_send(NetEvent::Online("Rook".into())).is_ok());
    inject(&events, ":rook!u@host JOIN #dock");
    ws.tick();
    let dock = ws.active;
    ws.automation.config.highlights.push("urgent".into());
    ws.automation.config.ignores.push("bot*".into());
    ws.select((1, 0));
    let before = ws.buffer(dock).lines.len();
    inject(&events, ":bot42!u@host PRIVMSG #dock :urgent");
    inject(&events, ":bot42!u@host JOIN #dock");
    inject(&events, ":Avery!u@host PRIVMSG #dock :URGENT news");
    ws.tick();
    let buffer = ws.buffer(dock);
    assert_eq!(buffer.lines.len(), before + 2);
    assert!(buffer.lines.last().unwrap().highlight);
    assert_eq!(buffer.mentions, 1);
    assert!(ws.flash);
    ws.flash = false;
    inject(&events, ":Rook!u@host PRIVMSG #dock :urgent");
    ws.tick();
    assert!(!ws.flash);
    ws.select(dock);
    inject(&events, ":Avery!u@host PRIVMSG #dock :urgent");
    ws.tick();
    assert!(!ws.flash);
    ws.focused = false;
    inject(&events, ":Avery!u@host PRIVMSG #dock :urgent");
    ws.tick();
    assert!(ws.flash);
}

#[test]
fn detached_composer_stays_bound_when_main_selection_changes() {
    let (mut ws, _runtime) = offline_workspace();
    let (events, mut commands) = attach_local_link(&mut ws);
    events.try_send(NetEvent::Online("Rook".into())).unwrap();
    inject(&events, ":rook!u@host JOIN #dock");
    ws.tick();
    let dock = ws.active;
    ws.select((0, 0));
    ws.send_chat_message(dock, "hello").unwrap();
    assert_eq!(ws.active, (0, 0));
    assert_eq!(ws.buffer(dock).lines.last().unwrap().text, "hello");
    assert!(matches!(commands.try_recv(),Ok(NetCmd::Send(raw)) if raw=="PRIVMSG #dock :hello"));
    for input in [
        "/quit",
        "/msg elsewhere hello",
        "iarsee-peer-v1.example",
        "iarsee-device-v1.example",
        "iarsee-room-v1.example",
        "iarsee-outbox-v1.example",
        "bad\r\nline",
    ] {
        assert!(ws.send_chat_message(dock, input).is_err());
    }
    inject(&events, ":rook!u@host PART #dock");
    ws.tick();
    assert!(ws.send_chat_message(dock, "too late").is_err());
    assert!(commands.try_recv().is_err());
}

#[test]
fn scoped_sends_preserve_selection_and_require_joined_channel() {
    let (mut ws, _runtime) = offline_workspace();
    let lab = ws.active;
    ws.select((0, 0));
    let count = ws.buffer(lab).lines.len();
    ws.send_scoped(lab, "/this is plain text").unwrap();
    assert_eq!(ws.active, (0, 0));
    assert_eq!(ws.buffer(lab).lines.len(), count + 1);
    assert_eq!(
        ws.buffer(lab).lines.last().unwrap().text,
        "/this is plain text"
    );
    assert!(ws.send_scoped(lab, "bad\r\nQUIT").is_err());
    assert!(ws.send_scoped(lab, &"x".repeat(511)).is_err());

    let (events, mut commands) = attach_local_link(&mut ws);
    assert!(events.try_send(NetEvent::Online("Rook".into())).is_ok());
    inject(&events, ":rook!u@host JOIN #dock");
    ws.tick();
    let dock = ws.active;
    ws.select((1, 0));
    ws.send_scoped(dock, "hello").unwrap();
    assert_eq!(ws.active, (1, 0));
    assert!(matches!(commands.try_recv(), Ok(NetCmd::Send(raw)) if raw == "PRIVMSG #dock :hello"));
    inject(&events, ":rook!u@host PART #dock");
    ws.tick();
    assert!(ws.send_scoped(dock, "late").is_err());
    assert!(commands.try_recv().is_err());
}

#[test]
fn scoped_history_records_only_successful_opted_in_sends_once() {
    let (mut ws, _runtime) = offline_workspace();
    wait_for_automation(&mut ws);
    let (events, commands) = attach_local_link(&mut ws);
    assert!(events.try_send(NetEvent::Online("Rook".into())).is_ok());
    inject(&events, ":rook!u@host JOIN #dock");
    ws.tick();
    let dock = ws.active;
    ws.send_scoped(dock, "logging off").unwrap();
    ws.toggle_logging();
    ws.submit("/timer add 1 scheduled").unwrap();
    ws.select((1, 0));
    ws.automation.make_timers_due();
    ws.tick();
    ws.send_scoped(dock, "FAQ reply").unwrap();
    drop(commands);
    assert!(ws.send_scoped(dock, "queue closed").is_err());
    assert_eq!(ws.active, (1, 0));
    ws.select(dock);
    ws.search("");
    let deadline = Instant::now() + Duration::from_secs(5);
    while ws.results.is_none() && Instant::now() < deadline {
        ws.tick();
        std::thread::yield_now();
    }
    let (_, rows) = ws.results.as_ref().unwrap();
    assert_eq!(
        rows.iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
        ["scheduled", "FAQ reply"]
    );
}

#[test]
fn timer_is_cancelled_on_part_and_disconnect() {
    let (mut ws, _runtime) = offline_workspace();
    let (events, _commands) = attach_local_link(&mut ws);
    assert!(events.try_send(NetEvent::Online("Rook".into())).is_ok());
    inject(&events, ":rook!u@host JOIN #dock");
    ws.tick();
    ws.submit("/timer add 1 hello").unwrap();
    inject(&events, ":rook!u@host PART #dock");
    inject(&events, ":rook!u@host JOIN #dock");
    ws.tick();
    assert!(
        ws.automation
            .tick(Instant::now() + Duration::from_secs(2))
            .is_none()
    );
    ws.submit("/timer add 1 hello").unwrap();
    ws.submit("/disconnect").unwrap();
    assert!(
        ws.automation
            .tick(Instant::now() + Duration::from_secs(2))
            .is_none()
    );
}

#[test]
fn timer_sends_to_original_joined_channel_without_selecting_it() {
    let (mut ws, _runtime) = offline_workspace();
    let (events, mut commands) = attach_local_link(&mut ws);
    assert!(events.try_send(NetEvent::Online("Rook".into())).is_ok());
    inject(&events, ":rook!u@host JOIN #dock");
    ws.tick();
    let dock = ws.active;
    ws.submit("/timer add 1 hello").unwrap();
    ws.select((1, 0));
    ws.automation.make_timers_due();
    ws.tick();
    assert_eq!(ws.active, (1, 0));
    assert!(matches!(commands.try_recv(), Ok(NetCmd::Send(raw)) if raw == "PRIVMSG #dock :hello"));
    assert_eq!(ws.buffer(dock).lines.last().unwrap().text, "hello");
}

#[test]
fn automation_preferences_load_before_mutation() {
    let (mut ws, _runtime) = offline_workspace();
    assert!(ws.submit("/highlight add urgent").is_err());
    wait_for_automation(&mut ws);
    ws.submit("/highlight add urgent").unwrap();
    assert!(ws.automation.highlighted("URGENT"));
    ws.store.load(automation::PREFERENCE);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saved = false;
    while Instant::now() < deadline {
        for reply in ws.store.drain() {
            if let Reply::Preference(key, value) = reply
                && key == automation::PREFERENCE
                && value.contains("urgent")
            {
                saved = true;
            }
        }
        if saved {
            break;
        }
        std::thread::yield_now();
    }
    assert!(saved);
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

fn wait_for_profiles(ws: &mut Workspace) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while matches!(ws.profile_storage, ProfileStorage::Loading) && Instant::now() < deadline {
        ws.tick();
        std::thread::yield_now();
    }
    assert!(
        matches!(ws.profile_storage, ProfileStorage::Ready),
        "{}",
        ws.alert
    );
}

fn server_profile() -> Profile {
    Profile {
        host: "[2001:DB8:0::1]".into(),
        port: 6697,
        tls: true,
        nick: "Avery".into(),
        channels: vec!["#Dock".into(), "&local".into()],
        account: "avery".into(),
    }
}

#[test]
fn explicitly_saved_profiles_survive_restart_without_connecting() {
    struct TestDatabase(std::path::PathBuf);
    impl Drop for TestDatabase {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let db = TestDatabase(std::path::Path::new("target").join(format!(
        "irc-profiles-test-{}-{nanos}.sqlite3",
        std::process::id()
    )));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let open = || Workspace::with_store(runtime.handle().clone(), Store::open(db.0.clone()));

    let mut ws = open();
    assert!(ws.save_profile(server_profile()).is_err());
    wait_for_profiles(&mut ws);
    assert!(ws.profiles.is_empty());
    ws.save_profile(server_profile()).unwrap();
    ws.save_profile(Profile {
        nick: "OtherNick".into(),
        ..server_profile()
    })
    .unwrap();
    ws.save_profile(Profile {
        host: "2001:db8::1".into(),
        nick: "AVERY".into(),
        channels: vec!["#Updated".into(), "#updated".into()],
        account: String::new(),
        ..server_profile()
    })
    .unwrap();
    assert_eq!(ws.profiles.len(), 2);
    assert_eq!(ws.links.len(), 1);
    drop(ws);

    let mut ws = open();
    wait_for_profiles(&mut ws);
    assert!(ws.results.is_none());
    let [updated, other] = ws.profiles.as_slice() else {
        panic!("expected two saved profiles");
    };
    assert_eq!(updated.address(), "[2001:db8::1]:6697");
    assert_eq!(updated.nick, "AVERY");
    assert_eq!(updated.channels, ["#Updated"]);
    assert!(updated.tls && updated.account.is_empty());
    assert_eq!(other.account, "avery");
    assert_eq!(ws.links.len(), 1);
    assert!(ws.remove_profile(usize::MAX).is_err());
    ws.remove_profile(0).unwrap();
    drop(ws);

    let mut ws = open();
    wait_for_profiles(&mut ws);
    assert_eq!(ws.profiles.len(), 1);
    assert_eq!(ws.profiles[0].nick, "OtherNick");
    assert_eq!(ws.links.len(), 1);
}

#[test]
fn invalid_saved_profiles_are_ignored_and_explicit_saves_are_still_available() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let store = Store::open(":memory:".into());
    store.save(
        profiles::PREFERENCE,
        r#"[{"password":"unexpected local data"}]"#,
    );
    let mut ws = Workspace::with_store(runtime.handle().clone(), store);
    wait_for_profiles(&mut ws);
    assert_eq!(ws.alert, "Saved server profiles are invalid");
    assert!(ws.profiles.is_empty());
    assert_eq!(ws.links.len(), 1);
    assert!(ws.results.is_none());

    for i in 0..profiles::MAX_PROFILES {
        ws.save_profile(Profile {
            nick: format!("Nick{i}"),
            ..server_profile()
        })
        .unwrap();
    }
    assert!(ws.save_profile(server_profile()).is_err());
    ws.save_profile(Profile {
        nick: "NICK0".into(),
        ..server_profile()
    })
    .unwrap();
    assert_eq!(ws.profiles.len(), profiles::MAX_PROFILES);
    assert_eq!(ws.profiles[0].nick, "NICK0");
}

#[test]
fn pulse_is_scoped_to_fresh_channel_chat_and_cannot_send() {
    let (mut ws, _runtime) = offline_workspace();
    let (events, mut sent) = attach_local_link(&mut ws);
    assert!(ws.app_scope().is_none());
    assert!(events.try_send(NetEvent::Online("Rook".into())).is_ok());
    inject(&events, "@batch=old :Rook!u@host JOIN #dock");
    ws.tick();
    let dock = ws.links[1].session.ensure("#dock");
    ws.select((1, dock));
    assert!(ws.app_scope().is_none());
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
fn quiz_and_traffic_use_distinct_grants_and_stop_at_kick() {
    let (mut ws, _runtime) = offline_workspace();
    let (events, mut sent) = attach_local_link(&mut ws);
    assert!(events.try_send(NetEvent::Online("Rook".into())).is_ok());
    inject(&events, ":Rook!u@host JOIN #dock");
    inject(&events, ":srv 005 Rook STATUSMSG=@+ :supported");
    ws.tick();
    let grant = ws.app_scope().unwrap();
    let wait = |ws: &mut Workspace, id: &str, ready: fn(&plugins::Entry) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            ws.tick();
            if let Some(entry) = ws
                .plugins
                .entries()
                .into_iter()
                .find(|e| e.id == id && ready(e))
            {
                return entry;
            }
            assert!(Instant::now() < deadline, "No {id} view: {}", ws.alert);
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    for id in ["quiz", "traffic"] {
        wait(&mut ws, id, |_| true);
        assert!(ws.plugins.start_app(id, None).is_err());
        ws.plugins.start_app(id, Some(grant.clone())).unwrap();
    }
    ws.plugins.action("quiz", "Ask").unwrap();
    let draft = wait(&mut ws, "quiz", |e| e.draft.is_some()).draft.unwrap();
    assert!(draft.contains("Mercury"));
    for raw in [
        ":fern!u@host PRIVMSG Rook :!quiz B",
        ":fern!u@host PRIVMSG #elsewhere :!quiz B",
        ":fern!u@host PRIVMSG @#dock :!quiz B",
        ":fern!u@host PRIVMSG #dock,#elsewhere :!quiz B",
        "@batch=old :fern!u@host PRIVMSG #dock :!quiz B",
        "@batch=old :fern!u@host JOIN #dock",
        ":fern!u@host NOTICE #dock :!quiz B",
        ":fern!u@host PRIVMSG #dock :\x01VERSION\x01",
        ":fern!u@host JOIN #dock",
        ":fern!u@host TOPIC #dock :!quiz B",
        ":fern!u@host PART #dock :!quiz B",
        ":op!u@host KICK #dock friend :!quiz B",
        ":fern!u@host PRIVMSG #dock :ordinary chat",
        ":fern!u@host PRIVMSG #dock :!quiz B",
        ":fern!u@host PRIVMSG #dock :\x01ACTION !quiz B\x01",
    ] {
        inject(&events, raw);
    }
    ws.tick();
    let traffic = wait(&mut ws, "traffic", |e| {
        e.panel.iter().any(|s| s == "Actions: 001")
    });
    assert_eq!(
        traffic.panel,
        [
            "Room traffic",
            "Joins: 001",
            "Parts: 001",
            "Kicks: 001",
            "Topics: 001",
            "Messages: 002",
            "Actions: 001",
            "Cap: 999",
        ]
    );
    assert!(traffic.draft.is_none());
    assert!(ws.plugins.check_draft("quiz", &draft, &grant).is_ok());
    ws.plugins.action("quiz", "Reveal").unwrap();
    let result = wait(&mut ws, "quiz", |e| {
        e.panel.iter().any(|s| s.starts_with("Answer:"))
    });
    assert!(
        result
            .panel
            .iter()
            .any(|s| s.contains("Correct: 001 of 001"))
    );
    assert!(result.draft.is_none());
    inject(&events, ":op!u@host KICK #dock Rook :bye");
    ws.tick();
    assert!(ws.app_scope().is_none());
    assert!(ws.plugins.invoke("traffic", "").is_err());
    assert!(ws.plugins.invoke("quiz", "").is_err());
    assert!(sent.try_recv().is_err());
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
    inject(&events, ":srv BATCH +old chathistory #dock");
    inject(
        &events,
        "@batch=old :Avery!u@host PRIVMSG #dock :Earlier report",
    );
    inject(&events, ":srv BATCH -old");
    assert!(ws.tick());
    assert!(
        ws.buffer(ws.active)
            .lines
            .iter()
            .any(|line| line.text == "Earlier report")
    );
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
