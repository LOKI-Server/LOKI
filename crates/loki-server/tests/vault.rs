//! The key vault: who may read it, how it is stored, and that backups can open it.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use loki_server::{State, auth, storage, web};
use serde_json::{Value, json};
use tower::ServiceExt;

const PASSWORD: &str = "test password for LOKI";
const VALUE: &str = "hunter2-ünïcode\nkey password: second line";

async fn fixture(folder: &std::path::Path) -> State {
    let state = State::open(folder.to_owned(), "127.0.0.1:7070".parse().unwrap())
        .await
        .unwrap();
    let password = auth::hash(&state, PASSWORD.into()).await.unwrap();
    for (id, owner) in [("owner", true), ("alice", false), ("bob", false)] {
        sqlx::query("INSERT INTO users(id,username,display_name,email,password,owner,status,created) VALUES(?1,?1,?1,?2,?3,?4,'approved',1)")
            .bind(id).bind(format!("{id}@example.test")).bind(&password).bind(owner).execute(&state.0.db).await.unwrap();
    }
    state
}

/// A signed-in browser or device.
struct Client {
    app: Router,
    base: &'static str,
    headers: Vec<(&'static str, String)>,
}
impl Client {
    async fn browser(state: &State, user: &str) -> Self {
        let (raw, csrf) = auth::new_session(state, Some((user, 0)), "test")
            .await
            .unwrap();
        Self {
            app: web::router(state.clone()),
            base: "/api/vault",
            headers: vec![
                ("cookie", format!("loki_session={raw}")),
                ("x-csrf-token", csrf),
            ],
        }
    }
    async fn device(state: &State, user: &str) -> Self {
        let mut client = Self {
            app: web::router(state.clone()),
            base: "/vault/v1",
            headers: vec![],
        };
        let body = json!({"username":user,"password":PASSWORD,"name":"PC","platform":"desktop"});
        let (status, body) = client
            .send("POST", "/auth/v1/login", body.to_string())
            .await;
        assert_eq!(status, StatusCode::OK);
        let token = serde_json::from_slice::<Value>(&body).unwrap()["token"]
            .as_str()
            .unwrap()
            .to_string();
        client.headers = vec![("authorization", format!("Bearer {token}"))];
        client
    }
    async fn send(&self, method: &str, path: &str, body: impl Into<Body>) -> (StatusCode, Vec<u8>) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "127.0.0.1:7070")
            .header(header::CONTENT_TYPE, "application/json");
        for (name, value) in &self.headers {
            request = request.header(*name, value);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(body.into()).unwrap())
            .await
            .unwrap();
        if response.status().is_success() && path.starts_with(self.base) {
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
        let status = response.status();
        let body = to_bytes(response.into_body(), 16 << 20).await.unwrap();
        (status, body.to_vec())
    }
    async fn json(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let (status, body) = self
            .send(method, &format!("{}{path}", self.base), body.to_string())
            .await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }
}

/// Adds an entry with a keystore attached; returns both ids.
async fn keystore(client: &Client) -> (String, String) {
    let (status, entry) = client
        .json(
            "POST",
            "/entries",
            json!({"name":"Release keystore","value":VALUE}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    let id = entry["id"].as_str().unwrap().to_string();
    let path = format!("{}/entries/{id}/files?name=my%20app.jks", client.base);
    let (status, body) = client
        .send("POST", &path, b"\0keystore bytes".to_vec())
        .await;
    assert_eq!(status, StatusCode::OK);
    let file = serde_json::from_slice::<Value>(&body).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    (id, file)
}

#[tokio::test]
async fn entries_and_files_are_added_read_changed_and_removed() {
    let folder = tempfile::tempdir().unwrap();
    let state = fixture(folder.path()).await;
    let alice = Client::browser(&state, "alice").await;
    let (id, file) = keystore(&alice).await;
    let entry_path = format!("/entries/{id}");

    let (_, list) = alice.json("GET", "/entries", Value::Null).await;
    assert_eq!(list["entries"][0]["name"], "Release keystore");
    assert_eq!(list["entries"][0]["files"][0]["name"], "my app.jks");
    assert!(
        !list.to_string().contains("hunter2"),
        "lists carry no values"
    );
    let (_, entry) = alice.json("GET", &entry_path, Value::Null).await;
    assert_eq!(entry["value"], VALUE);
    let file_path = format!("/api/vault/entries/{id}/files/{file}");
    assert_eq!(
        alice.send("GET", &file_path, "").await,
        (StatusCode::OK, b"\0keystore bytes".to_vec())
    );

    // Names are unique without regard to case, and a rename keeps the value.
    let (status, _) = alice
        .json("POST", "/entries", json!({"name":"release KEYSTORE"}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = alice
        .json("PUT", &entry_path, json!({"name":"Signing"}))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, entry) = alice.json("GET", &entry_path, Value::Null).await;
    assert_eq!(
        (&entry["name"], &entry["value"]),
        (&json!("Signing"), &json!(VALUE))
    );

    // The same file name replaces the file.
    let attach = |name: &str| format!("/api/vault/entries/{id}/files?name={name}");
    let (status, _) = alice
        .send("POST", &attach("my%20app.jks"), b"new".to_vec())
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, entry) = alice.json("GET", &entry_path, Value::Null).await;
    assert_eq!(entry["files"].as_array().unwrap().len(), 1);
    assert_eq!(entry["files"][0]["size"], 3);
    assert_eq!(
        alice.send("GET", &file_path, "").await.0,
        StatusCode::NOT_FOUND
    );

    for name in ["..%2Fup", "a%5Cb", "..", ""] {
        let (status, _) = alice.send("POST", &attach(name), b"x".to_vec()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}");
    }
    let (status, body) = alice
        .send("POST", &attach("big"), vec![0; 5 * 1024 * 1024 + 1])
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(String::from_utf8(body).unwrap().contains("5 MB"));
    let (status, _) = alice
        .json("PUT", &entry_path, json!({"value":"x".repeat(65537)}))
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    let (status, _) = alice.json("DELETE", &entry_path, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM vault_files")
        .fetch_one(&state.0.db)
        .await
        .unwrap();
    assert_eq!(left, 0);
    state.0.db.close().await;
}

#[tokio::test]
async fn nobody_else_reaches_an_entry_not_even_through_the_api_as_the_server_owner() {
    let folder = tempfile::tempdir().unwrap();
    let state = fixture(folder.path()).await;
    let alice = Client::browser(&state, "alice").await;
    let (id, file) = keystore(&alice).await;
    for name in ["bob", "owner"] {
        let other = Client::browser(&state, name).await;
        let (_, list) = other.json("GET", "/entries", Value::Null).await;
        assert_eq!(list["entries"], json!([]));
        for (method, path, body) in [
            ("GET", format!("/entries/{id}"), Value::Null),
            ("PUT", format!("/entries/{id}"), json!({"value":"changed"})),
            ("DELETE", format!("/entries/{id}"), Value::Null),
            ("POST", format!("/entries/{id}/files?name=a"), Value::Null),
            ("GET", format!("/entries/{id}/files/{file}"), Value::Null),
            ("DELETE", format!("/entries/{id}/files/{file}"), Value::Null),
        ] {
            let (status, _) = other.json(method, &path, body).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{name} {method} {path}");
        }
    }
    let (_, entry) = alice
        .json("GET", &format!("/entries/{id}"), Value::Null)
        .await;
    assert_eq!(entry["value"], VALUE);
    state.0.db.close().await;
}

#[tokio::test]
async fn a_device_needs_the_password_once_and_loses_access_when_locked() {
    let folder = tempfile::tempdir().unwrap();
    let state = fixture(folder.path()).await;
    let browser = Client::browser(&state, "alice").await;
    let (id, _) = keystore(&browser).await;
    let device = Client::device(&state, "alice").await;

    let (status, body) = device.json("GET", "/entries", Value::Null).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::FORBIDDEN, &json!("vault_locked"))
    );
    let (status, _) = device
        .json("POST", "/unlock", json!({"current_password":"wrong"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        device.json("GET", "/entries", Value::Null).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, _) = device
        .json("POST", "/unlock", json!({"current_password":PASSWORD}))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, entry) = device
        .json("GET", &format!("/entries/{id}"), Value::Null)
        .await;
    assert_eq!(entry["value"], VALUE);
    // Another device of the same account is still locked.
    let other = Client::device(&state, "alice").await;
    assert_eq!(
        other.json("GET", "/entries", Value::Null).await.0,
        StatusCode::FORBIDDEN
    );
    device.json("DELETE", "/unlock", Value::Null).await;
    assert_eq!(
        device.json("GET", "/entries", Value::Null).await.0,
        StatusCode::FORBIDDEN
    );

    // Browser sessions stay under /api, where changes need the CSRF token.
    let (status, _) = browser.send("GET", "/vault/v1/entries", "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let mut forged = Client::browser(&state, "alice").await;
    forged.headers.pop();
    let (status, _) = forged.json("POST", "/entries", json!({"name":"x"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut anonymous = Client::browser(&state, "alice").await;
    anonymous.headers.clear();
    let (status, _) = anonymous.json("GET", "/entries", Value::Null).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    state.0.db.close().await;
}

#[tokio::test]
async fn values_are_sealed_in_the_database_and_open_after_a_restore() {
    let folder = tempfile::tempdir().unwrap();
    let state = fixture(folder.path()).await;
    let alice = Client::browser(&state, "alice").await;
    let (id, file) = keystore(&alice).await;
    let (_, entry) = alice
        .json("POST", "/entries", json!({"name":"Other","value":"other"}))
        .await;
    let other = entry["id"].as_str().unwrap().to_string();
    let backup = web::snapshot(&state, true).await.unwrap();

    // Neither the value nor the file contents are readable in the database files.
    for name in ["loki.db", "loki.db-wal"] {
        let bytes = std::fs::read(folder.path().join(name)).unwrap_or_default();
        for needle in ["hunter2", "keystore bytes"] {
            assert!(
                !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
                "{needle} in {name}"
            );
        }
    }
    // Sealed bytes are bound to their entry.
    sqlx::query(
        "UPDATE vault_entries SET sealed=(SELECT sealed FROM vault_entries WHERE id=?) WHERE id=?",
    )
    .bind(&id)
    .bind(&other)
    .execute(&state.0.db)
    .await
    .unwrap();
    let (status, _) = alice
        .json("GET", &format!("/entries/{other}"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);

    let restored = tempfile::tempdir().unwrap();
    storage::restore(&folder.path().join("backups").join(backup), restored.path())
        .await
        .unwrap();
    state.0.db.close().await;
    let state = State::open(
        restored.path().to_owned(),
        "127.0.0.1:7070".parse().unwrap(),
    )
    .await
    .unwrap();
    let alice = Client::browser(&state, "alice").await;
    let (_, entry) = alice
        .json("GET", &format!("/entries/{id}"), Value::Null)
        .await;
    assert_eq!(entry["value"], VALUE);
    let (_, body) = alice
        .send("GET", &format!("/api/vault/entries/{id}/files/{file}"), "")
        .await;
    assert_eq!(body, b"\0keystore bytes");
    state.0.db.close().await;
}
