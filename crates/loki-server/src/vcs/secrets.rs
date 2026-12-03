//! Repository secrets: credentials and other protected files that belong to a
//! repository but not to its history.
//!
//! Skald stores them outside the commit graph and seals them at rest. LOKI
//! decides who may receive them. Secret access is independent of read, write and
//! management permission: whoever can give a repository away always has it, and
//! anyone else needs a grant plus read access. An account without it never
//! receives secret contents, cannot change a secret or the protected paths, and
//! cannot push ordinary files to a protected path.
//!
//! Each repository keeps its own data key, wrapped under one installation key in
//! `skald-secret.key`. Export reseals just that repository's key under a
//! passphrase, so a repository can move to another installation without this
//! one's key ever leaving.

use super::{Access, Repo, can_give_away, credentials, directory, host, invalid};
use crate::{Error, Result, State, auth};
use axum::{
    Extension, Json,
    body::Body,
    extract::{Multipart, Path, Request, State as ExtractState},
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use serde::Deserialize;
use serde_json::{Value, json};
use skald_vcs_core::secrets::{Key, MAX_SECRET, SECRETS_VERSION, SecretRules};
use skald_vcs_core::server::Hosted;
use skald_vcs_core::{
    protocol::{EXPECTED, SecretRulesUpdate, UNBORN},
    valid_path,
};
use std::path::PathBuf;

/// The installation key that wraps every repository's own data key. Each
/// repository keeps its wrapped key inside itself, so this file opens them all
/// but travels with none of them.
pub(crate) fn wrapping_key(data: &std::path::Path) -> anyhow::Result<Key> {
    let path = data.join("skald-secret.key");
    match std::fs::read(&path) {
        Ok(bytes) => {
            let bytes: [u8; 32] = bytes
                .try_into()
                .map_err(|_| anyhow::anyhow!("The repository secret key is not 32 bytes."))?;
            Ok(Key::from_bytes(bytes))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = Key::random();
            crate::platform::write_private(&path, &key.to_bytes())?;
            Ok(key)
        }
        Err(e) => Err(e.into()),
    }
}

async fn authenticate(
    state: &State,
    headers: &HeaderMap,
    peer: Option<std::net::SocketAddr>,
    id: &str,
    minimum: Access,
) -> Result<(Repo, Access, String)> {
    let (repo, role, user) =
        credentials::authenticate(state, headers, peer, Some(id), minimum).await?;
    if !super::secret_access(&state.0.db, &repo, &user).await? {
        return Err(Error::forbidden());
    }
    Ok((repo, role, user))
}

fn authorize<'a>(
    state: &'a State,
    id: &'a str,
    request: &Request,
    minimum: Access,
) -> impl Future<Output = Result<(Repo, Access, String)>> + use<'a> {
    let headers = request.headers().clone();
    let peer = credentials::peer(request);
    async move { authenticate(state, &headers, peer, id, minimum).await }
}

/// The generation the writer last observed, so a competing change is refused
/// rather than overwritten.
fn expectation(headers: &HeaderMap) -> Result<Option<u64>> {
    let value = headers
        .get(EXPECTED)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| Error::bad("Send the Skald-Expected header."))?;
    if value == UNBORN {
        return Ok(None);
    }
    value
        .parse()
        .map(Some)
        .map_err(|_| Error::bad("Invalid Skald-Expected header."))
}

fn path_of(path: &str) -> Result<()> {
    valid_path(path).map_err(|_| Error::not_found())
}

/// Record what the sealed payloads now occupy, so secrets and objects share one
/// storage budget.
async fn reconcile(state: &State, id: &str, host: &Hosted) -> Result<()> {
    let bytes = host.secret_bytes()? as i64;
    sqlx::query("UPDATE skald_repos SET secret_bytes=? WHERE id=?")
        .bind(bytes)
        .bind(id)
        .execute(&state.0.db)
        .await?;
    Ok(())
}

/// Whether `extra` more bytes fit within the repository's and the server's room.
async fn ensure_room(state: &State, id: &str, extra: i64) -> Result<()> {
    if extra <= 0 {
        return Ok(());
    }
    let limits = state.0.settings.read().await.clone();
    let mut tx = state.0.db.begin().await?;
    let (local, total, owner, group): (i64, i64, String, Option<String>) = sqlx::query_as(
        "SELECT bytes+secret_bytes,(SELECT coalesce(sum(bytes+secret_bytes),0) FROM skald_repos),owner_id,group_id
         FROM skald_repos WHERE id=?",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let room = super::quota::limits(&mut tx, &limits, &owner, group.as_deref())
        .await?
        .room(local, total);
    tx.commit().await?;
    if extra > room {
        return Err(Error::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "Repository storage quota reached.",
        ));
    }
    crate::storage::ensure_disk_space(&state.0.data, extra as u64)
}

pub(super) async fn listing(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Json<Value>> {
    let _guard = state.0.vcs_files.read().await;
    authorize(&state, &id, &request, Access::Read).await?;
    let index = host(&state, &id)?.secret_index()?;
    let secrets: serde_json::Map<String, Value> = index
        .entries
        .into_iter()
        .map(|(path, record)| {
            (
                path,
                json!({"size":record.size,"generation":record.generation,
                "modified":record.modified,"author":record.author}),
            )
        })
        .collect();
    Ok(Json(
        json!({"version":SECRETS_VERSION,"generation":index.generation,"rules":index.rules,
        "rules_generation":index.rules_generation,"secrets":secrets}),
    ))
}

pub(super) async fn download(
    ExtractState(state): ExtractState<State>,
    Path((id, path)): Path<(String, String)>,
    request: Request,
) -> Result<Response> {
    path_of(&path)?;
    let slot = state
        .0
        .vcs_transfers
        .clone()
        .try_acquire_owned()
        .map_err(|_| super::protocol::busy())?;
    let guard = state.0.vcs_files.clone().read_owned().await;
    authorize(&state, &id, &request, Access::Read).await?;
    let host = host(&state, &id)?;
    if !host.secret_index()?.entries.contains_key(&path) {
        return Err(Error::not_found());
    }
    let key = state.0.secret_key.clone();
    let bytes = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let _guard = guard;
        host.secrets(&key)?.read(&path)
    })
    .await??;
    // Keep the permit until the body is consumed or dropped.
    let stream = futures_util::stream::once(async move {
        let _slot = slot;
        Ok::<_, std::convert::Infallible>(bytes)
    });
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CACHE_CONTROL, "private, no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from_stream(stream))?)
}

pub(super) async fn upload(
    ExtractState(state): ExtractState<State>,
    Path((id, path)): Path<(String, String)>,
    request: Request,
) -> Result<StatusCode> {
    path_of(&path)?;
    let slot = state
        .0
        .vcs_transfers
        .clone()
        .try_acquire_owned()
        .map_err(|_| super::protocol::busy())?;
    let headers = request.headers().clone();
    let peer = credentials::peer(&request);
    authenticate(&state, &headers, peer, &id, Access::Write).await?;
    if headers
        .get(header::CONTENT_TYPE)
        .is_none_or(|value| value != "application/octet-stream")
    {
        return Err(Error::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send application/octet-stream.",
        ));
    }
    let expected = expectation(&headers)?;
    let raw = super::protocol::body(request.into_body(), MAX_SECRET).await?;
    let guard = state.0.vcs_files.clone().write_owned().await;
    let (_, _, user) = authenticate(&state, &headers, peer, &id, Access::Write).await?;
    let host = host(&state, &id)?;
    if !host.has_secrets() {
        return Err(Error::not_found());
    }
    let previous = host
        .secret_index()?
        .entries
        .get(&path)
        .map_or(0, |record| record.size) as i64;
    ensure_room(&state, &id, raw.len() as i64 - previous).await?;
    let key = state.0.secret_key.clone();
    let author = user.clone();
    let detail = format!("{id}/{path}");
    let worker = host.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let (_guard, _slot) = (guard, slot);
        worker
            .secrets(&key)?
            .write(&path, expected, &raw, &author, |_| Ok(()))?;
        Ok(())
    })
    .await?
    .map_err(invalid)?;
    reconcile(&state, &id, &host).await?;
    state.audit(&user, "vcs-secret-write", &detail).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn remove(
    ExtractState(state): ExtractState<State>,
    Path((id, path)): Path<(String, String)>,
    request: Request,
) -> Result<StatusCode> {
    path_of(&path)?;
    let headers = request.headers().clone();
    let peer = credentials::peer(&request);
    let expected = expectation(&headers)?.ok_or_else(|| {
        Error::bad("Send the generation of the secret being removed in Skald-Expected.")
    })?;
    let guard = state.0.vcs_files.clone().write_owned().await;
    let (_, _, user) = authenticate(&state, &headers, peer, &id, Access::Write).await?;
    let host = host(&state, &id)?;
    if !host.has_secrets() {
        return Err(Error::not_found());
    }
    let key = state.0.secret_key.clone();
    let detail = format!("{id}/{path}");
    let worker = host.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let _guard = guard;
        worker.secrets(&key)?.remove(&path, expected)?;
        Ok(())
    })
    .await?
    .map_err(invalid)?;
    reconcile(&state, &id, &host).await?;
    state.audit(&user, "vcs-secret-remove", &detail).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn rules(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Result<StatusCode> {
    let headers = request.headers().clone();
    let peer = credentials::peer(&request);
    authenticate(&state, &headers, peer, &id, Access::Write).await?;
    let update: SecretRulesUpdate = super::protocol::parse(request, 256 * 1024).await?;
    let rules = SecretRules::parse(&update.rules).map_err(invalid)?;
    let guard = state.0.vcs_files.clone().write_owned().await;
    let (_, _, user) = authenticate(&state, &headers, peer, &id, Access::Write).await?;
    let host = host(&state, &id)?;
    let key = state.0.secret_key.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let _guard = guard;
        // The store appears the first time someone protects a path, so a
        // repository without secrets stays byte-identical to one from before.
        if !host.has_secrets() {
            host.create_secrets(&key)?;
        }
        host.set_secret_rules(update.expected, &rules)?;
        Ok(())
    })
    .await?
    .map_err(invalid)?;
    state.audit(&user, "vcs-secret-rules", &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The people who may receive this repository's secrets, for the management tab.
pub(super) async fn granted(state: &State, id: &str) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT u.id,u.username FROM skald_secret_access s JOIN users u ON u.id=s.user_id
         WHERE s.repo_id=? ORDER BY u.username",
    )
    .bind(id)
    .fetch_all(&state.0.db)
    .await?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    user: String,
    granted: bool,
}

pub(super) async fn grant(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
    native: Option<Extension<auth::User>>,
    Json(input): Json<Grant>,
) -> Result<Json<Value>> {
    let user = super::web::actor(&state, &headers, native).await?;
    let _guard = state.0.vcs_files.write().await;
    let (repo, _) = super::require(&state, &id, &user.id, Access::Manage).await?;
    if !can_give_away(&repo, &user) {
        return Err(Error::forbidden());
    }
    if input.granted {
        // Secret access is useless without read access, and granting it to
        // someone who cannot reach the repository would be misleading.
        super::require(&state, &id, &input.user, Access::Read)
            .await
            .map_err(|_| {
                Error::bad("Give that person access to the repository before its secrets.")
            })?;
        sqlx::query(
            "INSERT OR IGNORE INTO skald_secret_access(repo_id,user_id,granted_by,created)
             VALUES(?,?,?,?)",
        )
        .bind(&id)
        .bind(&input.user)
        .bind(&user.id)
        .bind(auth::now())
        .execute(&state.0.db)
        .await?;
    } else {
        sqlx::query("DELETE FROM skald_secret_access WHERE repo_id=? AND user_id=?")
            .bind(&id)
            .bind(&input.user)
            .execute(&state.0.db)
            .await?;
    }
    state
        .audit(
            &user.id,
            "vcs-secret-access",
            &format!("{id}/{}", input.user),
        )
        .await?;
    Ok(Json(json!({"ok":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Passphrase {
    passphrase: String,
}

fn export_key(passphrase: &str) -> Result<Key> {
    if passphrase.chars().count() < 16 {
        return Err(Error::bad(
            "Use an export passphrase of at least 16 characters. Generate one.",
        ));
    }
    Ok(Key::derive("skald secret export v1", passphrase.as_bytes()))
}

/// Package one repository for another installation. Its secrets travel sealed,
/// with this repository's own key resealed under the export passphrase, so this
/// installation's key never leaves.
pub(super) async fn export(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
    native: Option<Extension<auth::User>>,
    Json(input): Json<Passphrase>,
) -> Result<Response> {
    let user = super::web::actor(&state, &headers, native).await?;
    let export = export_key(&input.passphrase)?;
    let permit = crate::files::tree::zip_permit()?;
    let _guard = state.0.vcs_files.read().await;
    let (repo, _) = super::require(&state, &id, &user.id, Access::Manage).await?;
    if !can_give_away(&repo, &user) {
        return Err(Error::forbidden());
    }
    let data = state.0.data.clone();
    let wrapping = state.0.secret_key.clone();
    let ids = [id.clone()];
    let stage = tempfile::Builder::new()
        .prefix(".skald-export-")
        .tempdir_in(state.0.data.join("staging"))?;
    let staged = stage.path().to_owned();
    let repository = id.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        super::backup_copy(&data, &staged, &ids)?;
        let copy = directory(&staged, &repository);
        // A repository with no objects yet has no object directory to copy.
        std::fs::create_dir_all(copy.join("objects"))?;
        let host = Hosted::open(&copy)?;
        if host.has_secrets() {
            host.rewrap_secrets(&wrapping, &export)?;
        }
        Ok(())
    })
    .await??;
    state.audit(&user.id, "vcs-export", &id).await?;
    let root = directory(stage.path(), &id);
    crate::files::tree::zip_download(permit, &repo.name, move |out| {
        // Keep the staging copy alive for as long as the download needs it.
        let _stage = stage;
        add_tree(out, &root, &root)
    })
}

fn add_tree(out: &mut crate::files::tree::ZipOut, base: &PathBuf, dir: &PathBuf) -> Result<()> {
    for item in std::fs::read_dir(dir)? {
        if out.closed() {
            return Ok(());
        }
        let item = item?;
        let path = item.path();
        if path.is_dir() {
            add_tree(out, base, &path)?;
            continue;
        }
        let name = path
            .strip_prefix(base)
            .map_err(|_| Error::bad("Unexpected export entry."))?
            .to_string_lossy()
            .replace('\\', "/");
        if name == "writer.lock" {
            continue;
        }
        out.file(&name, |zip| {
            let mut file = std::fs::File::open(&path)?;
            std::io::copy(&mut file, zip)?;
            Ok(())
        })?;
    }
    Ok(())
}

/// Accept a repository exported from another installation and reseal its key
/// under this one's.
pub(super) async fn import(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    native: Option<Extension<auth::User>>,
    mut multipart: Multipart,
) -> Result<Json<Value>> {
    let user = super::web::actor(&state, &headers, native).await?;
    if !auth::allowed(&state, Some(&user), "vcs-create", "access").await? {
        return Err(Error::forbidden());
    }
    let stage = tempfile::Builder::new()
        .prefix(".skald-import-")
        .tempdir_in(state.0.data.join("staging"))?;
    let archive = stage.path().join("repository.zip");
    let mut name = String::new();
    let mut passphrase = String::new();
    let mut received = false;
    while let Some(mut field) = multipart.next_field().await? {
        match field.name().unwrap_or_default() {
            "name" => name = field.text().await?,
            "passphrase" => passphrase = field.text().await?,
            "archive" => {
                let mut file = tokio::fs::File::create(&archive).await?;
                let mut bytes = 0u64;
                while let Some(chunk) = field.chunk().await? {
                    bytes += chunk.len() as u64;
                    if bytes > 8 * 1024 * 1024 * 1024 {
                        return Err(Error::bad("Repository archive exceeds 8 GiB."));
                    }
                    tokio::io::AsyncWriteExt::write_all(&mut file, &chunk).await?;
                }
                tokio::io::AsyncWriteExt::flush(&mut file).await?;
                received = true;
            }
            _ => return Err(Error::bad("Unexpected form field.")),
        }
    }
    if !received {
        return Err(Error::bad("Select an exported repository archive."));
    }
    let export = export_key(&passphrase)?;
    let name = name.trim().to_owned();
    if !crate::apps::valid_id(&name) || name.len() > 64 || name.ends_with('-') {
        return Err(Error::bad(
            "Use up to 64 lowercase letters, numbers or hyphens.",
        ));
    }
    let _guard = state.0.vcs_files.write().await;
    let id = auth::id();
    let unpacked = stage.path().join("repository");
    let wrapping = state.0.secret_key.clone();
    let destination = directory(&state.0.data, &id);
    let target = unpacked.clone();
    let (objects, secret_bytes) =
        tokio::task::spawn_blocking(move || -> anyhow::Result<(Vec<(String, i64)>, i64)> {
            unpack(&archive, &target)?;
            let host = Hosted::open(&target)?;
            host.verify()?;
            if host.has_secrets() {
                host.rewrap_secrets(&export, &wrapping)?;
            }
            let mut objects = Vec::new();
            for object in host.store().object_ids()? {
                let key = object.to_string();
                let path = target.join("objects").join(&key[..3]).join(&key[3..]);
                objects.push((key, path.metadata()?.len() as i64 + 1));
            }
            Ok((objects, host.secret_bytes()? as i64))
        })
        .await?
        .map_err(|error| {
            Error::bad(format!(
                "This archive is not an exported repository: {error}"
            ))
        })?;

    let total: i64 = objects.iter().map(|(_, size)| size).sum::<i64>() + secret_bytes;
    let limits = state.0.settings.read().await.clone();
    let mut tx = state.0.db.begin().await?;
    let used: i64 =
        sqlx::query_scalar("SELECT coalesce(sum(bytes+secret_bytes),0) FROM skald_repos")
            .fetch_one(&mut *tx)
            .await?;
    let room = super::quota::limits(&mut tx, &limits, &user.id, None)
        .await?
        .room(0, used);
    if total > room {
        return Err(Error::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "The imported repository exceeds the storage quota.",
        ));
    }
    crate::storage::ensure_disk_space(&state.0.data, total as u64)?;
    sqlx::query(
        "INSERT INTO resources(id,kind,name,visibility) VALUES(?,'vcs-repo',?,'restricted')",
    )
    .bind(&id)
    .bind(&name)
    .execute(&mut *tx)
    .await?;
    let inserted = sqlx::query(
        "INSERT INTO skald_repos(id,owner_id,name,created,secret_bytes) VALUES(?,?,?,?,?)",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(&name)
    .bind(auth::now())
    .bind(secret_bytes)
    .execute(&mut *tx)
    .await;
    if inserted.as_ref().is_err_and(|error| {
        error
            .as_database_error()
            .is_some_and(sqlx::error::DatabaseError::is_unique_violation)
    }) {
        return Err(Error::new(
            StatusCode::CONFLICT,
            "You already have a repository with this name.",
        ));
    }
    inserted?;
    for batch in objects.chunks(150) {
        let mut query =
            sqlx::QueryBuilder::new("INSERT INTO skald_objects(repo_id,object,size,created) ");
        query.push_values(batch, |mut row, (object, size)| {
            row.push_bind(&id)
                .push_bind(object)
                .push_bind(*size)
                .push_bind(auth::now());
        });
        query.build().execute(&mut *tx).await?;
    }
    std::fs::rename(&unpacked, &destination)?;
    tx.commit().await?;
    skald_vcs_core::sync_directory(destination.parent().ok_or_else(Error::not_found)?)?;
    state.audit(&user.id, "vcs-import", &id).await?;
    let public = state.0.settings.read().await.public_url.clone();
    Ok(Json(
        json!({"id":id,"remote_url":super::web::remote_url(&public, &id)}),
    ))
}

/// Expand an exported repository, accepting only the entries a repository has.
fn unpack(archive: &std::path::Path, destination: &std::path::Path) -> anyhow::Result<()> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name().unwrap_or_default().to_string();
        if entry.is_dir() {
            continue;
        }
        anyhow::ensure!(
            crate::apps::safe_relative(&name)
                && !entry
                    .unix_mode()
                    .is_some_and(|mode| mode & 0o170000 == 0o120000),
            "Unsafe archive entry"
        );
        super::repository_entry(&name)?;
        total = total
            .checked_add(entry.size())
            .ok_or_else(|| anyhow::anyhow!("Archive too large"))?;
        anyhow::ensure!(total <= crate::storage::BACKUP_MAX, "Archive too large");
        let path = destination.join(&name);
        std::fs::create_dir_all(path.parent().ok_or_else(|| anyhow::anyhow!("Bad entry"))?)?;
        let mut file = std::fs::File::create(&path)?;
        std::io::copy(&mut entry, &mut file)?;
    }
    std::fs::create_dir_all(destination.join("objects"))?;
    anyhow::ensure!(
        destination.join("refs.json").is_file(),
        "The archive has no repository metadata"
    );
    Ok(())
}

/// Reclaim sealed payloads the index no longer names, during maintenance.
pub(super) fn collect(host: &Hosted, wrapping: &Key) -> anyhow::Result<usize> {
    if !host.has_secrets() {
        return Ok(0);
    }
    host.secrets(wrapping)?.collect()
}
