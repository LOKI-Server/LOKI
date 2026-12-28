//! `GET /api/events`: tells an open dashboard when what it shows has changed.
//!
//! Something changing on the server wakes every stream. Each one then works out its
//! own person's dashboard state again and speaks up only if that differs, so nobody
//! can tell from the timing that something they can't see has changed. The event
//! carries only a fingerprint; the page fetches the state itself.
use crate::{Error, Result, State, auth};
use axum::{
    extract::State as ExtractState,
    http::{HeaderMap, StatusCode},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use std::{convert::Infallible, sync::atomic::Ordering, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, watch};

/// Changes come in bursts, so a stream waits this long and looks once.
const SETTLE: Duration = Duration::from_millis(500);
/// Looks again now and then anyway, which also notices a session that expired.
const AT_LEAST_EVERY: Duration = Duration::from_secs(60);

struct Follower {
    state: State,
    headers: HeaderMap,
    changes: watch::Receiver<u64>,
    /// What the page was last told.
    told: String,
    first: bool,
    ended: bool,
    _permit: OwnedSemaphorePermit,
}

pub(super) async fn events(
    ExtractState(state): ExtractState<State>,
    headers: HeaderMap,
) -> Result<Response> {
    auth::context(&state, &headers).await?.approved()?;
    let permit = state.0.live.clone().try_acquire_owned().map_err(|_| {
        Error::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Too many pages are open for live updates.",
        )
    })?;
    let follower = Follower {
        changes: state.0.changes.subscribe(),
        state,
        headers,
        told: String::new(),
        first: true,
        ended: false,
        _permit: permit,
    };
    let events = futures_util::stream::unfold(follower, |mut follower| async {
        let event = follower.next().await?;
        Some((Ok::<_, Infallible>(event), follower))
    });
    Ok(Sse::new(events)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
        .into_response())
}

impl Follower {
    /// The next thing to tell the page. `None` closes the stream; the page connects
    /// again by itself, once LOKI is back.
    async fn next(&mut self) -> Option<Event> {
        loop {
            if self.ended {
                return None;
            }
            if !std::mem::take(&mut self.first) {
                if let Ok(Err(_)) =
                    tokio::time::timeout(AT_LEAST_EVERY, self.changes.changed()).await
                {
                    return None;
                }
                // Open streams would hold up shutting down.
                if self.state.0.maintenance.load(Ordering::SeqCst) {
                    return None;
                }
                tokio::time::sleep(SETTLE).await;
            }
            if self.state.0.maintenance.load(Ordering::SeqCst) {
                return None;
            }
            // Before looking: a change made meanwhile must wake the next round.
            self.changes.borrow_and_update();
            match self.fingerprint().await {
                Ok(now) if now != self.told => {
                    self.told.clone_from(&now);
                    return Some(Event::default().event("state").data(now));
                }
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.status,
                        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                    ) =>
                {
                    self.ended = true;
                    return Some(Event::default().event("ended").data("signed out"));
                }
                // Anything else is logged already and may pass by the next look.
                Err(_) => {}
            }
        }
    }
    async fn fingerprint(&self) -> Result<String> {
        auth::context(&self.state, &self.headers)
            .await?
            .approved()?;
        let state = super::dashboard_state(&self.state, &self.headers).await?;
        Ok(state["rev"].as_str().unwrap_or_default().to_owned())
    }
}
