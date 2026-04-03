//! Integration tests for the full webhook → workflow engine → email pipeline.
//!
//! Each test spins up real containers (PostgreSQL via testcontainers, Mailpit
//! for SMTP + email inspection) and a real axum server on a random port. Formbricks
//! is not needed: we construct webhook payloads and sign them ourselves.

use std::sync::Arc;

use approval_workflows::{
    api::{self, AppState},
    config::*,
    db,
    models::run::{StepNode, WorkflowRun},
    workflow,
};
use base64::Engine;
use hmac::{Hmac, Mac};
use reqwest::Client;
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::PgPool;
use testcontainers::{runners::AsyncRunner, GenericImage};
use testcontainers_modules::postgres::Postgres;
use tokio::net::TcpListener;

// ── Test constants ────────────────────────────────────────────────────────────

const STUDENT_SURVEY: &str = "test-student-survey";
const COMPANY_SURVEY: &str = "test-company-survey";
/// Hidden field ID that carries the run UUID back in the company form.
const RUN_ID_FIELD: &str = "hidden_run_id";
/// Raw HMAC key bytes used for signing test webhooks.
const SECRET_BYTES: &[u8] = b"integration-test-secret-32-bytes";

// ── Helpers ───────────────────────────────────────────────────────────────────

fn webhook_secret() -> String {
    format!(
        "whsec_{}",
        base64::engine::general_purpose::STANDARD.encode(SECRET_BYTES)
    )
}

/// Signs a raw body using the Standard Webhooks algorithm.
fn sign(webhook_id: &str, timestamp: &str, body: &[u8]) -> String {
    let msg = format!("{webhook_id}.{timestamp}.{}", std::str::from_utf8(body).unwrap());
    let mut mac = Hmac::<Sha256>::new_from_slice(SECRET_BYTES).unwrap();
    mac.update(msg.as_bytes());
    let sig = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    format!("v1,{sig}")
}

fn student_payload() -> Value {
    json!({
        "event": "responseFinished",
        "webhookId": "webhook-student",
        "data": {
            "id": "resp-student-1",
            "surveyId": STUDENT_SURVEY,
            "finished": true,
            "data": {
                "student_name":  "Alice Smith",
                "student_email": "alice@example.com"
            }
        }
    })
}

fn company_payload(run_id: &str) -> Value {
    json!({
        "event": "responseFinished",
        "webhookId": "webhook-company",
        "data": {
            "id": "resp-company-1",
            "surveyId": COMPANY_SURVEY,
            "finished": true,
            "data": {
                RUN_ID_FIELD:   run_id,
                "company_name": "Acme Corp"
            }
        }
    })
}

/// Posts a signed Formbricks webhook to the server and returns the response.
async fn post_webhook(client: &Client, base: &str, payload: &Value) -> reqwest::Response {
    let body = serde_json::to_vec(payload).unwrap();
    let id = "msg-test-01";
    let ts = "1700000000";
    client
        .post(format!("{base}/webhook/formbricks"))
        .header("content-type", "application/json")
        .header("webhook-id", id)
        .header("webhook-timestamp", ts)
        .header("webhook-signature", sign(id, ts, &body))
        .body(body)
        .send()
        .await
        .unwrap()
}

async fn run_migrations(pool: &PgPool) {
    sqlx::raw_sql(include_str!("../migrations/001_initial.sql"))
        .execute(pool)
        .await
        .unwrap();
}

fn write_test_workflow(workflows_dir: &str, template_path: &str) {
    let yaml = format!(
        r#"type: approval-workflow
id: test-cpe

summary:
  - var: student-name
    label: Student Name
  - var: company-name
    label: Company

steps:
  - id: student-request
    name: Student Request
    type: formbricks-submission
    from: {STUDENT_SURVEY}
    capture:
      - id: student_name
        as: student-name
      - id: student_email
        as: student-email

  - id: create-company-link
    name: Create Company Link
    type: formbricks-prefilled-link
    from: {COMPANY_SURVEY}
    as: company-link
    fill-in:
      - id: prefill_name
        var: student-name
    hidden:
      - id: {RUN_ID_FIELD}
        var: _run_id

  - id: email-student
    name: Email Student
    type: send-email
    addressed:
      to:
        - var: student-email
    template:
      file: {template_path}
      vars:
        - id: student_name
          var: student-name
        - id: company_link
          var: company-link

  - id: company-submission
    name: Company Submission
    type: formbricks-submission
    from: {COMPANY_SURVEY}
    run-id-field: {RUN_ID_FIELD}
    capture:
      - id: company_name
        as: company-name
"#
    );
    std::fs::write(format!("{workflows_dir}/test-cpe.yaml"), yaml).unwrap();
}

async fn make_state(pool: PgPool, workflows_dir: &str, smtp_port: u16) -> AppState {
    let workflows = workflow::load_workflows(workflows_dir).unwrap();
    AppState {
        db: pool,
        workflows: Arc::new(workflows),
        config: Arc::new(Config {
            server: ServerConfig { host: "127.0.0.1".into(), port: 0 },
            database: DatabaseConfig { url: String::new() },
            smtp: SmtpConfig {
                host: "127.0.0.1".into(),
                port: smtp_port,
                username: String::new(),
                password: String::new(),
                from: "test@approval.local".into(),
                tls: false,
            },
            formbricks: FormbricksConfig {
                api_key: String::new(),
                base_url: "http://localhost:3000".into(),
                webhook_secret: webhook_secret(),
            },
            workflows_dir: workflows_dir.to_string(),
        }),
    }
}

/// Polls `url` until it returns a 2xx response or `timeout_secs` elapses.
async fn wait_for_url(client: &Client, url: &str, timeout_secs: u64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        if client.get(url).send().await.map(|r| r.status().is_success()).unwrap_or(false) {
            return;
        }
        if std::time::Instant::now() >= deadline {
            panic!("timed out waiting for {url}");
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

/// Polls a TCP port until a connection succeeds or `timeout_secs` elapses.
async fn wait_for_tcp(host: &str, port: u16, timeout_secs: u64) {
    let addr = format!("{host}:{port}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        if tokio::net::TcpStream::connect(&addr).await.is_ok() {
            return;
        }
        if std::time::Instant::now() >= deadline {
            panic!("timed out waiting for TCP {addr}");
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

/// Starts the axum server on a random port and returns its base URL.
async fn start_server(state: AppState) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, api::router(state)).await.unwrap();
    });
    format!("http://{addr}")
}

// ── Tests ─────────────────────────────────────────────────────────────────────

/// Full happy-path:
///   1. Student webhook  → run created, link generated, email sent to student
///   2. Company webhook  → company-name captured, run completed
///   3. Mailpit API      → email received at alice@example.com
#[tokio::test]
async fn test_full_workflow_run() {
    let pg = Postgres::default()
        .with_db_name("approval_workflows")
        .with_user("postgres")
        .with_password("postgres")
        .start()
        .await
        .unwrap();

    let mailpit = GenericImage::new("axllent/mailpit", "latest")
        .start()
        .await
        .unwrap();

    let pg_port = pg.get_host_port_ipv4(5432).await.unwrap();
    let smtp_port = mailpit.get_host_port_ipv4(1025).await.unwrap();
    let mailpit_api_port = mailpit.get_host_port_ipv4(8025).await.unwrap();

    let db_url = format!("postgres://postgres:postgres@127.0.0.1:{pg_port}/approval_workflows");
    let pool = db::connect(&db_url).await.unwrap();
    run_migrations(&pool).await;

    let tmp = std::env::temp_dir().join("aw_test_full");
    std::fs::create_dir_all(&tmp).unwrap();
    let template_path = tmp.join("email.html");
    std::fs::write(
        &template_path,
        "<p>Hello {{ student_name }}! Link: {{ company_link }}</p>",
    )
    .unwrap();
    write_test_workflow(tmp.to_str().unwrap(), template_path.to_str().unwrap());

    let state = make_state(pool.clone(), tmp.to_str().unwrap(), smtp_port).await;
    let base = start_server(state).await;
    let client = Client::new();

    // Wait for both Mailpit ports to be ready before sending webhooks that
    // trigger emails. Retry for up to 15 seconds each.
    wait_for_url(
        &client,
        &format!("http://127.0.0.1:{mailpit_api_port}/api/v1/messages"),
        15,
    )
    .await;
    wait_for_tcp("127.0.0.1", smtp_port, 15).await;

    // ── Student webhook ───────────────────────────────────────────────────
    let res = post_webhook(&client, &base, &student_payload()).await;
    let status = res.status();
    let body = res.text().await.unwrap();
    assert_eq!(status, 200, "student webhook failed: {body}");

    let run = sqlx::query_as::<_, WorkflowRun>(
        "SELECT * FROM workflow_runs WHERE workflow_id = 'test-cpe'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(run.status, "active", "should be waiting for company");

    let head = StepNode::get(&pool, run.head_node_id.unwrap())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(head.variables["student-name"], "Alice Smith");
    assert_eq!(head.variables["student-email"], "alice@example.com");
    assert_eq!(head.variables["_run_id"], run.id.to_string());
    assert!(
        head.variables["company-link"]
            .as_str()
            .unwrap_or("")
            .contains(COMPANY_SURVEY),
        "company-link should embed the survey ID"
    );

    // Three synchronous steps should each have a node: student-request,
    // create-company-link, email-student.
    let node_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM step_nodes WHERE run_id = $1",
    )
    .bind(run.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(node_count, 3);

    // ── Email check via Mailpit API ───────────────────────────────────────
    let mail_json: Value = client
        .get(format!("http://127.0.0.1:{mailpit_api_port}/api/v1/messages"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(mail_json["total"], 1, "expected exactly 1 email");
    let to_addr = mail_json["messages"][0]["To"][0]["Address"].as_str().unwrap();
    assert_eq!(to_addr, "alice@example.com");

    // ── Company webhook ───────────────────────────────────────────────────
    let res = post_webhook(&client, &base, &company_payload(&run.id.to_string())).await;
    assert_eq!(res.status(), 200, "company webhook");

    let final_run =
        sqlx::query_as::<_, WorkflowRun>("SELECT * FROM workflow_runs WHERE id = $1")
            .bind(run.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(final_run.status, "completed");

    let final_nodes = StepNode::list_for_run(&pool, run.id).await.unwrap();
    let last = final_nodes.last().unwrap();
    assert_eq!(last.variables["company-name"], "Acme Corp");
}

/// A webhook with a bad signature must be rejected (500) with no run created.
#[tokio::test]
async fn test_invalid_signature_rejected() {
    let pg = Postgres::default()
        .with_db_name("approval_workflows")
        .with_user("postgres")
        .with_password("postgres")
        .start()
        .await
        .unwrap();

    let pg_port = pg.get_host_port_ipv4(5432).await.unwrap();
    let db_url = format!("postgres://postgres:postgres@127.0.0.1:{pg_port}/approval_workflows");
    let pool = db::connect(&db_url).await.unwrap();
    run_migrations(&pool).await;

    let tmp = std::env::temp_dir().join("aw_test_sig");
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("email.html"), "hi").unwrap();
    write_test_workflow(tmp.to_str().unwrap(), tmp.join("email.html").to_str().unwrap());

    let state = make_state(pool.clone(), tmp.to_str().unwrap(), 1025).await;
    let base = start_server(state).await;

    let body = serde_json::to_vec(&student_payload()).unwrap();
    let res = Client::new()
        .post(format!("{base}/webhook/formbricks"))
        .header("content-type", "application/json")
        .header("webhook-id", "msg-bad")
        .header("webhook-timestamp", "1700000000")
        .header("webhook-signature", "v1,thisisnotavalidsignature")
        .body(body)
        .send()
        .await
        .unwrap();

    assert_eq!(res.status(), 500);

    let count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM workflow_runs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

/// Non-`responseFinished` events must return 200 but not create any runs.
#[tokio::test]
async fn test_non_finished_event_ignored() {
    let pg = Postgres::default()
        .with_db_name("approval_workflows")
        .with_user("postgres")
        .with_password("postgres")
        .start()
        .await
        .unwrap();

    let pg_port = pg.get_host_port_ipv4(5432).await.unwrap();
    let db_url = format!("postgres://postgres:postgres@127.0.0.1:{pg_port}/approval_workflows");
    let pool = db::connect(&db_url).await.unwrap();
    run_migrations(&pool).await;

    let tmp = std::env::temp_dir().join("aw_test_evt");
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("email.html"), "hi").unwrap();
    write_test_workflow(tmp.to_str().unwrap(), tmp.join("email.html").to_str().unwrap());

    let state = make_state(pool.clone(), tmp.to_str().unwrap(), 1025).await;
    let base = start_server(state).await;

    let created_event = json!({
        "event": "responseCreated",
        "webhookId": "wh-created",
        "data": { "id": "r1", "surveyId": STUDENT_SURVEY, "finished": false, "data": {} }
    });

    let res = post_webhook(&Client::new(), &base, &created_event).await;
    assert_eq!(res.status(), 200);

    let count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM workflow_runs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}
