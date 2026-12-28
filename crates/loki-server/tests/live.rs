//! What an open dashboard is told while it is open: changes, service health and pins.
use axum::{
    Router,
    body::{Body, BodyDataStream, to_bytes},
    http::{Request, StatusCode, header},
    routing::get,
};
use futures_util::StreamExt;
use loki_server::{State, auth, health, web};
use serde_json::{Value, json};
use std::time::Duration;
use tower::ServiceExt;

async fn fixture() -> (tempfile::TempDir, State) {
    let folder = tempfile::tempdir().unwrap();
    let state = State::open(folder.path().to_owned(), "127.0.0.1:7070".parse().unwrap())
        .await
        .unwrap();
    for (id, owner) in [("owner", true), ("alice", false)] {
        sqlx::query("INSERT INTO users(id,username,display_name,password,owner,status,created) VALUES(?1,?1,?1,'x',?2,'approved',1)")
            .bind(id).bind(owner).execute(&state.0.db).await.unwrap();
    }
    (folder, state)
}

async fn route(state: &State, id: &str, visibility: &str, upstream: &str) {
    sqlx::query("INSERT INTO resources(id,kind,name,visibility) VALUES(?1,'route',?1,?2)")
        .bind(id)
        .bind(visibility)
        .execute(&state.0.db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO routes(id,hostname,upstream,enabled) VALUES(?1,?1||'.test',?2,1)")
        .bind(id)
        .bind(upstream)
        .execute(&state.0.db)
        .await
        .unwrap();
}

struct Browser {
    app: Router,
    cookie: String,
    csrf: String,
}
impl Browser {
    async fn new(state: &State, user: &str) -> Self {
        let (raw, csrf) = auth::new_session(state, Some((user, 0)), "test")
            .await
            .unwrap();
        Self {
            app: web::router(state.clone()),
            cookie: format!("loki_session={raw}"),
            csrf,
        }
    }
    async fn send(&self, method: &str, path: &str, body: Value) -> axum::response::Response {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "127.0.0.1:7070")
            .header(header::COOKIE, &self.cookie)
            .header("x-csrf-token", &self.csrf)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.app.clone().oneshot(request).await.unwrap()
    }
    async fn state(&self) -> Value {
        let response = self.send("GET", "/api/state", Value::Null).await;
        assert_eq!(response.status(), StatusCode::OK);
        serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap()
    }
    async fn act(&self, action: &str, id: &str, data: Value) {
        let body = json!({"action":action,"id":id,"data":data});
        let response = self.send("POST", "/api/action", body).await;
        assert_eq!(response.status(), StatusCode::OK, "{action}");
    }
    async fn follow(&self) -> BodyDataStream {
        let response = self.send("GET", "/api/events", Value::Null).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/event-stream"
        );
        response.into_body().into_data_stream()
    }
}
async fn event(stream: &mut BodyDataStream) -> Option<String> {
    let chunk = tokio::time::timeout(Duration::from_secs(3), stream.next()).await;
    Some(String::from_utf8(chunk.ok()??.unwrap().to_vec()).unwrap())
}

#[tokio::test]
async fn people_hear_only_about_what_they_can_see() {
    let (_folder, state) = fixture().await;
    route(&state, "private", "restricted", "http://127.0.0.1:1").await;
    let owner = Browser::new(&state, "owner").await;
    let alice = Browser::new(&state, "alice").await;
    let mut for_owner = owner.follow().await;
    let mut for_alice = alice.follow().await;
    // Each stream starts with what is true now, so a page that slept can catch up.
    let first = event(&mut for_alice).await.unwrap();
    let rev = alice.state().await["rev"].as_str().unwrap().to_owned();
    assert!(first.contains(&rev), "{first}");
    assert!(event(&mut for_owner).await.is_some());

    sqlx::query("UPDATE resources SET name='Renamed' WHERE id='private'")
        .execute(&state.0.db)
        .await
        .unwrap();
    state.changed();
    assert!(
        event(&mut for_owner)
            .await
            .unwrap()
            .contains("event: state")
    );
    assert_eq!(event(&mut for_alice).await, None);

    owner
        .act(
            "resource-access",
            "private",
            json!({"visibility":"members","grants":[]}),
        )
        .await;
    let told = event(&mut for_alice).await.unwrap();
    assert!(told.contains("event: state"), "{told}");
    // Only a fingerprint travels, never what changed.
    assert!(!told.contains("Renamed"), "{told}");
}

#[tokio::test]
async fn a_stream_ends_with_its_session_and_needs_one() {
    let (_folder, state) = fixture().await;
    let alice = Browser::new(&state, "alice").await;
    let mut stream = alice.follow().await;
    assert!(event(&mut stream).await.is_some());
    sqlx::query("DELETE FROM sessions")
        .execute(&state.0.db)
        .await
        .unwrap();
    state.changed();
    assert!(event(&mut stream).await.unwrap().contains("event: ended"));
    assert!(stream.next().await.is_none());
    let refused = alice.send("GET", "/api/events", Value::Null).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn open_pages_do_not_hold_up_a_shutdown() {
    let (_folder, state) = fixture().await;
    let alice = Browser::new(&state, "alice").await;
    let mut stream = alice.follow().await;
    assert!(event(&mut stream).await.is_some());
    // What the server does when it is asked to stop.
    state
        .0
        .maintenance
        .store(true, std::sync::atomic::Ordering::SeqCst);
    state.wake_sync();
    let end = tokio::time::timeout(Duration::from_secs(3), stream.next()).await;
    assert!(end.expect("the stream should close").is_none());
}

#[tokio::test]
async fn the_fingerprint_holds_still_while_nothing_changes() {
    let (_folder, state) = fixture().await;
    route(&state, "media", "members", "http://127.0.0.1:1").await;
    let owner = Browser::new(&state, "owner").await;
    let before = owner.state().await["rev"].clone();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(owner.state().await["rev"], before);
}

#[tokio::test]
async fn health_says_whether_a_service_answers() {
    let (_folder, state) = fixture().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up = format!("http://{}", listener.local_addr().unwrap());
    let service = Router::new()
        // Needing a sign-in still means that it is running.
        .route("/", get(|| async { StatusCode::UNAUTHORIZED }))
        .route(
            "/broken",
            get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, service).await });
    route(&state, "up", "members", &up).await;
    route(&state, "failing", "members", &format!("{up}/broken")).await;
    route(&state, "off", "members", "http://127.0.0.1:1").await;
    sqlx::query("UPDATE routes SET enabled=0 WHERE id='off'")
        .execute(&state.0.db)
        .await
        .unwrap();
    let alice = Browser::new(&state, "alice").await;
    let status = |state: &Value, id: &str| {
        let all = state["resources"].as_array().unwrap();
        all.iter().find(|r| r["id"] == id).unwrap()["health"].clone()
    };
    assert_eq!(status(&alice.state().await, "up"), Value::Null);

    let client = health::client();
    health::check(&state, &client).await;
    let seen = alice.state().await;
    assert_eq!(status(&seen, "up"), json!({"status":"up"}));
    assert_eq!(status(&seen, "failing"), json!({"status":"failing"}));
    assert_eq!(status(&seen, "off"), Value::Null);
    // Where a service really runs stays with the owner.
    assert!(!seen.to_string().contains(&up), "{seen}");

    server.abort();
    let _ = server.await;
    let client = health::client();
    health::check(&state, &client).await;
    let down = status(&alice.state().await, "up");
    assert_eq!(down["status"], "down");
    assert!(down["responded"].as_i64().unwrap() > 0, "{down}");
}

#[tokio::test]
async fn pins_keep_their_order_and_belong_to_one_person() {
    let (_folder, state) = fixture().await;
    for (id, visibility) in [
        ("one", "members"),
        ("two", "members"),
        ("hidden", "restricted"),
    ] {
        route(&state, id, visibility, "http://127.0.0.1:1").await;
    }
    let owner = Browser::new(&state, "owner").await;
    let alice = Browser::new(&state, "alice").await;
    alice
        .act(
            "pins",
            "",
            json!({"pins":["two","hidden","one","two","nonsense"]}),
        )
        .await;
    assert_eq!(alice.state().await["pins"], json!(["two", "one"]));
    assert_eq!(owner.state().await["pins"], json!([]));
    alice.act("pins", "", json!({"pins":["one"]})).await;
    assert_eq!(alice.state().await["pins"], json!(["one"]));
    let many: Vec<String> = (0..61).map(|n| n.to_string()).collect();
    let body = json!({"action":"pins","id":"","data":{"pins":many}});
    let refused = alice.send("POST", "/api/action", body).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
}
