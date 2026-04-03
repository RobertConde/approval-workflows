use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use uuid::Uuid;

use crate::api::error::AppError;
use crate::api::AppState;
use crate::models::run::{
    NodeResponse, RunDetailResponse, RunSummaryResponse, StepNode, WorkflowRun,
};
use crate::workflow::engine;

pub async fn list_runs(
    State(state): State<AppState>,
) -> Result<impl IntoResponse, AppError> {
    let runs = WorkflowRun::list(&state.db).await?;
    let mut summaries = Vec::with_capacity(runs.len());

    for run in runs {
        let (current_step_id, variables) = head_info(&state, &run).await?;
        let summary = build_summary(&state, &run.workflow_id, &variables);

        summaries.push(RunSummaryResponse {
            id: run.id,
            workflow_id: run.workflow_id,
            status: run.status,
            current_step_id,
            summary,
            created_at: run.created_at,
        });
    }

    Ok(Json(summaries))
}

pub async fn get_run(
    State(state): State<AppState>,
    Path(run_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    let run = require_run(&state, run_id).await?;
    let (current_step_id, variables) = head_info(&state, &run).await?;

    Ok(Json(RunDetailResponse {
        id: run.id,
        workflow_id: run.workflow_id,
        status: run.status,
        current_step_id,
        variables,
        head_node_id: run.head_node_id,
        created_at: run.created_at,
        updated_at: run.updated_at,
    }))
}

pub async fn get_history(
    State(state): State<AppState>,
    Path(run_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    require_run(&state, run_id).await?;
    let nodes = StepNode::list_for_run(&state.db, run_id).await?;
    let response: Vec<NodeResponse> = nodes.into_iter().map(NodeResponse::from).collect();
    Ok(Json(response))
}

pub async fn cancel_run(
    State(state): State<AppState>,
    Path(run_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    let run = require_run(&state, run_id).await?;
    if run.status != "active" {
        return Ok(StatusCode::CONFLICT);
    }
    WorkflowRun::set_status(&state.db, run_id, "cancelled").await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct RevertRequest {
    pub node_id: Uuid,
}

pub async fn revert_run(
    State(state): State<AppState>,
    Path(run_id): Path<Uuid>,
    Json(body): Json<RevertRequest>,
) -> Result<impl IntoResponse, AppError> {
    let run = require_run(&state, run_id).await?;
    let workflow = require_workflow(&state, &run.workflow_id)?;
    engine::revert(&state.db, &state.config, workflow, run_id, body.node_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct RevertWithEditRequest {
    pub node_id: Uuid,
    pub variables: HashMap<String, Value>,
}

pub async fn revert_run_with_edit(
    State(state): State<AppState>,
    Path(run_id): Path<Uuid>,
    Json(body): Json<RevertWithEditRequest>,
) -> Result<impl IntoResponse, AppError> {
    let run = require_run(&state, run_id).await?;
    let workflow = require_workflow(&state, &run.workflow_id)?;
    engine::revert_with_edit(
        &state.db,
        &state.config,
        workflow,
        run_id,
        body.node_id,
        body.variables,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- helpers ---

async fn require_run(state: &AppState, run_id: Uuid) -> Result<WorkflowRun, AppError> {
    WorkflowRun::get(&state.db, run_id)
        .await?
        .ok_or_else(|| AppError::from(anyhow::anyhow!("run {run_id} not found")))
}

fn require_workflow<'a>(state: &'a AppState, workflow_id: &str) -> Result<&'a crate::workflow::types::Workflow, AppError> {
    state
        .workflows
        .get(workflow_id)
        .ok_or_else(|| AppError::from(anyhow::anyhow!("workflow '{workflow_id}' not found")))
}

/// Returns (current_step_id, current_variables) for a run's head node.
async fn head_info(
    state: &AppState,
    run: &WorkflowRun,
) -> anyhow::Result<(Option<String>, Value)> {
    match run.head_node_id {
        None => Ok((None, Value::Object(Default::default()))),
        Some(id) => {
            let node = StepNode::get(&state.db, id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("head node not found"))?;

            // The "current" step is the one AFTER the last completed step.
            let next_step_id = node.step_id.as_ref().and_then(|sid| {
                let workflow = state.workflows.get(&run.workflow_id)?;
                let idx = workflow.steps.iter().position(|s| &s.id == sid)?;
                workflow.steps.get(idx + 1).map(|s| s.id.clone())
            });

            Ok((next_step_id, node.variables))
        }
    }
}

fn build_summary(
    state: &AppState,
    workflow_id: &str,
    variables: &Value,
) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    let Some(workflow) = state.workflows.get(workflow_id) else {
        return map;
    };
    for field in &workflow.summary {
        let value = variables
            .get(&field.var)
            .cloned()
            .unwrap_or(Value::Null);
        map.insert(field.label.clone(), value);
    }
    map
}
