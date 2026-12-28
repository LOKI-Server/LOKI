pub(crate) mod account;
mod actions;
mod admin;
mod live;
mod management;

use crate::{Error, Result, State, apps, auth, caddy, files, identity, platform};
pub(crate) use actions::args;
use askama::Template;
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State as ExtractState},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;
use tokio::io::AsyncWriteExt;

#[derive(Template)]
#[template(path = "shell.html")]
struct Shell {
    /// The server's own name, shown as the browser tab's title.
    name: String,
    version: &'static str,
    assets: &'static str,
    modules: Vec<&'static str>,
    boot: Option<String>,
    /// Nobody is signed in, so the page has no navigation to make room for.
    guest: bool,
}
pub fn router(state: State) -> Router {
    Router::new()
        .route(
            "/health",
            get(|| async { Json(json!({"ok":true,"protocol":1})) }),
        )
        .route("/assets/{*path}", get(crate::assets::serve))
        .route("/api/session", get(auth::session))
        .route("/api/setup", post(auth::setup))
        .route("/api/login", post(auth::login))
        .route("/api/logout", post(auth::logout))
        .route("/api/register", post(auth::register))
        .route("/api/state", get(dashboard))
        .route("/api/events", get(live::events))
        .route("/api/storage-usage", get(storage_usage))
        .route("/api/action", post(actions::action))
        .route("/api/reset", post(reset))
        .route(
            "/api/apps/import",
            post(import).layer(DefaultBodyLimit::max(537919488)),
        )
        .route("/api/registry", get(registry_list))
        .route("/api/registry/install", post(registry_install))
        .route("/api/registry/icons/{id}", get(registry_icon))
        .route(
            "/api/avatar",
            post(avatar).layer(DefaultBodyLimit::max(5242880)),
        )
        .route("/avatars/{id}", get(serve_avatar))
        .route("/avatars/groups/{id}", get(serve_group_icon))
        .route("/avatars/services/{id}", get(serve_resource_icon))
        .route(
            "/api/resources/{id}/icon",
            post(resource_icon)
                .delete(remove_resource_icon)
                .layer(DefaultBodyLimit::max(5242880)),
        )
        .route(
            "/api/groups/{id}/icon",
            post(group_icon)
                .delete(remove_group_icon)
                .layer(DefaultBodyLimit::max(5242880)),
        )
        .route("/api/folders", get(files::folders))
        .route(
            "/api/apps/{id}/panel",
            get(panel_view)
                .post(panel_action)
                .layer(DefaultBodyLimit::disable()),
        )
        .route("/api/shares/{id}", get(files::list))
        .route("/api/shares/{id}/file", get(files::download))
        .route("/api/shares/{id}/archive", get(files::archive))
        .route("/api/shares/{id}/info", get(files::info))
        .route("/api/logs/{id}", get(logs))
        .route("/api/backups/{id}", get(backup_download))
        .route(
            "/api/backups/import",
            post(backup_import).layer(DefaultBodyLimit::max(2148532224)),
        )
        .route(
            "/.well-known/openid-configuration",
            get(identity::discovery),
        )
        .route("/oidc/jwks", get(identity::jwks))
        .route("/oidc/authorize", get(identity::authorize))
        .route("/oidc/token", post(identity::token))
        .route("/oidc/device", post(identity::device))
        .route("/oidc/userinfo", get(identity::userinfo))
        .route("/oidc/introspect", post(identity::introspect))
        .route("/oidc/revoke", post(identity::revoke))
        .route("/gateway/check/{id}", get(gateway_check))
        .route("/_loki/start", get(gateway_start))
        .route("/_loki/callback", get(gateway_callback))
        .merge(crate::sync::router())
        .merge(crate::personal::router())
        .merge(crate::vcs::router())
        .merge(management::router(state.clone()))
        .merge(files::api::router())
        .merge(crate::devices::router())
        .merge(crate::vault::router())
        .fallback(get(shell))
        .layer(DefaultBodyLimit::max(131072))
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}
async fn shell(ExtractState(state): ExtractState<State>, headers: HeaderMap) -> Response {
    let boot = if state
        .0
        .maintenance
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        None
    } else {
        boot(&state, &headers).await
    };
    let guest = !boot.as_ref().is_some_and(|(signed_in, _)| *signed_in);
    let name = state.0.settings.read().await.name.clone();
    let page = Shell {
        name: if name.trim().is_empty() {
            "LOKI".into()
        } else {
            name
        },
        version: env!("CARGO_PKG_VERSION"),
        assets: crate::assets::base(),
        modules: crate::assets::modules(),
        boot: boot.map(|(_, json)| json),
        guest,
    };
    match page.render() {
        // The page can carry the visitor's session, so it is never cached.
        Ok(s) => ([(header::CACHE_CONTROL, "no-store")], Html(s)).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
/// Session and dashboard state embedded in the page, saving the dashboard's first
/// round trips. Only browsers that already hold a session get it; others fetch.
/// Also says whether that session is signed in.
async fn boot(state: &State, headers: &HeaderMap) -> Option<(bool, String)> {
    let session = auth::existing_session(state, headers).await?;
    let mut boot = json!({ "session": session });
    let signed_in = !boot["session"]["user"].is_null();
    if boot["session"]["user"]["status"] == "approved"
        && let Ok(value) = dashboard_state(state, headers).await
    {
        boot["state"] = value;
    }
    let text = serde_json::to_string(&boot).ok()?;
    // JSON inside <script> must not be able to close the element.
    Some((
        signed_in,
        text.replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026"),
    ))
}
async fn guard(
    ExtractState(state): ExtractState<State>,
    mut request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path().to_string();
    let Ok(_permit) = state.0.requests.acquire().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match crate::components::resolve(&state, request.headers()).await {
        Ok(Some(app)) => {
            if state
                .0
                .maintenance
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "LOKI is restarting. Reconnect shortly.",
                )
                    .into_response();
            }
            return match crate::components::serve(&state, app, request).await {
                Ok(response) => response,
                Err(error) => error.into_response(),
            };
        }
        Ok(None) => {}
        Err(error) => return error.into_response(),
    }
    if state
        .0
        .maintenance
        .load(std::sync::atomic::Ordering::SeqCst)
        && (path.starts_with("/api/")
            || path.starts_with("/oidc/")
            || path.starts_with("/gateway/")
            || path.starts_with("/_loki/")
            || path.starts_with("/sync/v1")
            || path.starts_with(crate::vcs::PROTOCOL_PATH)
            || path.starts_with("/files/v1")
            || path.starts_with("/auth/v1")
            || path.starts_with("/vault/v1"))
    {
        return Error::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "LOKI is restarting after a storage operation. Reconnect shortly.",
        )
        .into_response();
    }
    let request_headers = request.headers().clone();
    let peer = auth::client_ip(
        request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|p| p.0),
        &request_headers,
        state.0.settings.read().await.caddy_enabled,
    );
    request
        .extensions_mut()
        .insert(auth::ClientIp(peer.clone()));
    if request.method() != axum::http::Method::GET
        && request.method() != axum::http::Method::HEAD
        && path.starts_with("/api/")
        && !path.starts_with("/api/v1/")
    {
        let valid = async {
            let ctx = auth::context(&state, &request_headers).await.map_err(|error| {
                if error.status == StatusCode::UNAUTHORIZED {
                    Error::new(StatusCode::UNAUTHORIZED, "Your browser session expired. Refresh this page and try again.")
                } else {
                    error
                }
            })?;
            let csrf = request_headers
                .get("x-csrf-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !auth::equal(csrf, &ctx.session.csrf) {
                return Err(Error::new(StatusCode::FORBIDDEN, "This page's security token is no longer current. Refresh this page and try again."));
            }
            if let Some(origin) = request_headers.get("origin").and_then(|v| v.to_str().ok()) {
                let public = state.0.settings.read().await.public_url.clone();
                let local = format!("http://{}", state.0.bind);
                let local_alias = url::Url::parse(origin).ok().is_some_and(|u| {
                    u.scheme() == "http"
                        && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
                        && u.port_or_known_default() == Some(state.0.bind.port())
                });
                if origin != public && origin != local && !local_alias {
                    return Err(Error::forbidden());
                }
            }
            if matches!(path.as_str(), "/api/login" | "/api/register" | "/api/reset") {
                auth::rate(&state, format!("auth-ip:{peer}"), 40, 900).await?;
            }
            Ok::<_, Error>(())
        }
        .await;
        if let Err(e) = valid {
            return e.into_response();
        }
    }
    // Sync commits announce themselves, and pushes show on no dashboard.
    let changes = request.method() != axum::http::Method::GET
        && request.method() != axum::http::Method::HEAD
        && !path.starts_with("/sync/v1")
        && !path.starts_with(crate::vcs::PROTOCOL_PATH);
    let mut response = next.run(request).await;
    if changes && response.status().is_success() {
        state.changed();
    }
    let headers = response.headers_mut();
    headers
        .entry(header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(axum::http::HeaderValue::from_static("nosniff"));
    headers
        .entry(header::REFERRER_POLICY)
        .or_insert(axum::http::HeaderValue::from_static("no-referrer"));
    headers.entry(header::CONTENT_SECURITY_POLICY).or_insert(axum::http::HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob:; media-src 'self'; frame-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"));
    if path.starts_with("/api/")
        || path.starts_with("/oidc/")
        || path.starts_with("/gateway/")
        || path.starts_with("/_loki/")
        || path.starts_with("/sync/v1")
        || path.starts_with("/files/v1")
        || path.starts_with("/auth/v1")
        || path.starts_with("/vault/v1")
    {
        headers.insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
    }
    response
}

#[derive(Deserialize)]
struct UsageQuery {
    #[serde(default)]
    refresh: bool,
}

/// What takes up space in the data directory. Owners only; measured on demand.
async fn storage_usage(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<UsageQuery>,
) -> Result<Json<Value>> {
    auth::context(&state, &headers).await?.owner()?;
    Ok(Json(crate::usage::report(&state, query.refresh).await?))
}

async fn dashboard(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    Ok(Json(dashboard_state(&state, &headers).await?))
}
/// Everything the signed-in person's dashboard shows. `rev` is a fingerprint of the
/// rest, so a page can tell whether it is up to date; see [`live`].
async fn dashboard_state(state: &State, headers: &HeaderMap) -> Result<Value> {
    let ctx = auth::context(state, headers).await?;
    let user = ctx.signed_in()?;
    let rows = sqlx::query("SELECT * FROM resources ORDER BY name COLLATE NOCASE")
        .fetch_all(&state.0.db)
        .await?;
    let mut resources = Vec::new();
    for row in rows {
        let id: String = row.get("id");
        if matches!(
            row.get::<String, _>("kind").as_str(),
            "git-repo" | "git-create" | "vcs-repo"
        ) {
            continue;
        }
        if !auth::allowed(state, Some(user), &id, "access").await? {
            continue;
        }
        let mut resource = json!({"id":id,"kind":row.get::<String,_>("kind"),"name":row.get::<String,_>("name"),"visibility":row.get::<String,_>("visibility"),"icon":row.get::<bool,_>("icon")});
        match resource["kind"].as_str().unwrap_or("") {
            "app" => {
                let app = apps::get(state, &id).await?;
                let manifest: apps::Manifest = serde_json::from_str(&app.manifest)?;
                resource["enabled"] = json!(app.enabled);
                resource["url"] = json!(apps::public_url(&app));
                resource["hostname"] = json!(app.hostname);
                resource["ready"] = json!(
                    state
                        .0
                        .runtimes
                        .lock()
                        .await
                        .get(&id)
                        .is_some_and(|r| r.ready)
                );
                if user.owner
                    && let Some(version) =
                        crate::registry::update_for(state, &app, &manifest.version).await
                {
                    resource["update"] = json!(version);
                }
                resource["source"] = json!(app.source);
                resource["manifest"] = json!(manifest);
                if user.owner {
                    resource["personal_storage"] = json!(
                        sqlx::query_scalar::<_, bool>(
                            "SELECT EXISTS(SELECT 1 FROM personal_apps WHERE app_id=?)"
                        )
                        .bind(&id)
                        .fetch_one(&state.0.db)
                        .await?
                    );
                    let mut config: Value = serde_json::from_str(&app.config)?;
                    for f in &manifest.fields {
                        if f.kind == "secret" && config.get(&f.key).is_some_and(|v| !v.is_null()) {
                            config[&f.key] = json!("********");
                        }
                    }
                    resource["config"] = config;
                    resource["lan_bind"] = json!(app.lan_bind);
                    resource["storage_mib"] = json!(app.storage_mib);
                    resource["error"] = json!(app.error);
                    resource["previous"] = json!(app.previous.is_some());
                }
            }
            "route" => {
                let row = sqlx::query("SELECT * FROM routes WHERE id=?")
                    .bind(&id)
                    .fetch_one(&state.0.db)
                    .await?;
                resource["url"] = json!(format!("https://{}", row.get::<String, _>("hostname")));
                let enabled = row.get::<bool, _>("enabled");
                resource["enabled"] = json!(enabled);
                if enabled {
                    resource["health"] = json!(
                        state
                            .0
                            .health
                            .lock()
                            .unwrap()
                            .get(&id)
                            .map(crate::health::Health::view)
                    );
                }
                if user.owner {
                    for key in ["hostname", "upstream", "service", "service_kind"] {
                        resource[key] = json!(row.get::<String, _>(key));
                    }
                    resource["gated"] = json!(row.get::<bool, _>("gated"));
                }
            }
            "share" => {
                let (root, excluded): (String, String) =
                    sqlx::query_as("SELECT root,excluded_extensions FROM shares WHERE id=?")
                        .bind(&id)
                        .fetch_one(&state.0.db)
                        .await?;
                resource["url"] = json!(format!("/shares/{id}"));
                if user.owner {
                    resource["root"] = json!(root);
                    resource["excluded_extensions"] = serde_json::from_str(&excluded)?;
                }
            }
            _ => {}
        }
        resources.push(resource);
    }
    let sessions=sqlx::query("SELECT id,label,created,expires FROM sessions WHERE user_id=? AND expires>? ORDER BY created DESC").bind(&user.id).bind(auth::now()).fetch_all(&state.0.db).await?.into_iter().map(|r|json!({"id":r.get::<String,_>("id"),"label":r.get::<String,_>("label"),"created":r.get::<i64,_>("created"),"current":r.get::<String,_>("id")==ctx.session.id})).collect::<Vec<_>>();
    let mut output = json!({"resources":resources,"sessions":sessions,"mfa":user.totp.is_some(),"data_dir":state.0.data.to_string_lossy(),"target":apps::target(),"loki_version":env!("CARGO_PKG_VERSION"),"oldest_sdk":apps::OLDEST_SDK.to_string()});
    output["devices"] = crate::devices::list(state, user).await?;
    output["transfers_waiting"] = json!(crate::vcs::transfers_waiting(&state.0.db, user).await?);
    if let Some(sync) = crate::sync::summary(state, user).await? {
        output["sync"] = sync;
    }
    output["pins"] = json!(
        sqlx::query_scalar::<_, String>(
            "SELECT resource FROM pins WHERE user_id=? ORDER BY position"
        )
        .bind(&user.id)
        .fetch_all(&state.0.db)
        .await?
    );
    if user.owner {
        output["settings"] = json!(*state.0.settings.read().await);
        output["vcs_quotas"] =
            crate::vcs::quota_overrides(&state.0.db, crate::vcs::QuotaSubject::User).await?;
        output["vcs_group_quotas"] =
            crate::vcs::quota_overrides(&state.0.db, crate::vcs::QuotaSubject::Group).await?;
        #[cfg(windows)]
        {
            output["startup"] = match state.0.startup.status() {
                Ok(status) => json!(status),
                Err(_) => {
                    json!({"error":"Could not inspect the Windows startup entry. Saving will check again."})
                }
            };
        }
        output["users"] = json!(
            sqlx::query_as::<_, auth::User>("SELECT * FROM users ORDER BY owner DESC,username")
                .fetch_all(&state.0.db)
                .await?
        );
        // When each rejected account will be removed.
        output["removals"] = Value::Object(
            sqlx::query_as::<_, (String, i64)>("SELECT id,rejected_at FROM users WHERE status='rejected' AND rejected_at IS NOT NULL")
                .fetch_all(&state.0.db)
                .await?
                .into_iter()
                .map(|(id, at)| (id, json!(at + auth::REJECTED_FOR)))
                .collect(),
        );
        output["groups"] = json!(
            sqlx::query("SELECT * FROM groups ORDER BY name")
                .fetch_all(&state.0.db)
                .await?
                .into_iter()
                .map(|r| json!({"id":r.get::<String,_>("id"),"name":r.get::<String,_>("name"),"icon":r.get::<bool,_>("icon")}))
                .collect::<Vec<_>>()
        );
        output["memberships"] = json!(
            sqlx::query_as::<_, (String, String)>("SELECT user_id,group_id FROM memberships")
                .fetch_all(&state.0.db)
                .await?
        );
        output["grants"]=json!(sqlx::query("SELECT * FROM grants").fetch_all(&state.0.db).await?.into_iter().map(|r|json!({"resource":r.get::<String,_>("resource"),"subject":r.get::<String,_>("subject"),"subject_kind":r.get::<String,_>("subject_kind"),"role":r.get::<String,_>("role")})).collect::<Vec<_>>());
        output["audit"]=json!(sqlx::query("SELECT actor,action,detail,created FROM audit WHERE action!='refresh-spent' ORDER BY id DESC LIMIT 100").fetch_all(&state.0.db).await?.into_iter().map(|r|json!({"actor":r.get::<String,_>("actor"),"action":r.get::<String,_>("action"),"detail":r.get::<String,_>("detail"),"created":r.get::<i64,_>("created")})).collect::<Vec<_>>());
        let mut backups = Vec::new();
        let mut dir = tokio::fs::read_dir(state.0.data.join("backups")).await?;
        while let Some(entry) = dir.next_entry().await? {
            if entry.file_name().to_string_lossy().ends_with(".zip") {
                backups.push(entry.file_name().to_string_lossy().to_string());
            }
        }
        backups.sort();
        backups.reverse();
        output["backups"] = json!(backups);
    }
    output["rev"] = json!(fingerprint(&output)?);
    Ok(output)
}
/// A short name for what `output` says. A device being seen again is no news.
fn fingerprint(output: &Value) -> Result<String> {
    let mut news = output.clone();
    for device in news["devices"].as_array_mut().into_iter().flatten() {
        device["last_seen"] = Value::Null;
    }
    Ok(auth::digest(&serde_json::to_string(&news)?)[..16].to_owned())
}
#[derive(Deserialize)]
struct Reset {
    token: String,
    password: String,
}
async fn reset(
    ExtractState(state): ExtractState<State>,
    axum::Extension(ip): axum::Extension<auth::ClientIp>,
    Json(input): Json<Reset>,
) -> Result<Json<Value>> {
    auth::rate(&state, format!("resets:{}", ip.0), 30, 900).await?;
    let password = auth::hash(&state, input.password).await?;
    let mut tx = state.0.db.begin().await?;
    let uid: String =
        sqlx::query_scalar("DELETE FROM resets WHERE id=? AND expires>? RETURNING user_id")
            .bind(auth::digest(&input.token))
            .bind(auth::now())
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| Error::bad("The link is invalid, expired, or already used."))?;
    sqlx::query("UPDATE users SET password=?,auth_version=auth_version+1 WHERE id=?")
        .bind(password)
        .bind(&uid)
        .execute(&mut *tx)
        .await?;
    for table in [
        "sessions",
        "tokens",
        "codes",
        "gateway_sessions",
        "sync_devices",
        "file_devices",
        "devices",
    ] {
        sqlx::query(&format!("DELETE FROM {table} WHERE user_id=?"))
            .bind(&uid)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}
async fn panel_view(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let ctx = auth::context(&state, &headers).await?;
    let user = ctx.approved()?;
    Ok(Json(
        crate::components::panel(&state, &id, user, None).await?,
    ))
}
async fn panel_action(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    Path(id): Path<String>,
    request: Request,
) -> Result<Json<Value>> {
    let ctx = auth::context(&state, &headers).await?;
    let user = ctx.approved()?;
    Ok(Json(
        crate::components::panel(&state, &id, user, Some(request)).await?,
    ))
}
async fn import(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<Value>> {
    let ctx = auth::context(&state, &headers).await?;
    let user = ctx.owner()?;
    let path = state
        .0
        .data
        .join("staging")
        .join(format!("{}.upload", auth::id()));
    let mut file = tokio::fs::File::create(&path).await?;
    let mut bytes = 0u64;
    let result = async {
        let mut field = multipart
            .next_field()
            .await?
            .ok_or_else(|| Error::bad("Select an app package."))?;
        while let Some(chunk) = field.chunk().await? {
            bytes += chunk.len() as u64;
            if bytes > 536870912 {
                return Err(Error::bad("Package exceeds 512 MiB."));
            }
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        drop(file);
        apps::import(&state, path.clone(), &user.id, "upload").await
    }
    .await;
    let _ = tokio::fs::remove_file(&path).await;
    Ok(Json(json!({"manifest":result?})))
}
#[derive(Deserialize)]
struct RegistryQuery {
    #[serde(default)]
    refresh: bool,
}
async fn registry_list(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    Query(query): Query<RegistryQuery>,
) -> Result<Json<Value>> {
    auth::context(&state, &headers).await?.owner()?;
    Ok(Json(crate::registry::list(&state, query.refresh).await?))
}
#[derive(Deserialize)]
struct RegistryInstall {
    id: String,
}
async fn registry_install(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    Json(input): Json<RegistryInstall>,
) -> Result<Json<Value>> {
    let ctx = auth::context(&state, &headers).await?;
    let user = ctx.owner()?;
    let manifest = crate::registry::install(&state, &input.id, &user.id).await?;
    Ok(Json(json!({"manifest":manifest})))
}
async fn registry_icon(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    auth::context(&state, &headers).await?.owner()?;
    let png = crate::registry::icon(&state, &id).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "private, max-age=86400"),
        ],
        png,
    )
        .into_response())
}
async fn avatar(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<Value>> {
    let ctx = auth::context(&state, &headers).await?;
    let user = ctx.approved()?;
    let field = multipart
        .next_field()
        .await?
        .ok_or_else(|| Error::bad("Select an image."))?;
    let bytes = field.bytes().await?;
    save_picture(
        bytes,
        state
            .0
            .data
            .join("avatars")
            .join(format!("{}.png", user.id)),
    )
    .await?;
    sqlx::query("UPDATE users SET avatar=1 WHERE id=?")
        .bind(&user.id)
        .execute(&state.0.db)
        .await?;
    Ok(Json(json!({"ok":true})))
}

/// Decodes an uploaded image and stores it as a PNG of at most 256 × 256.
async fn save_picture(bytes: axum::body::Bytes, path: std::path::PathBuf) -> Result<()> {
    if bytes.len() > 4194304 {
        return Err(Error::bad("The image is larger than 4 MiB."));
    }
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut reader =
            image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(67108864);
        reader.limits(limits);
        let image = reader
            .decode()
            .map_err(|_| Error::bad("Choose a PNG, JPEG, or WebP image up to 4096 × 4096."))?;
        // The dashboard crops pictures to a square first; anything else is cut to
        // its centre square here, so every picture is square.
        let side = image.width().min(image.height());
        image
            .crop_imm(
                (image.width() - side) / 2,
                (image.height() - side) / 2,
                side,
                side,
            )
            .thumbnail_exact(256.min(side), 256.min(side))
            .save_with_format(path, image::ImageFormat::Png)?;
        Ok(())
    })
    .await?
}

/// Group icons live beside people's pictures, so backups already include them.
fn group_icon_path(state: &State, id: &str) -> Result<std::path::PathBuf> {
    if id != "members" && uuid::Uuid::parse_str(id).is_err() {
        return Err(Error::not_found());
    }
    Ok(state.0.data.join("avatars").join(format!("group-{id}.png")))
}

async fn group_icon(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<Value>> {
    let ctx = auth::context(&state, &headers).await?;
    ctx.owner()?;
    let path = group_icon_path(&state, &id)?;
    let field = multipart
        .next_field()
        .await?
        .ok_or_else(|| Error::bad("Select an image."))?;
    save_picture(field.bytes().await?, path).await?;
    let updated = sqlx::query("UPDATE groups SET icon=1 WHERE id=?")
        .bind(&id)
        .execute(&state.0.db)
        .await?;
    if updated.rows_affected() == 0 {
        return Err(Error::not_found());
    }
    Ok(Json(json!({"ok":true})))
}

async fn remove_group_icon(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    auth::context(&state, &headers).await?.owner()?;
    let path = group_icon_path(&state, &id)?;
    sqlx::query("UPDATE groups SET icon=0 WHERE id=?")
        .bind(&id)
        .execute(&state.0.db)
        .await?;
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error.into());
    }
    Ok(Json(json!({"ok":true})))
}

async fn serve_group_icon(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
) -> Result<Response> {
    let bytes = tokio::fs::read(group_icon_path(&state, &id)?)
        .await
        .map_err(|_| Error::not_found())?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        bytes,
    )
        .into_response())
}
/// Connected services and file shares may have an icon, kept beside people's pictures.
pub(crate) fn resource_icon_path(state: &State, id: &str) -> Result<std::path::PathBuf> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(Error::not_found());
    }
    Ok(state
        .0
        .data
        .join("avatars")
        .join(format!("service-{id}.png")))
}

/// The kinds of resource that take an icon: routes to connected services, and shares.
async fn iconable(state: &State, id: &str) -> Result<()> {
    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM resources WHERE id=?")
        .bind(id)
        .fetch_optional(&state.0.db)
        .await?;
    match kind.as_deref() {
        Some("route" | "share") => Ok(()),
        _ => Err(Error::not_found()),
    }
}

async fn resource_icon(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<Value>> {
    auth::context(&state, &headers).await?.owner()?;
    let path = resource_icon_path(&state, &id)?;
    iconable(&state, &id).await?;
    let field = multipart
        .next_field()
        .await?
        .ok_or_else(|| Error::bad("Select an image."))?;
    save_picture(field.bytes().await?, path).await?;
    sqlx::query("UPDATE resources SET icon=1 WHERE id=?")
        .bind(&id)
        .execute(&state.0.db)
        .await?;
    Ok(Json(json!({"ok":true})))
}

async fn remove_resource_icon(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    auth::context(&state, &headers).await?.owner()?;
    let path = resource_icon_path(&state, &id)?;
    iconable(&state, &id).await?;
    sqlx::query("UPDATE resources SET icon=0 WHERE id=?")
        .bind(&id)
        .execute(&state.0.db)
        .await?;
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error.into());
    }
    Ok(Json(json!({"ok":true})))
}

async fn serve_resource_icon(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
) -> Result<Response> {
    let bytes = tokio::fs::read(resource_icon_path(&state, &id)?)
        .await
        .map_err(|_| Error::not_found())?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        bytes,
    )
        .into_response())
}

async fn serve_avatar(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
) -> Result<Response> {
    if uuid::Uuid::parse_str(&id).is_err() {
        return Err(Error::not_found());
    }
    let bytes = tokio::fs::read(state.0.data.join("avatars").join(format!("{id}.png")))
        .await
        .map_err(|_| Error::not_found())?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        bytes,
    )
        .into_response())
}
async fn logs(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    auth::context(&state, &headers).await?.owner()?;
    if id != "caddy" {
        apps::get(&state, &id).await?;
    }
    let mut output = String::new();
    for suffix in if id == "caddy" {
        vec![".log"]
    } else {
        vec![".stdout.log", ".stderr.log"]
    } {
        let path = state.0.data.join("logs").join(format!("{id}{suffix}"));
        if let Ok(mut file) = tokio::fs::File::open(path).await {
            use tokio::io::{AsyncReadExt, AsyncSeekExt};
            let size = file.metadata().await?.len();
            file.seek(std::io::SeekFrom::Start(size.saturating_sub(32768)))
                .await?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).await?;
            output.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    Ok(Json(json!({"text":output})))
}
pub async fn diagnostics(state: &State) -> Result<Value> {
    let settings = state.0.settings.read().await.clone();
    let url = url::Url::parse(&settings.public_url)?;
    let host = url.host_str().unwrap_or("localhost");
    let addresses = tokio::net::lookup_host((host, url.port_or_known_default().unwrap_or(443)))
        .await
        .map(|v| v.map(|a| a.to_string()).collect::<Vec<_>>())
        .unwrap_or_default();
    let mut ports = Vec::new();
    for port in [80u16, 443] {
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await;
        ports.push(json!({"port":port,"local_listener":matches!(result,Ok(Ok(_)))}));
    }
    let admin = caddy::admin_origin(&settings)?;
    let caddy = platform::http()
        .get(format!("{admin}/config/"))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());
    Ok(
        json!({"target":apps::target(),"data_dir":state.0.data.to_string_lossy(),"dns":addresses,"ports":ports,"caddy_reachable":caddy,"note":"Local checks cannot prove internet reachability. Point DNS at this computer’s public address and forward TCP 80/443 on your router. Networks behind CGNAT need a separately configured tunnel or reachable host."}),
    )
}
pub async fn backup(state: &State) -> Result<String> {
    snapshot(state, true).await
}
pub async fn snapshot(state: &State, resume: bool) -> Result<String> {
    let _guard = state.0.operations.lock().await;
    let enabled: Vec<String> = sqlx::query_scalar("SELECT id FROM apps WHERE enabled=1")
        .fetch_all(&state.0.db)
        .await?;
    for id in &enabled {
        apps::stop_inner(state, id).await?;
    }
    let result = async {
        let _personal = state.0.personal_files.read().await;
        let repositories = state.0.vcs_files.read().await;
        let temporary = tempfile::tempdir_in(state.0.data.join("staging"))?;
        let stage = temporary.path().to_owned();
        sqlx::query("VACUUM INTO ?")
            .bind(stage.join("loki.db").to_string_lossy().as_ref())
            .execute(&state.0.db)
            .await?;
        let source = state.0.data.clone();
        let output = stage.clone();
        let previous: Vec<(String, String)> =
            sqlx::query_as("SELECT id,previous FROM apps WHERE previous IS NOT NULL")
                .fetch_all(&state.0.db)
                .await?;
        let repo_ids: Vec<String> = sqlx::query_scalar("SELECT id FROM skald_repos")
            .fetch_all(&state.0.db)
            .await?;
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            crate::vcs::backup_copy(&source, &output, &repo_ids)?;
            std::fs::copy(source.join("identity.pem"), output.join("identity.pem"))?;
            // Without these keys a restored backup cannot open any sealed secret
            // or key vault entry.
            for name in ["skald-secret.key", "vault.key"] {
                let key = source.join(name);
                if key.is_file() {
                    std::fs::copy(key, output.join(name))?;
                }
            }
            for name in [
                "apps",
                "app-data",
                "avatars",
                "caddy",
                "sync/blobs",
                "personal-files",
                "git-repos",
                "git-lfs",
            ] {
                apps::copy_tree(&source.join(name), &output.join(name))?;
            }
            for (id, path) in previous {
                apps::copy_tree(
                    std::path::Path::new(&path),
                    &output.join("rollback-data").join(id),
                )?;
            }
            Ok(())
        })
        .await??;
        let name = format!("loki-{}-{}.zip", auth::now(), auth::id());
        let dest = state.0.data.join("backups").join(&name);
        drop(repositories);
        drop(_personal);
        tokio::task::spawn_blocking(move || {
            let output = tempfile::NamedTempFile::new_in(dest.parent().expect("backup directory"))?;
            zip_tree(temporary.path(), output.reopen()?)?;
            output.as_file().sync_all()?;
            output.persist_noclobber(dest)?;
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        Ok::<_, Error>(name)
    }
    .await;
    for id in enabled.into_iter().filter(|_| resume || result.is_err()) {
        if let Err(e) = apps::start_inner(state, &id).await {
            tracing::error!(app=%id,error=%e.message,"could not resume app after backup");
        }
    }
    let _ = caddy::apply(state).await;
    result
}
fn zip_tree(source: &std::path::Path, file: std::fs::File) -> anyhow::Result<()> {
    fn add(
        zip: &mut zip::ZipWriter<std::fs::File>,
        base: &std::path::Path,
        dir: &std::path::Path,
        total: &mut u64,
    ) -> anyhow::Result<()> {
        for item in std::fs::read_dir(dir)? {
            let item = item?;
            let path = item.path();
            if path.is_dir() {
                add(zip, base, &path, total)?;
            } else {
                let name = path
                    .strip_prefix(base)?
                    .to_string_lossy()
                    .replace('\\', "/");
                let size = path.metadata()?.len();
                *total = total.saturating_add(size);
                anyhow::ensure!(
                    *total <= crate::storage::BACKUP_MAX,
                    "Backup exceeds 100 GiB"
                );
                let compression = if name.starts_with("skald-repos/")
                    || name.starts_with("git-lfs/")
                    || name.ends_with(".pack")
                {
                    zip::CompressionMethod::Stored
                } else {
                    zip::CompressionMethod::Deflated
                };
                let options = zip::write::SimpleFileOptions::default()
                    .large_file(size >= u32::MAX as u64 - 65536)
                    .compression_method(compression);
                #[cfg(unix)]
                let options = {
                    use std::os::unix::fs::PermissionsExt;
                    options.unix_permissions(path.metadata()?.permissions().mode())
                };
                zip.start_file(name, options)?;
                let mut file = std::fs::File::open(path)?;
                std::io::copy(&mut file, zip)?;
            }
        }
        Ok(())
    }
    let mut zip = zip::ZipWriter::new(file);
    add(&mut zip, source, source, &mut 0)?;
    zip.finish()?;
    Ok(())
}
async fn backup_download(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    auth::context(&state, &headers).await?.owner()?;
    if !apps::safe_relative(&id)
        || id.contains('/')
        || !id.starts_with("loki-")
        || !id.ends_with(".zip")
    {
        return Err(Error::not_found());
    }
    let file = tokio::fs::File::open(state.0.data.join("backups").join(&id)).await?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{id}\""),
        )
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(file)))?)
}

async fn gateway_route(state: &State, id: &str) -> Result<String> {
    sqlx::query_scalar("SELECT hostname FROM routes WHERE id=? AND enabled=1 AND gated=1")
        .bind(id)
        .fetch_optional(&state.0.db)
        .await?
        .ok_or_else(Error::not_found)
}
async fn gateway_check(
    ExtractState(state): ExtractState<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response> {
    let host = gateway_route(&state, &id).await?;
    if auth::allowed(&state, None, &id, "access").await? {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let jar = CookieJar::from_headers(&headers);
    if let Some(cookie) = jar.get("__Host-loki_gateway") {
        let uid: Option<String> = sqlx::query_scalar(
            "SELECT user_id FROM gateway_sessions WHERE id=? AND resource=? AND expires>?",
        )
        .bind(auth::digest(cookie.value()))
        .bind(&id)
        .bind(auth::now())
        .fetch_optional(&state.0.db)
        .await?;
        if let Some(uid) = uid {
            let user: Option<auth::User> = sqlx::query_as("SELECT * FROM users WHERE id=?")
                .bind(uid)
                .fetch_optional(&state.0.db)
                .await?;
            if auth::allowed(&state, user.as_ref(), &id, "access").await? {
                return Ok(StatusCode::NO_CONTENT.into_response());
            }
        }
    }
    Ok(Redirect::temporary(&format!("https://{host}/_loki/start")).into_response())
}
async fn gateway_start(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
) -> Result<Response> {
    let id = headers
        .get("x-loki-resource")
        .and_then(|h| h.to_str().ok())
        .ok_or_else(Error::forbidden)?;
    let host = gateway_route(&state, id).await?;
    let raw = auth::random();
    let verifier = auth::random();
    sqlx::query("INSERT INTO gateway_flows(id,resource,verifier,expires) VALUES(?,?,?,?)")
        .bind(auth::digest(&raw))
        .bind(id)
        .bind(&verifier)
        .bind(auth::now() + 300)
        .execute(&state.0.db)
        .await?;
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    let issuer = state.0.settings.read().await.public_url.clone();
    let mut url = url::Url::parse(&format!("{issuer}/oidc/authorize"))?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", format!("gateway-{id}")),
        ("redirect_uri", format!("https://{host}/_loki/callback")),
        ("response_type", "code".into()),
        ("scope", "openid".into()),
        ("state", raw.clone()),
        ("nonce", auth::random()),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256".into()),
    ]);
    let cookie = Cookie::build(("__Host-loki_flow", raw))
        .http_only(true)
        .secure(true)
        .same_site(SameSite::Lax)
        .path("/")
        .max_age(time::Duration::minutes(5))
        .build();
    Ok((
        CookieJar::from_headers(&headers).add(cookie),
        Redirect::to(url.as_str()),
    )
        .into_response())
}
#[derive(Deserialize)]
struct Callback {
    state: String,
    code: String,
}
async fn gateway_callback(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    Query(query): Query<Callback>,
) -> Result<Response> {
    let id = headers
        .get("x-loki-resource")
        .and_then(|h| h.to_str().ok())
        .ok_or_else(Error::forbidden)?;
    let host = gateway_route(&state, id).await?;
    let jar = CookieJar::from_headers(&headers);
    if !jar
        .get("__Host-loki_flow")
        .is_some_and(|c| auth::equal(c.value(), &query.state))
    {
        return Err(Error::forbidden());
    }
    let mut tx = state.0.db.begin().await?;
    let verifier: String = sqlx::query_scalar(
        "DELETE FROM gateway_flows WHERE id=? AND resource=? AND expires>? RETURNING verifier",
    )
    .bind(auth::digest(&query.state))
    .bind(id)
    .bind(auth::now())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(Error::forbidden)?;
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    let (uid, login_session): (String, Option<String>) = sqlx::query_as("DELETE FROM codes WHERE id=? AND client=? AND redirect=? AND challenge=? AND expires>? AND auth_version=(SELECT auth_version FROM users WHERE users.id=codes.user_id) RETURNING user_id,login_session").bind(auth::digest(&query.code)).bind(format!("gateway-{id}")).bind(format!("https://{host}/_loki/callback")).bind(challenge).bind(auth::now()).fetch_optional(&mut *tx).await?.ok_or_else(Error::forbidden)?;
    let raw = auth::random();
    let expires = auth::app_session(&mut tx, &raw, id, &uid, login_session.as_deref()).await?;
    tx.commit().await?;
    let user: auth::User = sqlx::query_as("SELECT * FROM users WHERE id=?")
        .bind(uid)
        .fetch_one(&state.0.db)
        .await?;
    if !auth::allowed(&state, Some(&user), id, "access").await? {
        return Err(Error::forbidden());
    }
    let cookie = Cookie::build(("__Host-loki_gateway", raw))
        .http_only(true)
        .secure(true)
        .same_site(SameSite::Lax)
        .path("/")
        .max_age(time::Duration::seconds(expires - auth::now()))
        .build();
    Ok((jar.add(cookie), Redirect::to("/")).into_response())
}
async fn backup_import(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<Value>> {
    let ctx = auth::context(&state, &headers).await?;
    let user = ctx.owner()?;
    let name = format!("loki-import-{}.zip", auth::id());
    let path = state.0.data.join("staging").join(&name);
    let result=async{
        let mut output=tokio::fs::File::create(&path).await?;let mut bytes=0u64;
        let mut field=multipart.next_field().await?.ok_or_else(||Error::bad("Select a backup archive."))?;
        while let Some(chunk)=field.chunk().await?{bytes+=chunk.len()as u64;if bytes>2147483648{return Err(Error::bad("Backup upload exceeds 2 GiB. Use the offline restore command for larger archives."));}output.write_all(&chunk).await?;}
        output.flush().await?;drop(output);
        let candidate=path.clone();tokio::task::spawn_blocking(move||crate::storage::validate_backup(&candidate)).await?.map_err(|_|Error::bad("This is not a valid LOKI backup archive."))?;
        tokio::fs::rename(&path,state.0.data.join("backups").join(&name)).await?;state.audit(&user.id,"backup-import",&name).await?;
        Ok::<_,Error>(Json(json!({"file":name})))
    }.await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(path).await;
    }
    result
}
