use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

/// Top-level webhook payload from Formbricks.
#[derive(Debug, Deserialize)]
pub struct WebhookPayload {
    pub event: String,
    pub data: ResponseData,
}

/// The `data` object inside a Formbricks webhook payload.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseData {
    pub id: String,
    pub survey_id: String,
    pub finished: bool,
    /// Keyed by question/field ID. Values vary by question type.
    #[serde(default)]
    pub data: HashMap<String, Value>,
}
