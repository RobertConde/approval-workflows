use anyhow::{bail, Context};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use serde_json::Value;
use std::collections::HashMap;

use crate::api::error::AppError;
use crate::api::AppState;
use crate::formbricks::types::WebhookPayload;
use crate::formbricks::webhook::verify_signature;
use crate::models::run::WorkflowRun;
use crate::workflow::engine;
use crate::workflow::types::{StepKind, Workflow};

pub async fn handle(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, AppError> {
    // --- Signature verification ---
    // Skip when webhook_secret is empty (older Formbricks that don't sign payloads).
    if !state.config.formbricks.webhook_secret.is_empty() {
        let webhook_id = header_str(&headers, "webhook-id")?;
        let webhook_timestamp = header_str(&headers, "webhook-timestamp")?;
        let webhook_signature = header_str(&headers, "webhook-signature")?;

        verify_signature(
            &state.config.formbricks.webhook_secret,
            &webhook_id,
            &webhook_timestamp,
            &body,
            &webhook_signature,
        )?;
    }

    // --- Parse payload ---
    let payload: WebhookPayload = serde_json::from_slice(&body)?;

    if payload.event != "responseFinished" {
        return Ok(StatusCode::OK);
    }

    let survey_id = &payload.data.survey_id;
    let response_data = &payload.data.data;

    // --- Route: existing run or new run? ---
    if let Some((run, workflow, step_id)) =
        find_existing_run(&state, survey_id, response_data).await?
    {
        let captured = capture_variables(&workflow, &step_id, response_data)?;
        engine::complete_submission_step(
            &state.db,
            &state.config,
            &workflow,
            &run,
            &step_id,
            captured,
        )
        .await?;
    } else if let Some((workflow, step_id)) = find_new_run_workflow(&state, survey_id) {
        let run = engine::create_run(&state.db, &workflow.id).await?;
        let mut captured = capture_variables(&workflow, &step_id, response_data)?;
        // Inject _run_id before completing the step.
        captured.insert("_run_id".to_string(), Value::String(run.id.to_string()));
        engine::complete_submission_step(
            &state.db,
            &state.config,
            &workflow,
            &run,
            &step_id,
            captured,
        )
        .await?;
    } else {
        tracing::warn!(%survey_id, "received webhook for unknown survey");
    }

    Ok(StatusCode::OK)
}

/// Looks for an active run that is paused waiting for a submission on `survey_id`,
/// identified by a `run-id-field` hidden field in the response data.
async fn find_existing_run(
    state: &AppState,
    survey_id: &str,
    response_data: &HashMap<String, Value>,
) -> anyhow::Result<Option<(WorkflowRun, Workflow, String)>> {
    for workflow in state.workflows.values() {
        for step in &workflow.steps {
            if let StepKind::FormbricksSubmission {
                from,
                run_id_field: Some(run_id_field),
                ..
            } = &step.kind
            {
                if from != survey_id {
                    continue;
                }
                if let Some(run_id_value) = response_data.get(run_id_field) {
                    if let Some(run_id_str) = run_id_value.as_str() {
                        if let Ok(run_id) = run_id_str.parse::<uuid::Uuid>() {
                            if let Some(run) = WorkflowRun::get(&state.db, run_id).await? {
                                if run.status == "active" {
                                    return Ok(Some((run, workflow.clone(), step.id.clone())));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(None)
}

/// Finds a workflow whose first step is a `formbricks-submission` for `survey_id`
/// with no `run-id-field` (i.e., it starts a new run).
fn find_new_run_workflow(
    state: &AppState,
    survey_id: &str,
) -> Option<(Workflow, String)> {
    for workflow in state.workflows.values() {
        if let Some(first_step) = workflow.steps.first() {
            if let StepKind::FormbricksSubmission {
                from,
                run_id_field: None,
                ..
            } = &first_step.kind
            {
                if from == survey_id {
                    return Some((workflow.clone(), first_step.id.clone()));
                }
            }
        }
    }
    None
}

fn capture_variables(
    workflow: &Workflow,
    step_id: &str,
    response_data: &HashMap<String, Value>,
) -> anyhow::Result<HashMap<String, Value>> {
    let step = workflow
        .steps
        .iter()
        .find(|s| s.id == step_id)
        .with_context(|| format!("step '{step_id}' not found in workflow"))?;

    let capture_fields = match &step.kind {
        StepKind::FormbricksSubmission { capture, .. } => capture,
        _ => bail!("step '{step_id}' is not a formbricks-submission"),
    };

    let mut vars = HashMap::new();
    for field in capture_fields {
        if let Some(value) = response_data.get(&field.id) {
            vars.insert(field.as_var.clone(), value.clone());
        }
    }
    Ok(vars)
}

fn header_str(headers: &HeaderMap, name: &str) -> anyhow::Result<String> {
    headers
        .get(name)
        .with_context(|| format!("missing header: {name}"))?
        .to_str()
        .with_context(|| format!("invalid header value for: {name}"))
        .map(|s| s.to_string())
}
