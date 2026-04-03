use std::sync::Arc;

use anyhow::{Context, Result};
use approval_workflows::{api::AppState, config::Config, db, workflow};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let config = Config::load("config.yaml")?;

    let pool = db::connect(&config.database.url)
        .await
        .context("failed to connect to database")?;

    let workflows = workflow::load_workflows(&config.workflows_dir)
        .context("failed to load workflows")?;

    let workflow_count = workflows.len();
    let state = AppState {
        db: pool,
        workflows: Arc::new(workflows),
        config: Arc::new(config.clone()),
    };

    let addr = format!("{}:{}", config.server.host, config.server.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("failed to bind to {addr}"))?;

    tracing::info!(%addr, workflows = workflow_count, "server started");

    axum::serve(listener, approval_workflows::api::router(state)).await?;
    Ok(())
}
