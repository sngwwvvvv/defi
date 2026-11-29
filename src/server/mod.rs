//! axum server: application state, routes, and bearer-token auth.

use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;

use crate::signals::Mode;
use crate::store::Db;

pub mod error;
mod read;
mod write;

pub use error::ApiError;

/// Shared state handed to every route.
#[derive(Clone)]
pub struct AppState {
    db: Db,
    token: String,
    mode: Mode,
}

impl AppState {
    pub fn new(db: Db, token: impl Into<String>, mode: Mode) -> Self {
        Self {
            db,
            token: token.into(),
            mode,
        }
    }
}

/// Build the router: `/health` is public, everything under `/v1` needs the token.
pub fn router(state: AppState) -> Router {
    let public = Router::new().route("/health", get(health));
    let private = Router::new()
        .route("/v1/version", get(version))
        .route("/v1/signals", get(read::list_signals))
        .route("/v1/signals/{id}", get(read::signal_detail))
        .route("/v1/signals/{id}/skip", post(write::skip))
        .route("/v1/positions", get(read::list_positions).post(write::fill))
        .route("/v1/positions/{id}/close", post(write::close))
        .route("/v1/positions/{id}/void", post(write::void))
        .route("/v1/nav", get(read::nav).post(write::record_nav))
        .route("/v1/pools/{address}/snapshot", get(read::pool_snapshot))
        .route("/v1/brief", get(read::brief))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_token));

    public.merge(private).with_state(state)
}

async fn health(State(state): State<AppState>) -> Response {
    let healthy = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(state.db.pool())
        .await
        .is_ok();
    if healthy {
        (
            StatusCode::OK,
            Json(Health {
                status: "ok",
                db: "ok",
            }),
        )
            .into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(Health {
                status: "error",
                db: "error",
            }),
        )
            .into_response()
    }
}

async fn version(State(state): State<AppState>) -> Json<Version> {
    Json(Version {
        version: env!("CARGO_PKG_VERSION"),
        git_sha: env!("DEFI_GIT_SHA"),
        mode: state.mode.as_str(),
    })
}

async fn require_token(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let header = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    let authorized = header
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|token| token == state.token);

    if authorized {
        next.run(request).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "unauthorized" })),
        )
            .into_response()
    }
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    db: &'static str,
}

#[derive(Serialize)]
struct Version {
    version: &'static str,
    git_sha: &'static str,
    mode: &'static str,
}
