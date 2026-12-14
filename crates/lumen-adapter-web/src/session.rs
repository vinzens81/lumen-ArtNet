//! Sessions by cookie, and the configuration lock: a client that unlocked setup with the PIN stays unlocked until
//! all clients are locked again (the lock epoch of the access service changes).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderValue, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use lumen_application::AppError;

use crate::error::ApiError;
use crate::AppState;

const COOKIE: &str = "LUMEN_SESSION";

/// Unlock epochs by session id.
#[derive(Default)]
pub struct Sessions {
    unlocked: Mutex<HashMap<String, u64>>,
}

impl Sessions {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, u64>> {
        self.unlocked.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn unlock(&self, session: &SessionId, epoch: u64) {
        self.map().insert(session.0.clone(), epoch);
    }

    pub fn lock(&self, session: &SessionId) {
        self.map().remove(&session.0);
    }

    pub fn epoch(&self, session: &SessionId) -> Option<u64> {
        self.map().get(&session.0).copied()
    }
}

/// The session of a request, created on the first request of a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionId(pub String);

impl<S: Send + Sync> FromRequestParts<S> for SessionId {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<SessionId>()
            .cloned()
            .ok_or_else(|| ApiError(AppError::Internal("session middleware missing".into())))
    }
}

fn new_id() -> String {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).expect("the operating system has no random numbers");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn cookie_value(request: &Request) -> Option<String> {
    request
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, value)| *name == COOKIE && value.len() == 48 && value.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|(_, value)| value.to_string())
}

/// Gives every request a session; a new one is sent to the client as cookie.
pub async fn sessions(mut request: Request, next: Next) -> Response {
    let existing = cookie_value(&request);
    let id = existing.clone().unwrap_or_else(new_id);
    request.extensions_mut().insert(SessionId(id.clone()));
    let mut response = next.run(request).await;
    if existing.is_none() {
        let cookie = format!("{COOKIE}={id}; Path=/; HttpOnly; SameSite=Lax");
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
    response
}

pub fn is_unlocked(state: &AppState, session: &SessionId) -> bool {
    let access = &state.services.access;
    !access.pin_set() || state.sessions.epoch(session) == Some(access.lock_epoch())
}

pub fn require_unlocked(state: &AppState, session: &SessionId) -> Result<(), ApiError> {
    if is_unlocked(state, session) { Ok(()) } else { Err(ApiError(AppError::Locked(crate::error::LOCKED.into()))) }
}

/// Paths that stay open while setup is locked: show operation, and `PUT /api/mode`, which checks the lock itself
/// because only leaving show mode needs the PIN.
fn open_while_locked(path: &str) -> bool {
    path.starts_with("/api/playback/")
        || matches!(path, "/api/output/master" | "/api/output/blackout" | "/api/mode" | "/api/access/unlock" | "/api/access/lock")
}

/// Rejects configuration changes from clients that have not unlocked setup with the PIN.
pub async fn config_lock(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let read = matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    let path = request.uri().path();
    if !read && path.starts_with("/api/") && !open_while_locked(path) {
        let session = request.extensions().get::<SessionId>().cloned().unwrap_or(SessionId(String::new()));
        if let Err(e) = require_unlocked(&state, &session) {
            return e.into_response();
        }
    }
    next.run(request).await
}

pub type SharedSessions = Arc<Sessions>;
