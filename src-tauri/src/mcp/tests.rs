use super::*;
use config::{Pair, Transport};
use protocol::{catalog, output};
use std::fs;
use tokio::time::{sleep, timeout};

fn manager() -> Manager {
    Manager::new(Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap()).unwrap()
}
fn pair(key: &str, value: &str) -> Pair {
    Pair {
        key: key.into(),
        value: value.into(),
    }
}
fn stdio() -> ServerInput {
    ServerInput {
        name: "Тест".into(),
        config: Transport {
            transport: "stdio".into(),
            command: "node".into(),
            env: vec![pair("SECRET", "private-content")],
            ..Default::default()
        },
        ..Default::default()
    }
}
fn http(url: &str) -> ServerInput {
    ServerInput {
        name: "http".into(),
        enabled: true,
        config: Transport {
            transport: "http".into(),
            url: url.into(),
            headers: vec![pair("Authorization", "Bearer private-content")],
            ..Default::default()
        },
        ..Default::default()
    }
}
#[test]
fn config_and_storage() {
    let m = manager();
    let db = &m.0.db;
    let mut a = stdio();
    db.mcp_save(&mut a).unwrap();
    let mut dup = stdio();
    dup.name = " тЕСТ ".into();
    assert!(db.mcp_save(&mut dup).is_err());
    let mut b = http("http://localhost:3000/mcp");
    db.mcp_save(&mut b).unwrap();
    let count: i64 = db
        .conn()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM mcp_servers WHERE config LIKE '%private-content%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    for row in db.mcp_load().unwrap() {
        assert!(row.error.is_none());
        let s = row.input;
        if s.id == a.id {
            assert_eq!(s.config.env[0].value, "private-content")
        } else {
            assert_eq!(s.config.headers[0].value, "Bearer private-content")
        }
    }
    a.name = "new".into();
    a.enabled = true;
    db.mcp_save(&mut a).unwrap();
    db.mcp_delete(&b.id).unwrap();
    let loaded = db.mcp_load().unwrap();
    assert_eq!(loaded.len(), 1);
    assert!(loaded[0].input.enabled);
    assert_eq!(loaded[0].input.name, "new");
    for url in [
        "file:///tmp",
        "https://",
        "http://u:p@localhost",
        "http://user@host",
        "http:/x",
        &format!("https://test/{}", "a".repeat(2050)),
    ] {
        assert!(http(url).config.validate().is_err(), "{url}")
    }
    for (key, value) in [
        ("Content-Type", "x"),
        ("aCcEPT", "x"),
        ("Mcp-Session-Id", "x"),
        ("mcp-protocol-version", "x"),
        ("Bad Key", "x"),
        ("x", "a\r\nb"),
        ("x", &"a".repeat(8193)),
    ] {
        let mut t = http("https://example.org").config;
        t.headers = vec![pair(key, value)];
        assert!(t.validate().is_err())
    }
    let mut t = http("https://example.org").config;
    t.headers = vec![pair("X", "Y"); 31];
    assert!(t.validate().is_err());
    for name in ["  ", &"я".repeat(41)] {
        let mut x = stdio();
        x.name = name.into();
        assert!(db.mcp_save(&mut x).is_err())
    }
    for (k, v) in [
        ("", "a"),
        ("a=", ""),
        ("a\0", ""),
        ("x", "a\0"),
        ("x", &"x".repeat(8193)),
    ] {
        let mut t = stdio().config;
        t.env = vec![pair(k, v)];
        assert!(t.validate().is_err())
    }
    let mut t = stdio().config;
    t.command.clear();
    assert!(t.validate().is_err());
    let mut t = stdio().config;
    t.args = vec![String::new(); 101];
    assert!(t.validate().is_err());
    let mut t = stdio().config;
    t.env = vec![pair("a", "b"); 51];
    assert!(t.validate().is_err());
}

#[tokio::test]
async fn bad_rows_remain_deletable_and_do_not_block_healthy_servers() {
    let url = listen(
        Router::new()
            .route("/", post(modern))
            .with_state(Arc::new(Counts::default())),
    )
    .await;
    let m = manager();
    let db = &m.0.db;
    for (name, broken) in [
        ("bad-json", "{"),
        ("bad-config", "{}"),
        (
            "bad-secret",
            r#"{"transport":"stdio","command":"node","env":[{"key":"K","value":"!!!"}]}"#,
        ),
    ] {
        let mut bad = stdio();
        bad.enabled = true;
        bad.name = name.into();
        db.mcp_save(&mut bad).unwrap();
        db.conn()
            .unwrap()
            .execute(
                "UPDATE mcp_servers SET config=? WHERE id=?",
                [broken, &bad.id],
            )
            .unwrap();
    }
    let mut good = http(&url);
    db.mcp_save(&mut good).unwrap();
    assert_eq!(m.list().unwrap().len(), 4);
    until(|| m.catalog().schemas.len() == 1).await;
    for view in m.list().unwrap() {
        if view.input.id == good.id {
            assert_eq!(view.status, "ready");
            continue;
        }
        assert_eq!(view.status, "error");
        assert!(view.input.config.env.is_empty());
        assert!(view.error.is_some());
        if view.input.name == "bad-secret" {
            assert!(view.error.unwrap().contains("расшифровать"));
        }
        assert!(
            m.0.state.lock().unwrap().servers[&view.input.id]
                .client
                .is_none()
        );
        m.delete(&view.input.id).unwrap();
    }
    assert_eq!(db.mcp_load().unwrap().len(), 1);
    assert_eq!(m.list().unwrap()[0].status, "ready");
}

fn tool(name: &str) -> Tool {
    Tool {
        name: name.into(),
        description: String::new(),
        input_schema: Value::Null,
    }
}
#[test]
fn stable_schemas_and_budget() {
    let mut a = vec![
        tool("test.a"),
        tool("test a"),
        tool(&"f".repeat(96)),
        tool("z"),
    ];
    a[0].description = "Я".repeat(1200);
    a[1].input_schema = json!({"type":"string"});
    a[3].input_schema = json!({"type":"object","description":".".repeat(17000)});
    let b = vec![tool("test.a"), tool("go")];
    let input = [
        ("b", "X-a", b.as_slice()),
        ("a", "x a", a.as_slice()),
        ("c", "x.a", b.as_slice()),
    ];
    let (one, log) = catalog(input.into_iter());
    let (two, _) = catalog(input.into_iter().rev());
    assert_eq!(one.len(), 7);
    assert!(log["a"].contains("16"));
    let mut names = std::collections::HashSet::new();
    for (left, right) in one.iter().zip(two) {
        let s = &left.schema;
        assert_eq!(s, &right.schema);
        let name = s["name"].as_str().unwrap();
        assert!(
            name.len() <= 64
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        );
        assert!(names.insert(name));
        assert_eq!(s["strict"], false);
        assert_eq!(s["parameters"], json!({"type":"object","properties":{}}));
        assert!(s["description"].as_str().unwrap().chars().count() <= 1000);
    }
    assert!(names.contains("mcp__X-a__go"));
    let tools: Vec<_> = (0..205).map(|i| tool(&format!("t{i:03}"))).rev().collect();
    let (entries, log) = catalog([("id", "Server", tools.as_slice())].into_iter());
    assert_eq!(entries.len(), 200);
    assert_eq!(entries[0].original, "t000");
    assert!(log["id"].contains("200"));
    assert!(protocol::version(&json!({"protocolVersion":"unknown"})).is_err());
}
#[test]
fn maps_blocks_and_limits() {
    let image = json!({"type":"image","data":"YWJj","mimeType":"image/png"});
    let out = output(
        json!({"isError":true,"content":[{"type":"text","text":"text"},image,{"type":"resource","resource":{"uri":"doc","mimeType":"text/plain","text":"hello"}},{"type":"resource","resource":{"uri":"bin","blob":"YWJj"}},{"type":"resource_link","name":"read","uri":"app://q"},{"type":"audio","mimeType":"audio/wav","data":"YWJj"}],"structuredContent":{"skip":true}}),
        true,
    );
    assert!(out.error);
    assert_eq!(out.images[0]["dataUrl"], "data:image/png;base64,YWJj");
    for expected in [
        "text\n\n",
        "ресурс doc (text/plain)]\nhello",
        "бинарный ресурс bin",
        "read app://q",
        "аудио: audio/wav",
    ] {
        assert!(out.output.contains(expected))
    }
    assert!(!out.output.contains("skip"));
    assert!(
        output(json!({"content":[image]}), false)
            .output
            .contains("изображение")
    );
    assert_eq!(
        output(json!({"content":[image,image,image,image]}), true)
            .images
            .len(),
        3
    );
    assert!(
        output(
            json!({"content":[{"type":"image","data":"a".repeat(6000000),"mimeType":"image/png"}]}),
            true
        )
        .images
        .is_empty()
    );
    assert_eq!(
        output(json!({"structuredContent":{"ok":42}}), true).output,
        r#"{"ok":42}"#
    );
    assert!(
        output(json!({"content":[]}), true)
            .output
            .contains("без вывода")
    );
    assert_eq!(
        output(
            json!({"content":[{"type":"text","text":"я".repeat(100001)}]}),
            true
        )
        .output,
        format!("{}\n… вывод обрезан", "я".repeat(100000))
    );
}

async fn until(mut test: impl FnMut() -> bool) {
    timeout(Duration::from_secs(12), async {
        while !test() {
            sleep(Duration::from_millis(25)).await
        }
    })
    .await
    .expect("condition timed out")
}
fn connection(m: &Manager, id: &str) -> Arc<Client> {
    m.0.state.lock().unwrap().servers[id]
        .client
        .clone()
        .unwrap()
}
#[tokio::test]
async fn stdio_roundtrip_and_lifecycle() {
    if std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("Node unavailable, skipping stdio test");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let events = dir.path().join("events");
    let heart = dir.path().join("pid");
    let read = || fs::read_to_string(&events).unwrap_or_default();
    let mut input = stdio();
    input.name = "local".into();
    input.enabled = true;
    input.config.args.push(format!(
        "{}/tests/fixtures/mcp-stdio.mjs",
        env!("CARGO_MANIFEST_DIR")
    ));
    input.config.env.extend([
        pair("EVENTS", events.to_str().unwrap()),
        pair("HEARTBEAT", heart.to_str().unwrap()),
        pair("CHANGE", "yes"),
        pair("PORT", "3000"),
        pair("NODE_ENV", "test"),
    ]);
    let m = manager();
    let id = m.change(|_| Ok(input)).unwrap().input.id;
    until(|| {
        m.catalog().schemas.len() == 8
            && read().contains("pong")
            && read().contains("unsupported")
            && heart.exists()
    })
    .await;
    let log = m.list().unwrap()[0].log.clone().unwrap();
    assert!(log.contains("fixture"));
    assert!(!log.contains("private-content"));
    let c = connection(&m, &id);
    let args = json!({"msg":"hello"});
    let stop = CancellationToken::new();
    let echo = c.call("echo", &args, &stop, CALL).await.unwrap();
    assert!(
        echo["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("private-content")
    );
    let catalog = m.catalog();
    let run = |name| m.call(&catalog, name, &args, &stop, true);
    let failed = run("mcp__local__fail").await;
    assert!(failed.error && !failed.output.contains("private-content"));
    assert!(
        m.list().unwrap()[0]
            .tools
            .iter()
            .any(|t| t.description == "test on 3000")
    );
    let ok = m
        .call(
            &catalog,
            "mcp__local__echo",
            &json!({"msg":"test on 3000"}),
            &stop,
            true,
        )
        .await;
    assert!(!ok.error && ok.output.contains("test on 3000"));
    assert_eq!(
        run("mcp__local__structured").await.output,
        r#"{"count":42}"#
    );
    assert_eq!(run("mcp__local__image").await.images.len(), 1);
    let rpc = run("mcp__local__rpc").await;
    assert!(
        rpc.error
            && rpc.output.contains("Ошибка JSON-RPC: problem")
            && !rpc.output.contains("private-content")
    );
    assert!(
        c.call("slow", &args, &stop, Duration::from_millis(120))
            .await
            .unwrap_err()
            .contains("истекло")
    );
    until(|| read().contains("cancelled")).await;
    let cancel = CancellationToken::new();
    let (slow, ()) = tokio::join!(
        m.call(&catalog, "mcp__local__slow", &args, &cancel, true),
        async {
            until(|| read().matches("slow").count() == 2).await;
            assert!(!run("mcp__local__echo").await.error);
            cancel.cancel()
        }
    );
    assert_eq!(slow.output, "Операция отменена");
    assert_eq!(c.pending_count(), 0);
    until(|| read().matches("cancelled").count() == 2).await;
    let (pending, ()) = tokio::join!(run("mcp__local__slow"), async {
        until(|| read().matches("slow").count() == 3).await;
        m.toggle(&id, Some(false)).unwrap();
    });
    assert!(pending.error);
    assert_eq!(c.pending_count(), 0);
    assert!(m.catalog().schemas.is_empty());
    async fn stopped(path: &std::path::Path) {
        sleep(Duration::from_millis(200)).await;
        let pid = fs::read(path).unwrap();
        sleep(Duration::from_millis(250)).await;
        assert_eq!(pid, fs::read(path).unwrap())
    }
    stopped(&heart).await;
    m.toggle(&id, Some(true)).unwrap();
    until(|| m.catalog().schemas.len() == 8).await;
    assert!(run("mcp__local__echo").await.error);
    let fresh = m.catalog();
    let pid = || {
        fs::read_to_string(&heart)
            .unwrap_or_default()
            .split(':')
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let old_conn = connection(&m, &id);
    until(|| old_conn.log.lock().unwrap().contains("fixture")).await;
    until(|| !pid().is_empty()).await;
    let original_pid = pid();
    let root = dir.path();
    let grant = fresh.grant_key(root, "mcp__local__echo", &args).unwrap();
    let builtin = fresh.grant_key(root, "bash", &args).unwrap();
    assert!(
        m.call(&fresh, "mcp__local__exit", &args, &stop, true)
            .await
            .error
    );
    until(|| m.list().unwrap()[0].status == "reconnecting").await;
    assert!(m.catalog().schemas.is_empty());
    assert!(m.list().unwrap()[0].error.is_some());
    until(|| {
        let new_pid = pid();
        m.catalog().schemas.len() == 8 && !new_pid.is_empty() && new_pid != original_pid
    })
    .await;
    assert!(old_conn.stop.is_cancelled());
    assert!(m.list().unwrap()[0].error.is_none());
    assert!(!m.available(&fresh, "mcp__local__echo"));
    assert!(
        m.call(&fresh, "mcp__local__echo", &args, &stop, false)
            .await
            .error
    );
    let restored = m.catalog();
    let next = restored.grant_key(root, "mcp__local__echo", &args).unwrap();
    assert_ne!(grant, next);
    assert_eq!(restored.grant_key(root, "bash", &args), Some(builtin));
    m.toggle(&id, None).unwrap();
    until(|| m.catalog().schemas.len() == 8).await;
    assert_ne!(
        m.catalog()
            .grant_key(root, "mcp__local__echo", &args)
            .unwrap(),
        next
    );
    drop(m);
    stopped(&heart).await;
}

use axum::{
    Json, Router,
    body::Body,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use std::sync::atomic::{AtomicUsize, Ordering};

async fn listen(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}
fn reply(msg: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":msg["id"],"result":result})
}
fn tools() -> Value {
    json!({"tools":[{"name":"echo","inputSchema":{"type":"object"}}]})
}
fn sse(body: Body) -> Response {
    ([("content-type", "text/event-stream")], body).into_response()
}

#[derive(Default)]
struct Counts {
    init: AtomicUsize,
    pong: AtomicUsize,
    deleted: AtomicUsize,
    ready: AtomicUsize,
}
async fn modern(
    axum::extract::State(count): axum::extract::State<Arc<Counts>>,
    h: HeaderMap,
    Json(msg): Json<Value>,
) -> Response {
    assert_eq!(h["authorization"], "Bearer private-content");
    assert_eq!(h["accept"], "application/json, text/event-stream");
    assert_eq!(h["content-type"], "application/json");
    if msg["method"] == "initialize" {
        assert_eq!(msg["params"]["protocolVersion"], "2025-06-18");
        assert!(!h.contains_key("mcp-session-id"));
        let n = count.init.fetch_add(1, Ordering::SeqCst) + 1;
        return (
            [("mcp-session-id", format!("s{n}"))],
            Json(reply(&msg, json!({"protocolVersion":"2025-03-26"}))),
        )
            .into_response();
    }
    assert_eq!(h["mcp-protocol-version"], "2025-03-26");
    assert!(h.contains_key("mcp-session-id"));
    if msg["method"] == "notifications/initialized" {
        count.ready.fetch_add(1, Ordering::SeqCst);
    }
    if msg["id"] == "ping" && msg["result"] == json!({}) {
        count.pong.fetch_add(1, Ordering::SeqCst);
    }
    if msg["method"] == "tools/list" {
        return Json(reply(&msg, tools())).into_response();
    }
    if msg["method"] != "tools/call" {
        return StatusCode::ACCEPTED.into_response();
    }
    if h["mcp-session-id"] == "s1" {
        return StatusCode::NOT_FOUND.into_response();
    }
    assert_eq!(h["mcp-session-id"], "s2");
    match msg["params"]["arguments"]["mode"].as_str() {
        Some("slow") => sleep(Duration::from_secs(3)).await,
        Some("bad") => return Json(json!({"jsonrpc":"2.0","id":0,"result":{}})).into_response(),
        Some("break") => return sse(Body::from(": keepalive\n\n")),
        _ => (),
    }
    let frames = [
        json!({"jsonrpc":"2.0","method":"notifications/progress"}),
        json!({"jsonrpc":"2.0","id":"ping","method":"ping"}),
        json!({"jsonrpc":"2.0","id":99,"result":{}}),
        reply(&msg, json!({"content":[{"type":"text","text":"done"}]})),
    ];
    sse(Body::from(
        frames
            .iter()
            .map(|v| format!("data: {v}\r\n\r\n"))
            .collect::<String>(),
    ))
}
#[tokio::test]
async fn http_sessions_json_sse_errors_and_cleanup() {
    let count = Arc::new(Counts::default());
    let deleted = count.clone();
    let url = listen(
        Router::new()
            .route(
                "/",
                post(modern).delete(move |h: HeaderMap| async move {
                    assert_eq!(h["mcp-session-id"], "s2");
                    deleted.deleted.fetch_add(1, Ordering::SeqCst);
                    StatusCode::NO_CONTENT
                }),
            )
            .route("/denied", post(|| async { StatusCode::UNAUTHORIZED }))
            .route(
                "/redirect",
                post(|| async { axum::response::Redirect::temporary("/") }),
            )
            .with_state(count.clone()),
    )
    .await;
    let m = manager();
    let id = m.change(|_| Ok(http(&url))).unwrap().input.id;
    until(|| !m.catalog().schemas.is_empty()).await;
    let stop = CancellationToken::new();
    let client = connection(&m, &id);
    let before = m.catalog();
    let grant = |catalog: &Catalog| {
        catalog.grant_key(std::path::Path::new("."), "mcp__http__echo", &json!({}))
    };
    let original = grant(&before).unwrap();
    let output = m
        .call(&before, "mcp__http__echo", &json!({}), &stop, false)
        .await;
    assert_eq!(output.output, "done");
    assert!(!m.available(&before, "mcp__http__echo"));
    assert!(grant(&before).is_none());
    until(|| grant(&m.catalog()).is_some()).await;
    assert_ne!(grant(&m.catalog()), Some(original));
    assert_eq!(count.init.load(Ordering::SeqCst), 2);
    assert_eq!(count.ready.load(Ordering::SeqCst), 2);
    assert_eq!(count.pong.load(Ordering::SeqCst), 1);
    for mode in ["bad", "slow", "break"] {
        let error = client
            .call(
                "echo",
                &json!({"mode":mode}),
                &stop,
                Duration::from_millis(300),
            )
            .await
            .unwrap_err();
        assert!(
            error.contains(match mode {
                "bad" => "идентификатор",
                "break" => "потеряно",
                _ => "истекло",
            }),
            "{error}"
        );
    }
    until(|| m.list().unwrap()[0].status == "reconnecting").await;
    assert!(m.catalog().schemas.is_empty());
    m.delete(&id).unwrap();
    until(|| count.deleted.load(Ordering::SeqCst) == 1).await;
    for (path, reason) in [("denied", "401"), ("redirect", "Перенаправление")] {
        let id = m
            .change(|_| Ok(http(&format!("{url}/{path}"))))
            .unwrap()
            .input
            .id;
        until(|| m.list().unwrap()[0].status == "reconnecting").await;
        assert!(
            m.list().unwrap()[0]
                .error
                .as_ref()
                .unwrap()
                .contains(reason)
        );
        m.delete(&id).unwrap();
    }
}

#[tokio::test]
async fn legacy_relative_endpoint_and_disconnect() {
    for status in [StatusCode::NOT_FOUND, StatusCode::METHOD_NOT_ALLOWED] {
        let (tx, rx) = tokio::sync::mpsc::channel::<String>(10);
        tx.send("event: endpoint\ndata: ./messages?session=1\n\n".into())
            .await
            .unwrap();
        let receiver = Arc::new(Mutex::new(Some(rx)));
        let get_events = get(move |headers: HeaderMap| async move {
            assert_eq!(headers["authorization"], "Bearer private-content");
            assert_eq!(headers["accept"], "text/event-stream");
            let rx = receiver.lock().unwrap().take().unwrap();
            let stream = futures_util::stream::unfold(rx, |mut rx| async move {
                let frame = rx.recv().await?;
                if frame == "exit" {
                    return None;
                }
                Some((Ok::<_, std::convert::Infallible>(frame), rx))
            });
            sse(Body::from_stream(stream))
        })
        .post(move || async move { status });
        let send = tx.clone();
        let post_msg = post(move |h: HeaderMap, Json(msg): Json<Value>| {
            let tx = send.clone();
            async move {
                assert_eq!(h["authorization"], "Bearer private-content");
                let value = match msg["method"].as_str() {
                    Some("initialize") => json!({"protocolVersion":"2024-11-05"}),
                    Some("tools/list") => tools(),
                    Some("tools/call") => json!({"structuredContent":{"legacy":true}}),
                    _ => return StatusCode::ACCEPTED,
                };
                tx.send(format!("event: message\ndata: {}\n\n", reply(&msg, value)))
                    .await
                    .unwrap();
                StatusCode::ACCEPTED
            }
        });
        let url = listen(
            Router::new()
                .route("/api/sse", get_events)
                .route("/api/messages", post_msg),
        )
        .await;
        let m = manager();
        m.change(|_| Ok(http(&format!("{url}/api/sse")))).unwrap();
        until(|| !m.catalog().schemas.is_empty()).await;
        let out = m
            .call(
                &m.catalog(),
                "mcp__http__echo",
                &json!({}),
                &CancellationToken::new(),
                false,
            )
            .await;
        assert_eq!(out.output, r#"{"legacy":true}"#);
        tx.send("exit".into()).await.unwrap();
        until(|| m.list().unwrap()[0].status == "reconnecting").await;
        assert!(m.catalog().schemas.is_empty());
    }
}

#[tokio::test]
async fn replacing_a_connecting_server_and_invalid_stdout() {
    if std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("Node unavailable, skipping stdio test");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut input = stdio();
    input.enabled = true;
    input.config.args.push(format!(
        "{}/tests/fixtures/mcp-stdio.mjs",
        env!("CARGO_MANIFEST_DIR")
    ));
    input.config.env.extend([
        pair("EVENTS", dir.path().join("events").to_str().unwrap()),
        pair("MODE", "hang"),
    ]);
    let m = manager();
    let mut saved = m.change(|_| Ok(input)).unwrap().input;
    let id = saved.id.clone();
    let old = connection(&m, &id);
    until(|| old.pending_count() == 1).await;
    assert_eq!(m.list().unwrap()[0].status, "connecting");
    saved.config.env.last_mut().unwrap().value = "bad".into();
    m.change(|_| Ok(saved)).unwrap();
    until(|| old.pending_count() == 0 && m.list().unwrap()[0].status == "reconnecting").await;
    assert!(old.stop.is_cancelled());
    assert!(
        m.list().unwrap()[0]
            .error
            .as_ref()
            .unwrap()
            .contains("JSON")
    );
    assert!(m.catalog().schemas.is_empty());
    m.delete(&id).unwrap();
    assert!(m.list().unwrap().is_empty());
}

#[tokio::test]
async fn http_limits_pages_and_rejects_foreign_legacy_endpoints() {
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let repeated = post(move |Json(msg): Json<Value>| {
        let n = calls.clone();
        async move {
            let result = match msg["method"].as_str() {
                Some("initialize") => json!({"protocolVersion":protocol::VERSION}),
                Some("tools/list") => {
                    let index = n.fetch_add(1, Ordering::SeqCst);
                    json!({"tools":[{"name":format!("page{index}")}],"nextCursor":"more"})
                }
                _ => return StatusCode::ACCEPTED.into_response(),
            };
            Json(reply(&msg, result)).into_response()
        }
    });
    let bad = get(|| async {
        sse(Body::from(
            "event: endpoint\ndata: https://example.invalid/messages\n\n",
        ))
    })
    .post(|| async { StatusCode::METHOD_NOT_ALLOWED });
    let url = listen(Router::new().route("/", repeated).route("/bad", bad)).await;
    let m = manager();
    let id = m.change(|_| Ok(http(&url))).unwrap().input.id;
    until(|| m.catalog().schemas.len() == 10).await;
    assert_eq!(count.load(Ordering::SeqCst), 10);
    assert!(
        m.list().unwrap()[0]
            .log
            .as_ref()
            .unwrap()
            .contains("предел")
    );
    m.delete(&id).unwrap();
    m.change(|_| Ok(http(&format!("{url}/bad")))).unwrap();
    until(|| m.list().unwrap()[0].status == "reconnecting").await;
    assert!(m.catalog().schemas.is_empty());
}

#[tokio::test]
async fn cancelled_renewal_does_not_leave_a_half_open_session() {
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let handler = post(move |headers: HeaderMap, Json(msg): Json<Value>| {
        let calls = calls.clone();
        async move {
            match msg["method"].as_str() {
                Some("initialize") => {
                    let n = calls.fetch_add(1, Ordering::SeqCst);
                    if n == 1 {
                        sleep(Duration::from_secs(5)).await;
                    }
                    (
                        [("mcp-session-id", format!("id{n}"))],
                        Json(reply(&msg, json!({"protocolVersion":protocol::VERSION}))),
                    )
                        .into_response()
                }
                Some("tools/list") => Json(reply(&msg, tools())).into_response(),
                Some("tools/call") if headers["mcp-session-id"] == "id0" => {
                    StatusCode::NOT_FOUND.into_response()
                }
                Some("tools/call") => Json(reply(
                    &msg,
                    json!({"content":[{"type":"text","text":"restored"}]}),
                ))
                .into_response(),
                _ => StatusCode::ACCEPTED.into_response(),
            }
        }
    });
    let url = listen(Router::new().route("/", handler)).await;
    let m = manager();
    m.change(|_| Ok(http(&url))).unwrap();
    until(|| !m.catalog().schemas.is_empty()).await;
    let c = m.catalog();
    let stop = CancellationToken::new();
    let args = json!({});
    let (out, ()) = tokio::join!(m.call(&c, "mcp__http__echo", &args, &stop, false), async {
        until(|| count.load(Ordering::SeqCst) == 2).await;
        stop.cancel();
    });
    assert_eq!(out.output, "Операция отменена");
    let out = m
        .call(
            &c,
            "mcp__http__echo",
            &args,
            &CancellationToken::new(),
            false,
        )
        .await;
    assert_eq!(out.output, "restored");
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn disabling_tools_is_persistent_and_invalidates_live_catalogs_without_restarting() {
    let count = Arc::new(Counts::default());
    let url = listen(
        Router::new()
            .route("/", post(modern))
            .with_state(count.clone()),
    )
    .await;
    let m = manager();
    let id = m.change(|_| Ok(http(&url))).unwrap().input.id;
    assert!(m.set_tool_enabled(&id, "echo", false).is_err());
    until(|| m.catalog().schemas.len() == 1).await;
    let old = m.catalog();
    let conn = connection(&m, &id);
    assert!(m.set_tool_enabled(&id, "unknown", false).is_err());
    m.set_tool_enabled(&id, "echo", false).unwrap();
    let view = m.set_tool_enabled(&id, "echo", false).unwrap();
    assert_eq!(view.tools_count, 0);
    assert_eq!(view.tools.len(), 1);
    assert_eq!(view.status, "ready");
    assert_eq!(
        serde_json::to_value(&view).unwrap()["disabledTools"],
        json!(["echo"])
    );
    assert!(m.catalog().schemas.is_empty());
    let out = m
        .call(
            &old,
            "mcp__http__echo",
            &json!({}),
            &CancellationToken::new(),
            false,
        )
        .await;
    assert!(out.error && out.output.contains("недоступен"));
    assert_eq!(
        m.0.db.mcp_load().unwrap()[0].input.config.disabled_tools,
        ["echo"]
    );
    assert_eq!(
        m.set_tool_enabled(&id, "echo", true).unwrap().tools_count,
        1
    );
    assert_eq!(m.catalog().schemas.len(), 1);
    assert!(Arc::ptr_eq(&conn, &connection(&m, &id)));
    assert_eq!(count.init.load(Ordering::SeqCst), 1);
    let mut updated = m.set_tool_enabled(&id, "echo", false).unwrap().input;
    updated.name = "renamed".into();
    m.change(|_| Ok(updated)).unwrap();
    until(|| m.list().unwrap()[0].status == "ready").await;
    assert_eq!(m.list().unwrap()[0].tools_count, 0);
    assert!(m.catalog().schemas.is_empty());
    assert_eq!(
        m.0.db.mcp_load().unwrap()[0].input.config.disabled_tools,
        ["echo"]
    );
    let old: Transport =
        serde_json::from_value(json!({"transport":"stdio","command":"node"})).unwrap();
    assert!(old.disabled_tools.is_empty());
}

#[tokio::test]
async fn import_converts_and_seals_values_and_preserves_existing_choices() {
    let m = manager();
    let mut existing = stdio();
    existing.config.disabled_tools = vec!["echo".into()];
    let id = m.change(|_| Ok(existing)).unwrap().input.id;
    let url = listen(
        Router::new()
            .route("/", post(modern))
            .with_state(Arc::new(Counts::default())),
    )
    .await;
    let doc = json!({"mcpServers":{
        " тест ":{"command":"replacement","type":"stdio","args":["a b"],"env":{"X":42,"F":false,"S":"private-env"}},
        "Remote":{"url":url,"type":"sse","headers":{"Authorization":"Bearer private-content","X":18,"F":true}}
    }});
    let result = m.import_json(&doc.to_string()).unwrap();
    assert_eq!(
        (result.imported, result.updated, result.errors.len()),
        (1, 1, 0)
    );
    until(|| m.catalog().schemas.len() == 1).await;
    let loaded = m.0.db.mcp_load().unwrap();
    assert_eq!(loaded.len(), 2);
    let local = &loaded.iter().find(|r| r.input.id == id).unwrap().input;
    assert!(!local.enabled);
    assert_eq!(local.config.disabled_tools, ["echo"]);
    assert_eq!(local.config.command, "replacement");
    assert_eq!(local.config.args, ["a b"]);
    for (key, value) in [("X", "42"), ("F", "false"), ("S", "private-env")] {
        assert!(
            local
                .config
                .env
                .iter()
                .any(|p| p.key == key && p.value == value)
        );
    }
    let remote = &loaded.iter().find(|r| r.input.id != id).unwrap().input;
    assert!(remote.enabled && remote.config.disabled_tools.is_empty());
    assert_eq!(remote.config.transport, "http");
    for (key, value) in [
        ("X", "18"),
        ("F", "true"),
        ("Authorization", "Bearer private-content"),
    ] {
        assert!(
            remote
                .config
                .headers
                .iter()
                .any(|p| p.key == key && p.value == value)
        );
    }
    let leaked: i64 =
        m.0.db
            .conn()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM mcp_servers WHERE config LIKE '%private-%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(leaked, 0);
    for kind in ["http", "streamable-http", "streamableHttp"] {
        let doc = json!({"servers":{"ТЕСТ":{"url":url,"type":kind,"extra":"ignored"}}});
        let result = m.import_json(&doc.to_string()).unwrap();
        assert_eq!((result.imported, result.updated), (0, 1));
        let state = m.0.state.lock().unwrap();
        let same = &state.servers[&id].input;
        assert!(!same.enabled && same.config.transport == "http" && same.config.env.is_empty());
        assert_eq!(same.config.disabled_tools, ["echo"]);
    }
}

#[tokio::test]
async fn import_isolates_bad_entries_and_keeps_first_duplicate_in_file_order() {
    let m = manager();
    let mut existing = stdio();
    existing.name = "ok".into();
    m.change(|_| Ok(existing)).unwrap();
    let result = m
        .import_json(
            r#"{"servers":{
        "cwd":{"cwd":"private","command":"example"},
        "both":{"command":"example","url":"https://example.org"},
        "a-name-that-is-much-too-long-to-be-a-server-name":{"command":"example"},
        "args":{"command":"example","args":[1]},
        "bad-env":{"command":"example","env":{"SECRET":null}},
        "bad-header":{"url":"https://example.org","headers":{"X":["private"]}},
        "wrong":{"command":"example","type":"sse"},
        " ":{},"bad":42,"none":{},"bad-url":{"url":"file:///private"},
        "ok":{"command":"first"},"OK":{"command":"second"},"ok":{"command":"third"}
    }}"#,
        )
        .unwrap();
    assert_eq!(
        (result.imported, result.updated, result.errors.len()),
        (0, 1, 13)
    );
    assert_eq!(m.list().unwrap()[0].input.config.command, "first");
    assert!(!serde_json::to_string(&result).unwrap().contains("private"));
    assert!(result.errors[0].error.contains("cwd"));
    let invalid = m
        .import_json(
            r#"{"mcpServers":{"bad":{"command":null}},"servers":{"ok":{"command":"ignored"}}}"#,
        )
        .unwrap();
    assert_eq!(
        (invalid.imported, invalid.updated, invalid.errors.len()),
        (0, 0, 1)
    );
    assert_eq!(m.list().unwrap()[0].input.config.command, "first");
}

#[test]
fn import_rejects_bad_envelopes_and_excessive_sizes() {
    let m = manager();
    for doc in [
        "{",
        "private",
        "[]",
        "{}",
        "null",
        r#"{"mcpServers":null,"servers":{}}"#,
        r#"{"servers":[]}"#,
    ] {
        assert!(
            !m.import_json(doc)
                .err()
                .unwrap()
                .to_string()
                .contains("private")
        );
    }
    assert!(m.import_json(&"я".repeat(524289)).is_err());
    let entries = (0..101)
        .map(|i| format!(r#""{i}":{{}}"#))
        .collect::<Vec<_>>()
        .join(",");
    assert!(
        m.import_json(&format!(r#"{{"servers":{{{entries}}}}}"#))
            .is_err()
    );
    assert!(m.list().unwrap().is_empty());
}

fn retry_manager(delay: Duration) -> Manager {
    Manager::with_delays(
        Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap(),
        [delay; 5],
    )
    .unwrap()
}

async fn flaky_server(failures: usize) -> (String, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let lists = Arc::new(AtomicUsize::new(0));
    let handler = post(move |Json(msg): Json<Value>| {
        let calls = calls.clone();
        let lists = lists.clone();
        async move {
            match msg["method"].as_str() {
                Some("initialize") => {
                    if calls.fetch_add(1, Ordering::SeqCst) < failures {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    Json(reply(&msg, json!({"protocolVersion":protocol::VERSION}))).into_response()
                }
                Some("tools/list") if lists.fetch_add(1,Ordering::SeqCst)==1 =>
                    Json(json!({"jsonrpc":"2.0","id":msg["id"],"error":{"code":-32000,"message":"refresh: Bearer private-content"}})).into_response(),
                Some("tools/list") => Json(reply(&msg, tools())).into_response(),
                _ => StatusCode::ACCEPTED.into_response(),
            }
        }
    });
    (listen(Router::new().route("/", handler)).await, count)
}

#[tokio::test]
async fn retries_initial_failure_and_refresh_error_with_new_clients() {
    let (url, count) = flaky_server(2).await;
    let m = retry_manager(Duration::from_millis(160));
    let id = m.change(|_| Ok(http(&url))).unwrap().input.id;
    let old = connection(&m, &id);
    until(|| m.list().unwrap()[0].status == "reconnecting").await;
    assert!(m.list().unwrap()[0].error.as_ref().unwrap().contains("503"));
    assert!(m.catalog().schemas.is_empty());
    until(|| m.list().unwrap()[0].status == "ready").await;
    let current = connection(&m, &id);
    assert!(!Arc::ptr_eq(&old, &current));
    assert_eq!(count.load(Ordering::SeqCst), 3);
    assert!(m.list().unwrap()[0].error.is_none());
    let cat = m.catalog();
    current
        .incoming(json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}))
        .unwrap();
    until(|| m.list().unwrap()[0].status == "reconnecting").await;
    assert!(
        m.list().unwrap()[0]
            .error
            .as_ref()
            .unwrap()
            .contains("refresh")
    );
    assert!(
        !m.list().unwrap()[0]
            .error
            .as_ref()
            .unwrap()
            .contains("private-content")
    );
    assert!(!m.available(&cat, "mcp__http__echo"));
    until(|| m.catalog().schemas.len() == 1).await;
    assert_eq!(count.load(Ordering::SeqCst), 4);
    assert!(!m.available(&cat, "mcp__http__echo"));
}

#[tokio::test]
async fn disabling_deleting_replacing_and_shutdown_cancel_backoff() {
    for mode in ["disable", "delete", "replace", "shutdown"] {
        let (url, count) = flaky_server(usize::MAX).await;
        let m = retry_manager(Duration::from_millis(200));
        let input = m.change(|_| Ok(http(&url))).unwrap().input;
        until(|| m.list().unwrap()[0].status == "reconnecting").await;
        let old = Arc::downgrade(&connection(&m, &input.id));
        match mode {
            "disable" => {
                m.toggle(&input.id, Some(false)).unwrap();
                assert!(m.toggle(&input.id, None).is_err());
            }
            "delete" => m.delete(&input.id).unwrap(),
            "replace" => {
                let (new_url, _) = flaky_server(0).await;
                let mut new = input;
                new.config.url = new_url;
                m.change(|_| Ok(new)).unwrap();
                until(|| m.list().unwrap()[0].status == "ready").await;
            }
            _ => m.shutdown(),
        }
        until(|| old.upgrade().is_none()).await;
        sleep(Duration::from_millis(260)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1, "{mode}");
    }
}

#[tokio::test]
async fn manual_reconnect_interrupts_backoff() {
    let (url, count) = flaky_server(1).await;
    let m = retry_manager(Duration::from_secs(60));
    let id = m.change(|_| Ok(http(&url))).unwrap().input.id;
    until(|| m.list().unwrap()[0].status == "reconnecting").await;
    m.toggle(&id, None).unwrap();
    until(|| m.list().unwrap()[0].status == "ready").await;
    assert_eq!(count.load(Ordering::SeqCst), 2);
}
