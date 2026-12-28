//! Whether connected services answer. A route being enabled only says that LOKI
//! forwards to a service, so each enabled route's upstream is asked regularly.
//!
//! Results live in memory: after a restart every service is simply asked again.
use crate::{State, auth};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

/// Between checks while everything answers.
const EVERY: Duration = Duration::from_secs(30);
/// Between checks while something is down, to notice sooner that it is back.
const EVERY_WHILE_DOWN: Duration = Duration::from_secs(10);
/// An answer that takes longer than this counts as slow.
const SLOW: Duration = Duration::from_secs(2);
const TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait before believing that a service is down.
const SECOND_TRY: Duration = Duration::from_secs(2);
const AT_ONCE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Up,
    Slow,
    /// It answers, but with a server error.
    Failing,
    Down,
}

#[derive(Clone, Debug)]
pub struct Health {
    status: Status,
    upstream: String,
    /// When it last answered, if it has since LOKI started.
    responded: Option<i64>,
}
impl Health {
    /// What everyone who can open the service may know. Only a service that is
    /// down says when it last answered: for the others that is just now, and a
    /// time that moved with every check would look like a change to every page.
    pub fn view(&self) -> Value {
        match self.status {
            Status::Up => json!({"status":"up"}),
            Status::Slow => json!({"status":"slow"}),
            Status::Failing => json!({"status":"failing"}),
            Status::Down => json!({"status":"down","responded":self.responded}),
        }
    }
}

/// Checks enabled routes for as long as LOKI runs.
pub async fn maintain(state: State) {
    let client = client();
    loop {
        if !state.0.maintenance.load(Ordering::SeqCst) {
            check(&state, &client).await;
        }
        let down = state
            .0
            .health
            .lock()
            .unwrap()
            .values()
            .any(|health| health.status == Status::Down);
        let pause = if down { EVERY_WHILE_DOWN } else { EVERY };
        // Changing a route asks for a check right away.
        let _ = tokio::time::timeout(pause, state.0.health_wake.notified()).await;
    }
}

/// Forgets what was known about a route, and asks again soon.
pub fn recheck(state: &State, route: &str) {
    state.0.health.lock().unwrap().remove(route);
    state.0.health_wake.notify_one();
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .timeout(TIMEOUT)
        .no_proxy()
        // This only asks whether something answers. Nothing is sent or read, and
        // services on a home network often have certificates of their own.
        .danger_accept_invalid_certs(true)
        .user_agent("LOKI health check")
        .build()
        .expect("TLS client")
}

/// Asks every enabled route's upstream once.
pub async fn check(state: &State, client: &reqwest::Client) {
    let routes: Vec<(String, String)> =
        match sqlx::query_as("SELECT id,upstream FROM routes WHERE enabled=1")
            .fetch_all(&state.0.db)
            .await
        {
            Ok(routes) => routes,
            Err(error) => {
                tracing::warn!(%error, "could not read routes to check");
                return;
            }
        };
    let results: Vec<_> = futures_util::stream::iter(routes)
        .map(|(id, upstream)| async move {
            let status = ask(client, &upstream).await;
            (id, upstream, status)
        })
        .buffer_unordered(AT_ONCE)
        .collect()
        .await;
    let changed = {
        let mut known = state.0.health.lock().unwrap();
        let mut next = HashMap::new();
        for (id, upstream, status) in results {
            let responded = if status == Status::Down {
                known
                    .get(&id)
                    .filter(|old| old.upstream == upstream)
                    .and_then(|old| old.responded)
            } else {
                Some(auth::now())
            };
            next.insert(
                id,
                Health {
                    status,
                    upstream,
                    responded,
                },
            );
        }
        let changed = next.len() != known.len()
            || next
                .iter()
                .any(|(id, health)| known.get(id).is_none_or(|old| old.status != health.status));
        *known = next;
        changed
    };
    if changed {
        state.changed();
    }
}

async fn ask(client: &reqwest::Client, upstream: &str) -> Status {
    match ask_once(client, upstream).await {
        // One lost connection, such as during a restart, is not worth an alarm.
        Status::Down => {
            tokio::time::sleep(SECOND_TRY).await;
            ask_once(client, upstream).await
        }
        status => status,
    }
}
async fn ask_once(client: &reqwest::Client, upstream: &str) -> Status {
    let started = Instant::now();
    match client.get(upstream).send().await {
        Err(_) => Status::Down,
        Ok(response) if response.status().is_server_error() => Status::Failing,
        Ok(_) if started.elapsed() > SLOW => Status::Slow,
        Ok(_) => Status::Up,
    }
}
