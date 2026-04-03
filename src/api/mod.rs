mod admin;
pub mod error;
mod webhook;

use std::collections::HashMap;
use std::sync::Arc;

use axum::routing::{get, post};
use axum::Router;
use sqlx::PgPool;

use crate::config::Config;
use crate::workflow::types::Workflow;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub workflows: Arc<HashMap<String, Workflow>>,
    pub config: Arc<Config>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/webhook/formbricks", post(webhook::handle))
        .route("/api/runs", get(admin::list_runs))
        .route("/api/runs/{run_id}", get(admin::get_run))
        .route("/api/runs/{run_id}/history", get(admin::get_history))
        .route("/api/runs/{run_id}/cancel", post(admin::cancel_run))
        .route("/api/runs/{run_id}/revert", post(admin::revert_run))
        .route(
            "/api/runs/{run_id}/revert-with-edit",
            post(admin::revert_run_with_edit),
        )
        .with_state(state)
}
