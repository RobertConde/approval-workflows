//! Live end-to-end integration test against a self-hosted Formbricks instance.
//!
//! Spins up a full Formbricks stack (postgres/pgvector, valkey, mailpit, and the
//! Formbricks app) via testcontainers, seeds the Formbricks database directly with
//! a test user and API key, then exercises the entire flow through the real
//! Formbricks REST API:
//!
//!   1. Create surveys with controlled question IDs via the management API.
//!   2. Register a webhook pointing to our local axum server.
//!   3. Submit responses via the Formbricks client API.
//!   4. Assert our server's database state after each webhook fires.
//!
//! Requires Docker to be running. Expect ~2-3 minutes on first run while the
//! `formbricks/formbricks:latest` image is pulled and its Next.js app boots.

use std::sync::Arc;

use approval_workflows::{
    api::{self, AppState},
    config::*,
    db,
    models::run::{StepNode, WorkflowRun},
    workflow,
};
use reqwest::Client;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use testcontainers::{
    core::{Host, IntoContainerPort, WaitFor},
    runners::AsyncRunner,
    GenericImage, ImageExt,
};
use testcontainers_modules::postgres::Postgres;
use tokio::net::TcpListener;

// ── Network / container config ────────────────────────────────────────────────

/// Docker bridge network shared by all Formbricks-stack containers.
const SHARED_NET: &str = "fb-live-test";

// ── Formbricks API key seed ───────────────────────────────────────────────────

/// The `secret` portion of the v2 API key (everything after `fbk_`).
/// Must match `[A-Za-z0-9_-]+` — Formbricks validates this on every request.
const API_KEY_SECRET: &str = "testIntegrationSecretForFbkKey01";

/// Full value sent in the `x-api-key` request header.
const API_KEY: &str = "fbk_testIntegrationSecretForFbkKey01";

/// Seeded row IDs — cuid2-compatible (starts with a lowercase letter,
/// all lowercase alphanumeric, 24 chars).
const ORG_ID: &str = "testorgid000000000000001";
const PROJECT_ID: &str = "testprojectid0000000001a";
const ENV_ID: &str = "testenvid000000000000001";
const USER_ID: &str = "testuserid00000000000001";
const API_KEY_ID: &str = "testapikey00000000000001";
const API_KEY_ENV_ID: &str = "testapikeyenv0000000001a";

/// Hidden field ID that carries the run UUID back in the company survey.
const RUN_ID_FIELD: &str = "hidden_run_id";

// ── Seed helpers ──────────────────────────────────────────────────────────────

/// Inserts the minimum rows into the already-migrated Formbricks database so
/// that `API_KEY` is accepted by the management API.
///
/// Call this *after* the Formbricks app is healthy (migrations are done by then).
async fn seed_formbricks_db(fb_pg_pool: &PgPool) {
    // lookupHash  = hex(SHA-256(secret))
    let lookup_hash: String = {
        let bytes = Sha256::digest(API_KEY_SECRET.as_bytes());
        bytes.iter().map(|b| format!("{:02x}", b)).collect()
    };

    // hashedKey = bcrypt(secret, cost=4)  — cost 4 is minimum, fast enough for tests
    let hashed_key = bcrypt::hash(API_KEY_SECRET, 4).expect("bcrypt failed");

    // Organization
    sqlx::query(
        r#"INSERT INTO "Organization" (id, name, created_at, updated_at)
           VALUES ($1, 'Live Test Org', NOW(), NOW())"#,
    )
    .bind(ORG_ID)
    .execute(fb_pg_pool)
    .await
    .expect("seed: Organization");

    // Project  (Organization → Project → Environment chain required by FK)
    sqlx::query(
        r#"INSERT INTO "Project"
             (id, name, "organizationId", created_at, updated_at,
              styling, config, "recontactDays",
              "linkSurveyBranding", "inAppSurveyBranding",
              placement, "clickOutsideClose", overlay)
           VALUES
             ($1, 'Live Test Project', $2, NOW(), NOW(),
              '{"allowStyleOverwrite":true}'::jsonb, '{}'::jsonb, 7,
              true, true,
              'bottomRight'::"WidgetPlacement", true, 'none'::"SurveyOverlay")"#,
    )
    .bind(PROJECT_ID)
    .bind(ORG_ID)
    .execute(fb_pg_pool)
    .await
    .expect("seed: Project");

    // Environment
    sqlx::query(
        r#"INSERT INTO "Environment"
             (id, type, "projectId", created_at, updated_at, "appSetupCompleted")
           VALUES
             ($1, 'production'::"EnvironmentType", $2, NOW(), NOW(), false)"#,
    )
    .bind(ENV_ID)
    .bind(PROJECT_ID)
    .execute(fb_pg_pool)
    .await
    .expect("seed: Environment");

    // User  (password is nullable — we never log in via UI in tests)
    sqlx::query(
        r#"INSERT INTO "User"
             (id, name, email, created_at, updated_at, "notificationSettings", locale)
           VALUES
             ($1, 'Live Test Admin', 'admin@live-test.local', NOW(), NOW(), '{}'::jsonb, 'en-US')"#,
    )
    .bind(USER_ID)
    .execute(fb_pg_pool)
    .await
    .expect("seed: User");

    // Membership
    sqlx::query(
        r#"INSERT INTO "Membership" ("userId", "organizationId", accepted, role)
           VALUES ($1, $2, true, 'owner'::"OrganizationRole")"#,
    )
    .bind(USER_ID)
    .bind(ORG_ID)
    .execute(fb_pg_pool)
    .await
    .expect("seed: Membership");

    // ApiKey
    sqlx::query(
        r#"INSERT INTO "ApiKey"
             (id, label, "hashedKey", "lookupHash", "organizationId", created_at,
              "organizationAccess")
           VALUES
             ($1, 'live-test-key', $2, $3, $4, NOW(),
              '{"accessControl":{"read":true,"write":true}}'::jsonb)"#,
    )
    .bind(API_KEY_ID)
    .bind(&hashed_key)
    .bind(&lookup_hash)
    .bind(ORG_ID)
    .execute(fb_pg_pool)
    .await
    .expect("seed: ApiKey");

    // ApiKeyEnvironment  (grants 'manage' permission on our environment)
    sqlx::query(
        r#"INSERT INTO "ApiKeyEnvironment"
             (id, created_at, updated_at, "apiKeyId", "environmentId", permission)
           VALUES
             ($1, NOW(), NOW(), $2, $3, 'manage'::"ApiKeyPermission")"#,
    )
    .bind(API_KEY_ENV_ID)
    .bind(API_KEY_ID)
    .bind(ENV_ID)
    .execute(fb_pg_pool)
    .await
    .expect("seed: ApiKeyEnvironment");
}

// ── Formbricks API helpers ────────────────────────────────────────────────────

/// Creates a link survey in Formbricks and returns its generated ID.
async fn create_survey(
    client: &Client,
    fb_base: &str,
    name: &str,
    question_ids: &[&str],
) -> String {
    let questions: Vec<Value> = question_ids
        .iter()
        .map(|id| {
            json!({
                "id": id,
                "type": "openText",
                "headline": { "default": id },
                "required": false,
                "inputType": "text"
            })
        })
        .collect();

    let body = json!({
        "environmentId": ENV_ID,
        "name": name,
        "type": "link",
        "status": "inProgress",
        "questions": questions
    });

    let res: Value = client
        .post(format!("{fb_base}/api/v1/management/surveys"))
        .header("x-api-key", API_KEY)
        .json(&body)
        .send()
        .await
        .expect("create_survey request")
        .json()
        .await
        .expect("create_survey json");

    res["data"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("create_survey: no id in response: {res}"))
        .to_string()
}

/// Registers a webhook and returns the `whsec_…` secret Formbricks generates.
async fn create_webhook(
    client: &Client,
    fb_base: &str,
    webhook_url: &str,
    survey_ids: &[String],
) -> String {
    let body = json!({
        "environmentId": ENV_ID,
        "url": webhook_url,
        "name": "live-test-webhook",
        "triggers": ["responseFinished"],
        "surveyIds": survey_ids,
        "source": "user"
    });

    let res: Value = client
        .post(format!("{fb_base}/api/v1/webhooks"))
        .header("x-api-key", API_KEY)
        .json(&body)
        .send()
        .await
        .expect("create_webhook request")
        .json()
        .await
        .expect("create_webhook json");

    res["data"]["secret"]
        .as_str()
        .unwrap_or_else(|| panic!("create_webhook: no secret in response: {res}"))
        .to_string()
}

// ── Workflow YAML ─────────────────────────────────────────────────────────────

fn write_live_workflow(dir: &str, template_path: &str, student_id: &str, company_id: &str) {
    let yaml = format!(
        r#"type: approval-workflow
id: live-test

summary:
  - var: student-name
    label: Student Name
  - var: company-name
    label: Company

steps:
  - id: student-request
    type: formbricks-submission
    from: {student_id}
    capture:
      - id: student_name
        as: student-name
      - id: student_email
        as: student-email

  - id: create-company-link
    type: formbricks-prefilled-link
    from: {company_id}
    as: company-link
    fill-in:
      - id: prefill_name
        var: student-name
    hidden:
      - id: {RUN_ID_FIELD}
        var: _run_id

  - id: email-student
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
    type: formbricks-submission
    from: {company_id}
    run-id-field: {RUN_ID_FIELD}
    capture:
      - id: company_name
        as: company-name
"#
    );
    std::fs::write(format!("{dir}/live-test.yaml"), yaml).unwrap();
}

// ── Polling helpers ───────────────────────────────────────────────────────────

async fn poll_for_active_run(pool: &PgPool, timeout_secs: u64) -> WorkflowRun {
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        let result = sqlx::query_as::<_, WorkflowRun>(
            "SELECT * FROM workflow_runs WHERE workflow_id = 'live-test' AND status = 'active'",
        )
        .fetch_optional(pool)
        .await
        .unwrap();

        if let Some(run) = result {
            return run;
        }

        if std::time::Instant::now() >= deadline {
            panic!("timed out waiting for active run");
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

async fn poll_for_completed_run(pool: &PgPool, run_id: uuid::Uuid, timeout_secs: u64) -> WorkflowRun {
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        let result = sqlx::query_as::<_, WorkflowRun>(
            "SELECT * FROM workflow_runs WHERE id = $1 AND status = 'completed'",
        )
        .bind(run_id)
        .fetch_optional(pool)
        .await
        .unwrap();

        if let Some(run) = result {
            return run;
        }

        if std::time::Instant::now() >= deadline {
            panic!("timed out waiting for completed run");
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

// ── Readiness helpers (duplicated from integration.rs to keep files independent) ──

async fn wait_for_url(client: &Client, url: &str, timeout_secs: u64) {
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        if client
            .get(url)
            .send()
            .await
            .map(|r| r.status().is_success())
            .unwrap_or(false)
        {
            return;
        }
        if std::time::Instant::now() >= deadline {
            panic!("timed out waiting for {url}");
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

async fn wait_for_tcp(host: &str, port: u16, timeout_secs: u64) {
    let addr = format!("{host}:{port}");
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        if tokio::net::TcpStream::connect(&addr).await.is_ok() {
            return;
        }
        if std::time::Instant::now() >= deadline {
            panic!("timed out waiting for TCP {addr}");
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

async fn run_migrations(pool: &PgPool) {
    sqlx::raw_sql(include_str!("../migrations/001_initial.sql"))
        .execute(pool)
        .await
        .unwrap();
}

// ── Test ──────────────────────────────────────────────────────────────────────

/// Full live end-to-end test:
///
///   - Student submits a Formbricks survey → webhook fires → run created,
///     company link generated, email sent.
///   - Company submits their Formbricks survey with the run ID → webhook fires
///     → run completed, `company-name` captured.
#[tokio::test]
async fn test_formbricks_live_workflow() {
    // ── Start supporting containers ───────────────────────────────────────
    // Container names become DNS hostnames on the shared user-defined bridge
    // network, so the Formbricks app can reach them by name.
    let our_pg = Postgres::default()
        .with_db_name("approval_workflows")
        .with_user("postgres")
        .with_password("postgres")
        .start()
        .await
        .unwrap();

    let fb_pg = GenericImage::new("pgvector/pgvector", "pg17")
        // with_wait_for must be called on GenericImage before network/name conversion
        .with_wait_for(WaitFor::message_on_stderr(
            "database system is ready to accept connections",
        ))
        .with_network(SHARED_NET)
        .with_container_name("fb-live-postgres")
        .with_env_var("POSTGRES_DB", "formbricks")
        .with_env_var("POSTGRES_USER", "postgres")
        .with_env_var("POSTGRES_PASSWORD", "postgres")
        .start()
        .await
        .unwrap();

    let _fb_redis = GenericImage::new("valkey/valkey", "8-alpine")
        .with_wait_for(WaitFor::message_on_stdout("Ready to accept connections"))
        .with_network(SHARED_NET)
        .with_container_name("fb-live-redis")
        .start()
        .await
        .unwrap();

    let mailpit = GenericImage::new("axllent/mailpit", "latest")
        .with_network(SHARED_NET)
        .with_container_name("fb-live-mailpit")
        .start()
        .await
        .unwrap();

    // ── Start Formbricks (depends on fb_pg + fb_redis being ready first) ──
    let fb_app = GenericImage::new("formbricks/formbricks", "latest")
        // with_exposed_port must precede network/env methods (GenericImage-only)
        .with_exposed_port(3000.tcp())
        .with_network(SHARED_NET)
        .with_container_name("fb-live-app")
        // Allow webhooks to reach our axum server running on the Docker host
        .with_host("host.docker.internal", Host::HostGateway)
        .with_env_var(
            "DATABASE_URL",
            "postgresql://postgres:postgres@fb-live-postgres:5432/formbricks",
        )
        .with_env_var("REDIS_URL", "redis://fb-live-redis:6379")
        .with_env_var("WEBAPP_URL", "http://localhost:3000")
        .with_env_var("NEXTAUTH_URL", "http://localhost:3000")
        // Minimum-length secrets for a non-production test instance
        .with_env_var(
            "NEXTAUTH_SECRET",
            "live-test-nextauth-secret-at-least-32-chars-long",
        )
        .with_env_var(
            "ENCRYPTION_KEY",
            "0000000000000000000000000000000000000000000000000000000000000000",
        )
        .with_env_var("CRON_SECRET", "live-test-cron-secret")
        .with_env_var("EMAIL_VERIFICATION_DISABLED", "1")
        .with_env_var("DANGEROUSLY_ALLOW_WEBHOOK_INTERNAL_URLS", "1")
        .with_env_var("MAIL_FROM", "noreply@formbricks.local")
        .with_env_var("SMTP_HOST", "mailpit")
        .with_env_var("SMTP_PORT", "1025")
        .with_env_var("SMTP_SECURE_ENABLED", "0")
        .start()
        .await
        .unwrap();

    let client = Client::new();
    let fb_port = fb_app.get_host_port_ipv4(3000).await.unwrap();
    let fb_base = format!("http://127.0.0.1:{fb_port}");

    // ── Connect to databases ──────────────────────────────────────────────
    let our_pg_port = our_pg.get_host_port_ipv4(5432).await.unwrap();
    let our_db_url =
        format!("postgres://postgres:postgres@127.0.0.1:{our_pg_port}/approval_workflows");
    let our_pool = db::connect(&our_db_url).await.unwrap();
    run_migrations(&our_pool).await;

    let fb_pg_port = fb_pg.get_host_port_ipv4(5432).await.unwrap();
    let fb_db_url =
        format!("postgres://postgres:postgres@127.0.0.1:{fb_pg_port}/formbricks");
    let fb_pool = sqlx::PgPool::connect(&fb_db_url).await.unwrap();

    // ── Wait for Formbricks to finish booting and applying migrations ─────
    // /api/auth/csrf is a standard NextAuth endpoint that returns 200 once
    // the Next.js server is up.
    wait_for_url(
        &client,
        &format!("{fb_base}/api/auth/csrf"),
        120,
    )
    .await;

    // ── Seed the Formbricks database ──────────────────────────────────────
    seed_formbricks_db(&fb_pool).await;

    // ── Create surveys via the Formbricks management API ─────────────────
    let student_survey_id = create_survey(
        &client,
        &fb_base,
        "Student Request (live test)",
        &["student_name", "student_email"],
    )
    .await;

    let company_survey_id = create_survey(
        &client,
        &fb_base,
        "Company Verification (live test)",
        &[RUN_ID_FIELD, "company_name"],
    )
    .await;

    // ── Set up our axum server ────────────────────────────────────────────
    // Bind the listener before creating the webhook so we know the port.
    let listener = TcpListener::bind("0.0.0.0:0").await.unwrap();
    let server_port = listener.local_addr().unwrap().port();

    // ── Register the webhook in Formbricks ────────────────────────────────
    // `host.docker.internal` resolves to the Docker host from inside the
    // Formbricks container (added via --add-host above).
    let webhook_url = format!(
        "http://host.docker.internal:{server_port}/webhook/formbricks"
    );
    let webhook_secret = create_webhook(
        &client,
        &fb_base,
        &webhook_url,
        &[student_survey_id.clone(), company_survey_id.clone()],
    )
    .await;

    // ── Write workflow YAML and start our server ──────────────────────────
    let tmp = std::env::temp_dir().join("aw_live_test");
    std::fs::create_dir_all(&tmp).unwrap();
    let template_path = tmp.join("email.html");
    std::fs::write(
        &template_path,
        "<p>Hello {{ student_name }}! Company link: {{ company_link }}</p>",
    )
    .unwrap();
    write_live_workflow(
        tmp.to_str().unwrap(),
        template_path.to_str().unwrap(),
        &student_survey_id,
        &company_survey_id,
    );

    let smtp_port = mailpit.get_host_port_ipv4(1025).await.unwrap();
    let mailpit_api_port = mailpit.get_host_port_ipv4(8025).await.unwrap();

    let workflows = workflow::load_workflows(tmp.to_str().unwrap()).unwrap();
    let state = AppState {
        db: our_pool.clone(),
        workflows: Arc::new(workflows),
        config: Arc::new(Config {
            server: ServerConfig {
                host: "0.0.0.0".into(),
                port: server_port,
            },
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
                api_key: API_KEY.into(),
                base_url: fb_base.clone(),
                webhook_secret: webhook_secret.clone(),
            },
            workflows_dir: tmp.to_str().unwrap().into(),
        }),
    };

    tokio::spawn(async move {
        axum::serve(listener, api::router(state)).await.unwrap();
    });

    // ── Wait for SMTP to be ready before submitting the student response ──
    wait_for_url(
        &client,
        &format!("http://127.0.0.1:{mailpit_api_port}/api/v1/messages"),
        15,
    )
    .await;
    wait_for_tcp("127.0.0.1", smtp_port, 15).await;

    // ── Submit student response via Formbricks client API ─────────────────
    let res = client
        .post(format!("{fb_base}/api/v1/client/{ENV_ID}/responses"))
        .json(&json!({
            "surveyId": student_survey_id,
            "finished": true,
            "data": {
                "student_name":  "Alice Smith",
                "student_email": "alice@example.com"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200, "student response submission failed");

    // ── Wait for our server to process the incoming webhook ───────────────
    let run = poll_for_active_run(&our_pool, 30).await;

    let head = StepNode::get(&our_pool, run.head_node_id.unwrap())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(head.variables["student-name"], "Alice Smith");
    assert_eq!(head.variables["student-email"], "alice@example.com");
    assert!(
        head.variables["company-link"]
            .as_str()
            .unwrap_or("")
            .contains(&company_survey_id),
        "company-link should contain the company survey ID"
    );

    // ── Verify email was received ─────────────────────────────────────────
    let mail_json: Value = client
        .get(format!(
            "http://127.0.0.1:{mailpit_api_port}/api/v1/messages"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mail_json["total"], 1, "expected exactly 1 email");
    let to_addr = mail_json["messages"][0]["To"][0]["Address"]
        .as_str()
        .unwrap();
    assert_eq!(to_addr, "alice@example.com");

    // ── Submit company response via Formbricks client API ─────────────────
    let run_id = run.id.to_string();
    let res = client
        .post(format!("{fb_base}/api/v1/client/{ENV_ID}/responses"))
        .json(&json!({
            "surveyId": company_survey_id,
            "finished": true,
            "data": {
                RUN_ID_FIELD:   run_id,
                "company_name": "Acme Corp"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200, "company response submission failed");

    // ── Wait for run to complete ──────────────────────────────────────────
    let final_run = poll_for_completed_run(&our_pool, run.id, 30).await;
    assert_eq!(final_run.status, "completed");

    let nodes = StepNode::list_for_run(&our_pool, run.id).await.unwrap();
    let last = nodes.last().unwrap();
    assert_eq!(last.variables["company-name"], "Acme Corp");
    assert_eq!(last.variables["student-name"], "Alice Smith");
}
