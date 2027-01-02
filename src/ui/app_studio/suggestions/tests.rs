//! Exercise the same owned request the Send button hands to Tokio.
use super::{Endpoint, Kind, Reply, Request, Selection};
use iarsee_studio::{Control, Editor, Project, bundled_project};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

fn editor() -> Editor {
    let mut source = bundled_project();
    source.id = "private-parent".into();
    source.lineage[0].project = source.id.clone();
    source.lineage[0].author = "private-author".into();
    source.lineage[0].source = "private-origin".into();
    source.title = "private-title".into();
    source.accent = "#123def".into();
    source.controls = vec![
        Control::Text {
            id: "private-text-id".into(),
            label: "private-greeting".into(),
        },
        Control::Counter {
            id: "private-counter-id".into(),
            label: "private-count".into(),
            step: 7,
        },
        Control::Poll {
            id: "private-poll-id".into(),
            label: "private-question".into(),
            options: vec!["private-red".into(), "private-blue".into()],
        },
    ];
    Editor::reviewed_remix(&source, "private-creator", |_| Ok(true)).unwrap()
}

fn layout(title: &str) -> Value {
    json!({"title":title,"accent":"#09abef","controls":[
        {"kind":"text","label":"Suggested greeting"},
        {"kind":"counter","label":"Suggested tally","step":4},
        {"kind":"poll","label":"Suggested question","options":["Pear","Peach"]}
    ]})
}

fn stream(title: &str) -> String {
    let text = layout(title).to_string();
    let (first, last) = text.split_at(text.find("Suggested").unwrap());
    let frame = |content: &str, finish: Option<&str>| {
        let chunk =
            json!({"choices":[{"index":0,"delta":{"content":content},"finish_reason":finish}]});
        format!("data: {chunk}\r\n\r\n")
    };
    format!(
        "{}{}data: [DONE]\r\n\r\n",
        frame(first, None),
        frame(last, Some("stop"))
    )
}

fn request(
    server: &TcpListener,
    kind: Kind,
    base: &Project,
    selection: Selection,
    prompt: &str,
) -> Request {
    let endpoint = Endpoint::parse(&format!("http://{}/v1", server.local_addr().unwrap())).unwrap();
    // Guard the production credential branch before dispatch, even if parsing changes.
    assert!(endpoint.is_local());
    let model = "fixture:1";
    let body = match kind {
        Kind::Models => String::new(),
        Kind::Test => endpoint
            .preview(
                model,
                "Design a sample poll about fruit.",
                &bundled_project(),
                Selection::None,
            )
            .unwrap(),
        Kind::Generate => endpoint
            .preview_stream(model, prompt, base, selection)
            .unwrap(),
    };
    Request {
        endpoint,
        kind,
        model: model.into(),
        prompt: prompt.into(),
        base: base.clone(),
        selection,
        body,
    }
}

async fn read_request(server: &TcpListener) -> (TcpStream, String) {
    let (mut socket, peer) = server.accept().await.unwrap();
    assert!(peer.ip().is_loopback());
    let mut bytes = Vec::new();
    let mut buf = [0; 2048];
    loop {
        let n = socket.read(&mut buf).await.unwrap();
        assert!(n > 0 && bytes.len() + n <= 80 * 1024);
        bytes.extend_from_slice(&buf[..n]);
        let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let headers = std::str::from_utf8(&bytes[..i])
            .unwrap()
            .to_ascii_lowercase();
        let length = headers
            .lines()
            .find_map(|s| s.strip_prefix("content-length: "))
            .map(|n| n.parse::<usize>().unwrap())
            .unwrap_or(0);
        if bytes.len() - i - 4 == length {
            return (socket, String::from_utf8(bytes).unwrap());
        }
    }
}

fn check_wire(wire: &str, reviewed: &str, kind: Kind, base_id: &str) {
    let (headers, body) = wire.split_once("\r\n\r\n").unwrap();
    assert!(!headers.to_ascii_lowercase().contains("authorization:"));
    assert!(headers.starts_with(if kind == Kind::Models {
        "GET /v1/models "
    } else {
        "POST /v1/chat/completions "
    }));
    assert_eq!(body, reviewed);
    for marker in [
        base_id,
        "private-",
        "#123def",
        "local remix",
        "CC0-1.0",
        "Unspecified",
    ] {
        assert!(
            !wire.contains(marker),
            "unselected draft or identity data on wire"
        );
    }
}

async fn exchange(server: &TcpListener, request: Request, response: String) -> (Reply, Value) {
    let kind = request.kind;
    let reviewed = request.body.clone();
    let id = request.base.id.clone();
    let fixture = async {
        let (mut socket, wire) = read_request(server).await;
        check_wire(&wire, &reviewed, kind, &id);
        let mime = if kind == Kind::Generate {
            "text/event-stream"
        } else {
            "application/json"
        };
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            response.len()
        );
        socket.write_all(header.as_bytes()).await.unwrap();
        socket.write_all(response.as_bytes()).await.unwrap();
        if kind == Kind::Models {
            assert!(reviewed.is_empty());
            return Value::Null;
        }
        let body: Value = serde_json::from_str(&reviewed).unwrap();
        assert_eq!(body["stream"], kind == Kind::Generate);
        assert_eq!(body["model"], "fixture:1");
        serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap()
    };
    let (result, sent) = timeout(Duration::from_secs(5), async {
        tokio::join!(request.run(), fixture)
    })
    .await
    .unwrap();
    (result.unwrap(), sent)
}

#[tokio::test]
async fn discovery_and_sample_test_ignore_draft_selection_and_instruction() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut editor = editor();
    let original = editor.project().clone();
    let review = |kind| {
        request(
            &server,
            kind,
            &original,
            Selection::All,
            "private-instruction",
        )
    };
    let listing = json!({"data":[{"id":"fixture:1"},{"id":"fixture:1"},{"id":"invalid\nid"}]});
    let (reply, _) = exchange(&server, review(Kind::Models), listing.to_string()).await;
    let Reply::Models(models) = reply else {
        panic!("expected discovery")
    };
    assert_eq!(models, ["fixture:1"]);
    let sample = json!({"choices":[{"finish_reason":"stop","message":{
        "role":"assistant","content":layout("Sample").to_string()
    }}]});
    let (reply, sent) = exchange(&server, review(Kind::Test), sample.to_string()).await;
    assert!(matches!(reply, Reply::Tested));
    assert_eq!(
        sent,
        json!({"instruction":"Design a sample poll about fruit."})
    );
    assert_eq!(editor.project(), &original);
    assert!(editor.undo().is_err());
}

#[tokio::test]
async fn streamed_iteration_uses_only_selected_candidate_values_and_keeps_editor_pristine() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut editor = editor();
    let original = editor.project().clone();
    let first = request(
        &server,
        Kind::Generate,
        &original,
        Selection::None,
        "Design a poll",
    );
    let (reply, sent) = exchange(&server, first, stream("Café 🍐")).await;
    assert_eq!(sent, json!({"instruction":"Design a poll"}));
    let Reply::Suggested(candidate) = reply else {
        panic!("expected a preview")
    };
    assert_eq!(candidate.title, "Café 🍐");
    assert_eq!(editor.project(), &original);
    let controls = request(
        &server,
        Kind::Generate,
        &candidate,
        Selection::Controls,
        "Try again",
    );
    let (reply, sent) = exchange(&server, controls, stream("Second")).await;
    assert_eq!(
        sent,
        json!({"instruction":"Try again","controls":layout("unused")["controls"]})
    );
    let Reply::Suggested(second) = reply else {
        panic!("expected an iteration")
    };
    let appearance = request(
        &server,
        Kind::Generate,
        &second,
        Selection::Appearance,
        "One more",
    );
    let (reply, sent) = exchange(&server, appearance, stream("Third")).await;
    assert_eq!(
        sent,
        json!({"instruction":"One more","appearance":{"title":"Second","accent":"#09abef"}})
    );
    let Reply::Suggested(third) = reply else {
        panic!("expected final preview")
    };
    assert_eq!(third.title, "Third");
    for preview in [candidate, second, third] {
        assert_eq!(preview.id, original.id);
        assert_eq!(preview.parent, original.parent);
        assert_eq!(preview.revision, original.revision);
        assert_eq!(preview.lineage, original.lineage);
        assert!(
            preview
                .controls
                .iter()
                .map(Control::id)
                .eq(original.controls.iter().map(Control::id))
        );
    }
    assert_eq!(editor.project(), &original);
    assert!(editor.undo().is_err());
}

#[tokio::test]
async fn abort_handle_closes_unfinished_stream_without_returning_a_candidate() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut editor = editor();
    let original = editor.project().clone();
    let review = request(
        &server,
        Kind::Generate,
        &original,
        Selection::None,
        "Make a poll",
    );
    let reviewed = review.body.clone();
    let task = tokio::spawn(review.run());
    let handle = task.abort_handle();
    timeout(Duration::from_secs(5), async {
        let (mut socket, wire) = read_request(&server).await;
        check_wire(&wire, &reviewed, Kind::Generate, &original.id);
        let complete = stream("Unconfirmed");
        let partial = complete.strip_suffix("data: [DONE]\r\n\r\n").unwrap();
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{partial}",complete.len());
        socket.write_all(response.as_bytes()).await.unwrap();
        tokio::task::yield_now().await;
        handle.abort();
        assert!(matches!(task.await, Err(error) if error.is_cancelled()));
        let mut byte = [0];
        match socket.read(&mut byte).await {
            Ok(0) => {}
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("expected closed connection, got {other:?}"),
        }
    }).await.unwrap();
    assert_eq!(editor.project(), &original);
    assert!(editor.undo().is_err());
}
