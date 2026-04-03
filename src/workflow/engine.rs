use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::config::Config;
use crate::email;
use crate::formbricks::link::build_prefilled_url;
use crate::models::run::{StepNode, WorkflowRun};
use crate::workflow::types::{StepKind, Workflow};

/// Creates a new workflow run and returns it. No step nodes are created yet.
pub async fn create_run(pool: &PgPool, workflow_id: &str) -> Result<WorkflowRun> {
    WorkflowRun::create(pool, workflow_id).await
}

/// Called when a Formbricks submission arrives that completes a step.
///
/// `captured_vars` are the values extracted from the form response, merged on
/// top of the current variable snapshot. Then all subsequent synchronous steps
/// are executed until the next `formbricks-submission` pause or end of workflow.
pub async fn complete_submission_step(
    pool: &PgPool,
    config: &Config,
    workflow: &Workflow,
    run: &WorkflowRun,
    step_id: &str,
    captured_vars: HashMap<String, Value>,
) -> Result<()> {
    // Build new variable snapshot from current head (or empty if first step).
    let base_vars = match run.head_node_id {
        Some(id) => {
            let node = StepNode::get(pool, id)
                .await?
                .context("head node not found")?;
            json_to_map(node.variables)
        }
        None => HashMap::new(),
    };

    let mut vars = base_vars;
    vars.extend(captured_vars);

    // Ensure _run_id is always present.
    vars.entry("_run_id".to_string())
        .or_insert_with(|| Value::String(run.id.to_string()));

    let variables = Value::Object(vars.into_iter().collect());
    let node = StepNode::create(pool, run.id, run.head_node_id, Some(step_id), &variables).await?;
    WorkflowRun::set_head(pool, run.id, node.id).await?;

    advance(pool, config, workflow, run.id).await
}

/// Advances a run by executing all synchronous steps starting from the step
/// after the current head node. Stops at the next `formbricks-submission` step
/// or at the end of the workflow.
pub async fn advance(
    pool: &PgPool,
    config: &Config,
    workflow: &Workflow,
    run_id: Uuid,
) -> Result<()> {
    let run = WorkflowRun::get(pool, run_id)
        .await?
        .context("run not found")?;

    let head_node = match run.head_node_id {
        Some(id) => StepNode::get(pool, id).await?.context("head node not found")?,
        None => bail!("advance called on run with no head node"),
    };

    // Find the index of the step that was just completed.
    let current_idx = workflow
        .steps
        .iter()
        .position(|s| Some(&s.id) == head_node.step_id.as_ref())
        .context("current step not found in workflow definition")?;

    let mut vars = json_to_map(head_node.variables.clone());
    let mut prev_node_id = head_node.id;

    for step in &workflow.steps[current_idx + 1..] {
        match &step.kind {
            StepKind::FormbricksSubmission { .. } => {
                // Pause here; wait for the next webhook.
                return Ok(());
            }

            StepKind::FormbricksPrefilledLink {
                from: survey_id,
                as_var,
                fill_in,
                hidden,
            } => {
                let url = build_prefilled_url(
                    &config.formbricks.base_url,
                    survey_id,
                    fill_in,
                    hidden,
                    &vars,
                );
                vars.insert(as_var.clone(), Value::String(url));
                let snapshot = Value::Object(vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
                let node = StepNode::create(pool, run_id, Some(prev_node_id), Some(&step.id), &snapshot).await?;
                WorkflowRun::set_head(pool, run_id, node.id).await?;
                prev_node_id = node.id;
            }

            StepKind::SendEmail { addressed, template } => {
                email::send(config, addressed, template, &vars).await?;
                let snapshot = Value::Object(vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
                let node = StepNode::create(pool, run_id, Some(prev_node_id), Some(&step.id), &snapshot).await?;
                WorkflowRun::set_head(pool, run_id, node.id).await?;
                prev_node_id = node.id;
            }
        }
    }

    // Reached end of workflow.
    WorkflowRun::set_status(pool, run_id, "completed").await?;
    Ok(())
}

/// Reverts a run's head to `target_node_id` and re-advances from there.
pub async fn revert(
    pool: &PgPool,
    config: &Config,
    workflow: &Workflow,
    run_id: Uuid,
    target_node_id: Uuid,
) -> Result<()> {
    verify_node_belongs_to_run(pool, run_id, target_node_id).await?;
    WorkflowRun::set_head(pool, run_id, target_node_id).await?;
    advance(pool, config, workflow, run_id).await
}

/// Reverts to `target_node_id`, applies `variable_overrides` on top of that
/// node's snapshot, inserts a manual-override node, and re-advances.
pub async fn revert_with_edit(
    pool: &PgPool,
    config: &Config,
    workflow: &Workflow,
    run_id: Uuid,
    target_node_id: Uuid,
    variable_overrides: HashMap<String, Value>,
) -> Result<()> {
    verify_node_belongs_to_run(pool, run_id, target_node_id).await?;

    let target = StepNode::get(pool, target_node_id)
        .await?
        .context("target node not found")?;

    let mut vars = json_to_map(target.variables);
    vars.extend(variable_overrides);
    let snapshot = Value::Object(vars.into_iter().collect());

    // step_id = same as target so advance() knows where to continue from.
    let override_node = StepNode::create(
        pool,
        run_id,
        Some(target_node_id),
        target.step_id.as_deref(),
        &snapshot,
    )
    .await?;

    WorkflowRun::set_head(pool, run_id, override_node.id).await?;
    advance(pool, config, workflow, run_id).await
}

async fn verify_node_belongs_to_run(pool: &PgPool, run_id: Uuid, node_id: Uuid) -> Result<()> {
    let node = StepNode::get(pool, node_id)
        .await?
        .context("node not found")?;
    if node.run_id != run_id {
        bail!("node {node_id} does not belong to run {run_id}");
    }
    Ok(())
}

fn json_to_map(value: Value) -> HashMap<String, Value> {
    match value {
        Value::Object(map) => map.into_iter().collect(),
        _ => HashMap::new(),
    }
}
