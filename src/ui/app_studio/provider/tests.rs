use super::*;
use iarsee_studio::{Control, bundled_project};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn output() -> Value {
    json!({"title":"Fruit","accent":"#123abc","controls":[
        {"kind":"text","label":"Welcome"},
        {"kind":"counter","label":"Count","step":2},
        {"kind":"poll","label":"Pick","options":["Pear","Peach"]}
    ]})
}

fn reply(layout: Value) -> Value {
    json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":layout.to_string()}}]})
}

async fn local() -> (Endpoint, TcpListener) {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", socket.local_addr().unwrap());
    (Endpoint::parse(&url).unwrap(), socket)
}

async fn serve(listener: TcpListener, response: String) -> String {
    tokio::time::timeout(Duration::from_secs(5), async {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = String::new();
        let mut bytes = Vec::new();
        loop {
            let mut chunk = [0; 2048];
            let n = stream.read(&mut chunk).await.unwrap();
            assert!(n > 0 && bytes.len() < 100_000);
            bytes.extend_from_slice(&chunk[..n]);
            if let Ok(text) = std::str::from_utf8(&bytes)
                && let Some((header, body)) = text.split_once("\r\n\r\n")
            {
                let length = header
                    .to_ascii_lowercase()
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length: ")
                            .and_then(|n| n.parse().ok())
                    })
                    .unwrap_or(0usize);
                if body.len() == length {
                    request.push_str(text);
                    break;
                }
            }
        }
        let _ = stream.write_all(response.as_bytes()).await;
        request
    })
    .await
    .unwrap()
}

fn ok(body: Value) -> String {
    let s = body.to_string();
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{s}",
        s.len()
    )
}

#[test]
fn canonical_addresses_only() {
    for invalid in [
        "http://localhost:1234/v1",
        "http://127.1:80/v1",
        "http://[::2]:1234/v1",
        "http://127.0.0.1.example:8080/v1",
        "https://name@host/v1",
        "https://example.org/v1?key=sensitive",
        "http://0.0.0.0:5555/v1",
        "https://example.org/../v1",
        "https://example.org/v1#x",
        "https://example.org:0/v1",
    ] {
        assert!(Endpoint::parse(invalid).is_err());
    }
    assert!(Endpoint::parse("http://[::1]:1234/v1/").unwrap().is_local());
    assert!(
        !Endpoint::parse("https://example.org/v1")
            .unwrap()
            .is_local()
    );
}

#[test]
fn context_is_an_allowlist_and_request_is_bounded() {
    let endpoint = Endpoint::parse("http://127.0.0.1:11434/v1").unwrap();
    let mut base = bundled_project();
    base.title = "private-title".into();
    base.lineage[0].author = "private-author".into();
    for (context, appearance, controls) in [
        (Context::None, false, false),
        (Context::Appearance, true, false),
        (Context::Controls, false, true),
        (Context::All, true, true),
    ] {
        let body = endpoint
            .preview("demo:1", "Sample", &base, context)
            .unwrap();
        assert_eq!(body.contains("private-title"), appearance);
        assert_eq!(body.contains("Cheers"), controls);
        assert!(!body.contains("private-author") && !body.contains(&base.id));
        let json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["response_format"]["json_schema"]["strict"], true);
        assert_eq!(json["stream"], false);
        assert!(json.get("tools").is_none());
    }
    assert!(
        endpoint
            .preview("x:cloud", "sample", &base, Context::None)
            .is_err()
    );
    assert!(
        endpoint
            .preview("x", &"a".repeat(1025), &base, Context::None)
            .is_err()
    );
}

#[tokio::test]
async fn anonymous_discovery_and_explicit_test() {
    let (endpoint, listener) = local().await;
    let response =
        ok(json!({"data":[{"id":"demo:1"},{"id":"demo:1"},{"id":"x:cloud"},{"id":"bad\nid"}]}));
    let (request, ids) = tokio::join!(serve(listener, response), endpoint.models(None));
    assert_eq!(ids.unwrap(), ["demo:1"]);
    assert!(request.starts_with("GET /v1/models "));
    assert!(!request.to_ascii_lowercase().contains("authorization"));
    let (endpoint, listener) = local().await;
    let (request, result) = tokio::join!(
        serve(listener, ok(reply(output()))),
        endpoint.test("demo:1", None)
    );
    assert!(result.is_ok());
    assert!(request.contains("sample poll about fruit"));
}

#[tokio::test]
async fn synthetic_iteration_matches_preview_and_preserves_provenance() {
    let base = bundled_project();
    let (endpoint, listener) = local().await;
    let body = endpoint
        .preview("demo", "Fruit", &base, Context::All)
        .unwrap();
    let (request, result) = tokio::join!(
        serve(listener, ok(reply(output()))),
        endpoint.generate(
            "demo",
            "Fruit",
            &base,
            Context::All,
            Some("synthetic-fixture")
        )
    );
    assert!(request.starts_with("POST /v1/chat/completions "));
    assert_eq!(request.split_once("\r\n\r\n").unwrap().1, body);
    assert!(!body.contains("synthetic-fixture"));
    let candidate = result.unwrap();
    assert_eq!(candidate.lineage, base.lineage);
    assert_eq!(candidate.id, base.id);
    assert_eq!(candidate.controls[1].id(), base.controls[1].id());
    assert!(matches!(
        candidate.controls[1],
        Control::Counter { step: 2, .. }
    ));
    let next = endpoint
        .preview("demo", "Change fruit", &candidate, Context::Controls)
        .unwrap();
    assert!(next.contains("Peach"));
}

#[test]
fn reject_truncation_tools_refusal_or_invalid_layout() {
    let base = bundled_project();
    let reject = |v: Value| assert!(layout::candidate(v.to_string().as_bytes(), &base).is_err());
    for field in ["tool_calls", "refusal", "function_call"] {
        let mut value = reply(output());
        value["choices"][0]["message"][field] = json!("sensitive");
        reject(value);
    }
    let mut value = reply(output());
    value["choices"][0]["finish_reason"] = json!("length");
    reject(value);
    for field in ["id", "lineage", "script", "permissions"] {
        let mut layout = output();
        layout[field] = json!("sensitive");
        reject(reply(layout));
    }
    let mut layout = output();
    layout["controls"][1]["step"] = json!(0);
    reject(reply(layout));
    let mut layout = output();
    layout["controls"][2]["options"] = json!(["one", "one"]);
    reject(reply(layout));
}

#[tokio::test]
async fn response_limits_and_errors_are_private() {
    let big = "x".repeat(MAX_RESPONSE + 1);
    for (response, expected) in [
        (
            "HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\n\r\n".into(),
            "Provider redirects are disabled.",
        ),
        (
            "HTTP/1.1 403 Forbidden\r\n\r\nsensitive".into(),
            "Provider denied access. Check the protected credential.",
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 999999\r\n\r\n".into(),
            TOO_LARGE,
        ),
        (
            format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{big}\r\n0\r\n\r\n",
                big.len()
            ),
            TOO_LARGE,
        ),
    ] {
        let (endpoint, listener) = local().await;
        let (_, result) = tokio::join!(serve(listener, response), endpoint.models(None));
        assert_eq!(result.unwrap_err(), expected);
    }
}

#[tokio::test]
async fn stalled_loopback_times_out_without_disclosing_the_address() {
    let (endpoint, _listener) = local().await;
    let request = Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(100))
        .build()
        .unwrap()
        .get(format!("{}/models", endpoint.as_str()));
    assert_eq!(receive(request).await.unwrap_err(), TIMEOUT);
}

#[tokio::test]
async fn abort_drops_in_flight_request() {
    let (endpoint, listener) = local().await;
    let task = tokio::spawn(async move { endpoint.models(None).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0; 1024];
        assert!(stream.read(&mut buf).await.unwrap() > 0);
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        let mut rest = Vec::new();
        if let Err(error) = stream.read_to_end(&mut rest).await {
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        }
    })
    .await
    .unwrap();
}
