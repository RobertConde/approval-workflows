use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WorkflowRun {
    pub id: Uuid,
    pub workflow_id: String,
    pub status: String,
    pub head_node_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StepNode {
    pub id: Uuid,
    pub run_id: Uuid,
    pub previous_id: Option<Uuid>,
    pub step_id: Option<String>,
    pub variables: Value,
    pub created_at: DateTime<Utc>,
}

impl WorkflowRun {
    pub async fn create(pool: &PgPool, workflow_id: &str) -> anyhow::Result<Self> {
        let run = sqlx::query_as::<_, Self>(
            "INSERT INTO workflow_runs (workflow_id, status) VALUES ($1, 'active') RETURNING *",
        )
        .bind(workflow_id)
        .fetch_one(pool)
        .await?;
        Ok(run)
    }

    pub async fn get(pool: &PgPool, id: Uuid) -> anyhow::Result<Option<Self>> {
        let run = sqlx::query_as::<_, Self>(
            "SELECT * FROM workflow_runs WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        Ok(run)
    }

    pub async fn list(pool: &PgPool) -> anyhow::Result<Vec<Self>> {
        let runs = sqlx::query_as::<_, Self>(
            "SELECT * FROM workflow_runs ORDER BY created_at DESC",
        )
        .fetch_all(pool)
        .await?;
        Ok(runs)
    }

    pub async fn set_head(pool: &PgPool, run_id: Uuid, node_id: Uuid) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE workflow_runs SET head_node_id = $1, updated_at = NOW() WHERE id = $2",
        )
        .bind(node_id)
        .bind(run_id)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn set_status(pool: &PgPool, run_id: Uuid, status: &str) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE workflow_runs SET status = $1, updated_at = NOW() WHERE id = $2",
        )
        .bind(status)
        .bind(run_id)
        .execute(pool)
        .await?;
        Ok(())
    }
}

impl StepNode {
    pub async fn create(
        pool: &PgPool,
        run_id: Uuid,
        previous_id: Option<Uuid>,
        step_id: Option<&str>,
        variables: &Value,
    ) -> anyhow::Result<Self> {
        let node = sqlx::query_as::<_, Self>(
            "INSERT INTO step_nodes (run_id, previous_id, step_id, variables)
             VALUES ($1, $2, $3, $4)
             RETURNING *",
        )
        .bind(run_id)
        .bind(previous_id)
        .bind(step_id)
        .bind(variables)
        .fetch_one(pool)
        .await?;
        Ok(node)
    }

    pub async fn get(pool: &PgPool, id: Uuid) -> anyhow::Result<Option<Self>> {
        let node = sqlx::query_as::<_, Self>(
            "SELECT * FROM step_nodes WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        Ok(node)
    }

    pub async fn list_for_run(pool: &PgPool, run_id: Uuid) -> anyhow::Result<Vec<Self>> {
        let nodes = sqlx::query_as::<_, Self>(
            "SELECT * FROM step_nodes WHERE run_id = $1 ORDER BY created_at ASC",
        )
        .bind(run_id)
        .fetch_all(pool)
        .await?;
        Ok(nodes)
    }
}

// --- API response types ---

#[derive(Debug, Serialize)]
pub struct RunSummaryResponse {
    pub id: Uuid,
    pub workflow_id: String,
    pub status: String,
    pub current_step_id: Option<String>,
    pub summary: serde_json::Map<String, Value>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct RunDetailResponse {
    pub id: Uuid,
    pub workflow_id: String,
    pub status: String,
    pub current_step_id: Option<String>,
    pub variables: Value,
    pub head_node_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct NodeResponse {
    pub id: Uuid,
    pub previous_id: Option<Uuid>,
    pub step_id: Option<String>,
    pub variables: Value,
    pub created_at: DateTime<Utc>,
}

impl From<StepNode> for NodeResponse {
    fn from(n: StepNode) -> Self {
        Self {
            id: n.id,
            previous_id: n.previous_id,
            step_id: n.step_id,
            variables: n.variables,
            created_at: n.created_at,
        }
    }
}
