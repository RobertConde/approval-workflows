use crate::workflow::types::FillInField;
use serde_json::Value;
use std::collections::HashMap;

/// Builds a Formbricks pre-filled survey URL.
///
/// Both `fill_in` (visible, pre-filled questions) and `hidden` fields are
/// appended as query parameters. `skipPrefilled` is intentionally never added.
pub fn build_prefilled_url(
    base_url: &str,
    survey_id: &str,
    fill_in: &[FillInField],
    hidden: &[FillInField],
    variables: &HashMap<String, Value>,
) -> String {
    let mut params: Vec<(String, String)> = Vec::new();

    for field in fill_in.iter().chain(hidden) {
        let value = variables
            .get(&field.var)
            .and_then(|v| value_to_string(v))
            .unwrap_or_default();
        params.push((field.id.clone(), value));
    }

    let base = format!("{}/s/{}", base_url.trim_end_matches('/'), survey_id);
    if params.is_empty() {
        return base;
    }

    let query = params
        .iter()
        .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
        .collect::<Vec<_>>()
        .join("&");

    format!("{base}?{query}")
}

fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn field(id: &str, var: &str) -> FillInField {
        FillInField { id: id.to_string(), var: var.to_string() }
    }

    fn vars(pairs: &[(&str, serde_json::Value)]) -> HashMap<String, Value> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn no_fields_returns_base_url() {
        let url = build_prefilled_url("https://app.formbricks.com", "survey123", &[], &[], &vars(&[]));
        assert_eq!(url, "https://app.formbricks.com/s/survey123");
    }

    #[test]
    fn trailing_slash_on_base_url_is_trimmed() {
        let url = build_prefilled_url("https://app.formbricks.com/", "survey123", &[], &[], &vars(&[]));
        assert_eq!(url, "https://app.formbricks.com/s/survey123");
    }

    #[test]
    fn fill_in_fields_appended_as_query_params() {
        let url = build_prefilled_url(
            "http://localhost:3000",
            "abc",
            &[field("q1", "student-name")],
            &[],
            &vars(&[("student-name", json!("Alice"))]),
        );
        assert_eq!(url, "http://localhost:3000/s/abc?q1=Alice");
    }

    #[test]
    fn hidden_fields_included_after_fill_in() {
        let url = build_prefilled_url(
            "http://localhost:3000",
            "abc",
            &[field("q1", "name")],
            &[field("h1", "_run_id")],
            &vars(&[("name", json!("Bob")), ("_run_id", json!("uuid-xyz"))]),
        );
        assert_eq!(url, "http://localhost:3000/s/abc?q1=Bob&h1=uuid-xyz");
    }

    #[test]
    fn special_chars_are_percent_encoded() {
        let url = build_prefilled_url(
            "http://localhost:3000",
            "abc",
            &[field("q1", "email")],
            &[],
            &vars(&[("email", json!("user+test@example.com"))]),
        );
        assert!(url.contains("user%2Btest%40example.com"), "got: {url}");
    }

    #[test]
    fn spaces_are_encoded() {
        let url = build_prefilled_url(
            "http://localhost:3000",
            "abc",
            &[field("q1", "company")],
            &[],
            &vars(&[("company", json!("Acme Corp"))]),
        );
        assert!(url.contains("Acme%20Corp") || url.contains("Acme+Corp"), "got: {url}");
    }

    #[test]
    fn skip_prefilled_never_present() {
        let url = build_prefilled_url(
            "http://localhost:3000",
            "abc",
            &[field("q1", "name")],
            &[],
            &vars(&[("name", json!("Alice"))]),
        );
        assert!(!url.contains("skipPrefilled"), "got: {url}");
    }

    #[test]
    fn missing_variable_renders_as_empty_string() {
        let url = build_prefilled_url(
            "http://localhost:3000",
            "abc",
            &[field("q1", "nonexistent")],
            &[],
            &vars(&[]),
        );
        assert_eq!(url, "http://localhost:3000/s/abc?q1=");
    }

    #[test]
    fn numeric_value_converted_to_string() {
        let url = build_prefilled_url(
            "http://localhost:3000",
            "abc",
            &[field("rating", "score")],
            &[],
            &vars(&[("score", json!(5))]),
        );
        assert_eq!(url, "http://localhost:3000/s/abc?rating=5");
    }
}
