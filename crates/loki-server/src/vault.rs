//! Key vault: each account's own passwords, access tokens and key files.
//!
//! An entry is a name and a value, and may carry files such as a keystore.
//! Values and file contents are sealed with the installation key in `vault.key`
//! before they reach the database; names, sizes and dates are not. This protects
//! a copied database, not one copied together with its key: whoever runs the
//! server holds both.
//!
//! The dashboard uses `/api/vault` with the browser session. Native clients use
//! `/vault/v1` with their device token, and only after the account's password
//! has been entered for that device: older sign-ins for syncing or repositories
//! do not gain anyone's passwords.

use crate::{Error, Result, State, auth, auth::User, devices, sync::valid_name, web::account};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, FromRequestParts, Path, Query, State as ExtractState,
        rejection::BytesRejection,
    },
    http::{HeaderMap, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_VALUE: usize = 64 * 1024;
const MAX_FILE: usize = 5 * 1024 * 1024;
/// Values and files together, for one account.
const MAX_TOTAL: i64 = 100 * 1024 * 1024;
const MAX_ENTRIES: i64 = 2000;
const API: &str = "/vault/v1";

pub(crate) fn router() -> Router<State> {
    let mut router = Router::new()
        .route(API, get(discovery))
        .route("/vault/v1/unlock", post(unlock).delete(lock));
    for base in [API, "/api/vault"] {
        router = router
            .route(&format!("{base}/entries"), get(list).post(create))
            .route(
                &format!("{base}/entries/{{id}}"),
                get(read).put(update).delete(remove),
            )
            .route(
                &format!("{base}/entries/{{id}}/files"),
                post(attach).layer(DefaultBodyLimit::max(MAX_FILE)),
            )
            .route(
                &format!("{base}/entries/{{id}}/files/{{file}}"),
                get(download).merge(delete(detach)),
            );
    }
    router
}

/// The key that seals every vault on this installation.
pub(crate) fn key(data: &std::path::Path) -> anyhow::Result<LessSafeKey> {
    let path = data.join("vault.key");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut bytes = vec![0; 32];
            rand::fill(&mut bytes[..]);
            crate::platform::write_private(&path, &bytes)?;
            bytes
        }
        Err(e) => return Err(e.into()),
    };
    let key = UnboundKey::new(&AES_256_GCM, &bytes)
        .map_err(|_| anyhow::anyhow!("The key vault key in vault.key is not 32 bytes."))?;
    Ok(LessSafeKey::new(key))
}

/// Seals `plain` for one place (`context`), so sealed bytes moved to another
/// entry or account do not open.
fn seal(state: &State, context: &str, plain: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0; NONCE_LEN];
    rand::fill(&mut nonce);
    let mut body = plain.to_vec();
    state
        .0
        .vault_key
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(context.as_bytes()),
            &mut body,
        )
        .map_err(|_| anyhow::anyhow!("could not seal a vault value"))?;
    let mut sealed = nonce.to_vec();
    sealed.append(&mut body);
    Ok(sealed)
}

fn open(state: &State, context: &str, sealed: &[u8]) -> Result<Vec<u8>> {
    let unreadable = || {
        Error::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "This vault entry can't be opened. The server's vault.key may have been replaced; restore the original from a backup.",
        )
    };
    let (nonce, body) = sealed
        .split_first_chunk::<NONCE_LEN>()
        .ok_or_else(unreadable)?;
    let mut body = body.to_vec();
    let length = state
        .0
        .vault_key
        .open_in_place(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from(context.as_bytes()),
            &mut body,
        )
        .map_err(|_| unreadable())?
        .len();
    body.truncate(length);
    Ok(body)
}

fn value_context(user: &str, entry: &str) -> String {
    format!("value/{user}/{entry}")
}
fn file_context(user: &str, entry: &str, file: &str) -> String {
    format!("file/{user}/{entry}/{file}")
}

/// The account whose vault a request may use.
struct Vault(User);
impl FromRequestParts<State> for Vault {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, state: &State) -> Result<Self> {
        // Browser sessions only work under /api, where the CSRF check runs.
        if !parts.uri.path().starts_with("/vault/") {
            let context = auth::context(state, &parts.headers).await?;
            return Ok(Self(context.approved()?.clone()));
        }
        let caller = devices::caller(state, &parts.headers).await?;
        let unlocked: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM vault_devices WHERE device_id=?)")
                .bind(&caller.device)
                .fetch_one(&state.0.db)
                .await?;
        if !unlocked {
            return Err(Error::coded(
                StatusCode::FORBIDDEN,
                "vault_locked",
                "Enter your password to open the key vault on this device.",
            ));
        }
        Ok(Self(caller.user))
    }
}

async fn discovery() -> Json<Value> {
    Json(
        json!({"protocol":1,"max_value_bytes":MAX_VALUE,"max_file_bytes":MAX_FILE,"max_total_bytes":MAX_TOTAL}),
    )
}

async fn unlock(
    ExtractState(state): ExtractState<State>,
    Extension(ip): Extension<auth::ClientIp>,
    headers: HeaderMap,
    Json(proof): Json<account::Proof>,
) -> Result<Json<Value>> {
    let caller = devices::caller(&state, &headers).await?;
    // Shares the sign-in limits, so a stolen device token adds no extra guesses.
    auth::login_rate(&state, &caller.user.username, &ip).await?;
    proof.check(&state, &caller.user).await?;
    sqlx::query("INSERT OR IGNORE INTO vault_devices(device_id,created) VALUES(?,?)")
        .bind(&caller.device)
        .bind(auth::now())
        .execute(&state.0.db)
        .await?;
    state
        .audit(&caller.user.id, "vault-device-unlocked", &caller.device)
        .await?;
    Ok(Json(json!({"ok":true})))
}

async fn lock(ExtractState(state): ExtractState<State>, headers: HeaderMap) -> Result<Json<Value>> {
    let caller = devices::caller(&state, &headers).await?;
    sqlx::query("DELETE FROM vault_devices WHERE device_id=?")
        .bind(&caller.device)
        .execute(&state.0.db)
        .await?;
    Ok(Json(json!({"ok":true})))
}

type EntryRow = (String, String, i64, i64);
type FileRow = (String, String, String, i64);

fn describe((id, name, created, updated): EntryRow, files: &[FileRow]) -> Value {
    let files: Vec<Value> = files
        .iter()
        .filter(|(_, entry, _, _)| *entry == id)
        .map(|(id, _, name, size)| json!({"id":id,"name":name,"size":size}))
        .collect();
    json!({"id":id,"name":name,"created":created,"updated":updated,"files":files})
}

/// Names and attached files only; values are sent one entry at a time.
async fn list(ExtractState(state): ExtractState<State>, vault: Vault) -> Result<Json<Value>> {
    let entries: Vec<EntryRow> = sqlx::query_as(
        "SELECT id,name,created,updated FROM vault_entries WHERE user_id=? ORDER BY name COLLATE NOCASE",
    )
    .bind(&vault.0.id)
    .fetch_all(&state.0.db)
    .await?;
    let files: Vec<FileRow> = sqlx::query_as(
        "SELECT f.id,f.entry_id,f.name,f.size FROM vault_files f JOIN vault_entries e ON e.id=f.entry_id WHERE e.user_id=? ORDER BY f.name COLLATE NOCASE",
    )
    .bind(&vault.0.id)
    .fetch_all(&state.0.db)
    .await?;
    let entries: Vec<Value> = entries.into_iter().map(|e| describe(e, &files)).collect();
    Ok(Json(json!({"entries":entries})))
}

async fn read(
    ExtractState(state): ExtractState<State>,
    vault: Vault,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let (name, created, updated, sealed): (String, i64, i64, Vec<u8>) = sqlx::query_as(
        "SELECT name,created,updated,sealed FROM vault_entries WHERE id=? AND user_id=?",
    )
    .bind(&id)
    .bind(&vault.0.id)
    .fetch_optional(&state.0.db)
    .await?
    .ok_or_else(Error::not_found)?;
    let files: Vec<FileRow> = sqlx::query_as(
        "SELECT id,entry_id,name,size FROM vault_files WHERE entry_id=? ORDER BY name COLLATE NOCASE",
    )
    .bind(&id)
    .fetch_all(&state.0.db)
    .await?;
    let value = open(&state, &value_context(&vault.0.id, &id), &sealed)?;
    let mut entry = describe((id, name, created, updated), &files);
    entry["value"] = json!(String::from_utf8(value)?);
    Ok(Json(entry))
}

fn checked_value(value: &str) -> Result<()> {
    if value.len() > MAX_VALUE {
        return Err(Error::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Values can be up to 64 KB. Attach larger content as a file.",
        ));
    }
    Ok(())
}

/// Refuses to go over the account's room once a change is in place. The caller
/// rolls back on error, so this counts exactly what would be stored.
async fn check_room(tx: &mut sqlx::SqliteConnection, user: &str) -> Result<()> {
    let (entries, bytes): (i64, i64) = sqlx::query_as(
        "SELECT count(*),coalesce(sum(length(sealed)),0)+(SELECT coalesce(sum(f.size),0) FROM vault_files f JOIN vault_entries o ON o.id=f.entry_id WHERE o.user_id=?1) FROM vault_entries WHERE user_id=?1",
    )
    .bind(user)
    .fetch_one(tx)
    .await?;
    if entries > MAX_ENTRIES || bytes > MAX_TOTAL {
        return Err(Error::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Your key vault is full. It holds up to 2,000 entries and 100 MB.",
        ));
    }
    Ok(())
}

fn name_taken(error: sqlx::Error) -> Error {
    match &error {
        sqlx::Error::Database(e) if e.is_unique_violation() => Error::new(
            StatusCode::CONFLICT,
            "Your key vault already has an entry with that name.",
        ),
        _ => error.into(),
    }
}

#[derive(Deserialize)]
struct NewEntry {
    name: String,
    #[serde(default)]
    value: String,
}
async fn create(
    ExtractState(state): ExtractState<State>,
    vault: Vault,
    Json(input): Json<NewEntry>,
) -> Result<Json<Value>> {
    let (user, id) = (&vault.0.id, auth::id());
    let name = valid_name(&input.name, 200)?;
    checked_value(&input.value)?;
    let sealed = seal(&state, &value_context(user, &id), input.value.as_bytes())?;
    let mut tx = state.0.db.begin().await?;
    sqlx::query(
        "INSERT INTO vault_entries(id,user_id,name,sealed,created,updated) VALUES(?1,?2,?3,?4,?5,?5)",
    )
    .bind(&id)
    .bind(user)
    .bind(name)
    .bind(sealed)
    .bind(auth::now())
    .execute(&mut *tx)
    .await
    .map_err(name_taken)?;
    check_room(&mut tx, user).await?;
    tx.commit().await?;
    Ok(Json(json!({"id":id})))
}

#[derive(Deserialize)]
struct Change {
    name: Option<String>,
    value: Option<String>,
}
async fn update(
    ExtractState(state): ExtractState<State>,
    vault: Vault,
    Path(id): Path<String>,
    Json(input): Json<Change>,
) -> Result<Json<Value>> {
    let user = &vault.0.id;
    let name = input
        .name
        .as_deref()
        .map(|n| valid_name(n, 200))
        .transpose()?;
    let sealed = match &input.value {
        Some(value) => {
            checked_value(value)?;
            Some(seal(&state, &value_context(user, &id), value.as_bytes())?)
        }
        None => None,
    };
    let mut tx = state.0.db.begin().await?;
    let changed = sqlx::query(
        "UPDATE vault_entries SET name=coalesce(?,name),sealed=coalesce(?,sealed),updated=? WHERE id=? AND user_id=?",
    )
    .bind(name)
    .bind(sealed)
    .bind(auth::now())
    .bind(&id)
    .bind(user)
    .execute(&mut *tx)
    .await
    .map_err(name_taken)?;
    if changed.rows_affected() != 1 {
        return Err(Error::not_found());
    }
    check_room(&mut tx, user).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}

async fn remove(
    ExtractState(state): ExtractState<State>,
    vault: Vault,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let removed = sqlx::query("DELETE FROM vault_entries WHERE id=? AND user_id=?")
        .bind(&id)
        .bind(&vault.0.id)
        .execute(&state.0.db)
        .await?;
    if removed.rows_affected() != 1 {
        return Err(Error::not_found());
    }
    Ok(Json(json!({"ok":true})))
}

#[derive(Deserialize)]
struct Attachment {
    name: String,
}
/// Attaches the request body as a file, replacing one with the same name.
async fn attach(
    ExtractState(state): ExtractState<State>,
    vault: Vault,
    Path(id): Path<String>,
    Query(query): Query<Attachment>,
    body: std::result::Result<Bytes, BytesRejection>,
) -> Result<Json<Value>> {
    let body = body.map_err(|error| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Error::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Files in the key vault can be up to 5 MB.",
            )
        } else {
            Error::new(error.status(), "The file did not arrive. Try again.")
        }
    })?;
    let name = valid_name(&query.name, 200)?;
    if name.contains(['/', '\\']) || matches!(name, "." | "..") {
        return Err(Error::bad("Enter a file name without a folder."));
    }
    let (user, file) = (&vault.0.id, auth::id());
    let sealed = seal(&state, &file_context(user, &id, &file), &body)?;
    let mut tx = state.0.db.begin().await?;
    // Also confirms that the entry is this account's.
    let owned = sqlx::query("UPDATE vault_entries SET updated=? WHERE id=? AND user_id=?")
        .bind(auth::now())
        .bind(&id)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    if owned.rows_affected() != 1 {
        return Err(Error::not_found());
    }
    sqlx::query("DELETE FROM vault_files WHERE entry_id=? AND name=?")
        .bind(&id)
        .bind(name)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO vault_files(id,entry_id,name,size,sealed) VALUES(?,?,?,?,?)")
        .bind(&file)
        .bind(&id)
        .bind(name)
        .bind(body.len() as i64)
        .bind(sealed)
        .execute(&mut *tx)
        .await?;
    check_room(&mut tx, user).await?;
    tx.commit().await?;
    Ok(Json(json!({"id":file})))
}

async fn download(
    ExtractState(state): ExtractState<State>,
    vault: Vault,
    Path((id, file)): Path<(String, String)>,
) -> Result<Response> {
    let (name, sealed): (String, Vec<u8>) = sqlx::query_as(
        "SELECT f.name,f.sealed FROM vault_files f JOIN vault_entries e ON e.id=f.entry_id WHERE f.id=? AND e.id=? AND e.user_id=?",
    )
    .bind(&file)
    .bind(&id)
    .bind(&vault.0.id)
    .fetch_optional(&state.0.db)
    .await?
    .ok_or_else(Error::not_found)?;
    let body = open(&state, &file_context(&vault.0.id, &id, &file), &sealed)?;
    let encoded: String = name
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"download\"; filename*=UTF-8''{encoded}"),
            ),
        ],
        body,
    )
        .into_response())
}

async fn detach(
    ExtractState(state): ExtractState<State>,
    vault: Vault,
    Path((id, file)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let removed = sqlx::query(
        "DELETE FROM vault_files WHERE id=? AND entry_id IN (SELECT id FROM vault_entries WHERE id=? AND user_id=?)",
    )
    .bind(&file)
    .bind(&id)
    .bind(&vault.0.id)
    .execute(&state.0.db)
    .await?;
    if removed.rows_affected() != 1 {
        return Err(Error::not_found());
    }
    Ok(Json(json!({"ok":true})))
}
