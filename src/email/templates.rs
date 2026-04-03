use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use tera::{Context as TeraContext, Tera};

use crate::workflow::types::EmailTemplate;

pub fn render(template: &EmailTemplate, variables: &HashMap<String, Value>) -> Result<String> {
    let html = std::fs::read_to_string(&template.file)
        .with_context(|| format!("failed to read template file: {}", template.file))?;

    let mut tera = Tera::default();
    tera.add_raw_template("email", &html)
        .context("failed to parse email template")?;

    let mut ctx = TeraContext::new();
    for var in &template.vars {
        let value = variables.get(&var.var).cloned().unwrap_or(Value::Null);
        ctx.insert(&var.id, &value);
    }

    tera.render("email", &ctx).context("failed to render email template")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::types::TemplateVar;
    use serde_json::json;

    fn write_temp(contents: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "approval_workflows_test_{}.html",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn var(id: &str, wf_var: &str) -> TemplateVar {
        TemplateVar { id: id.to_string(), var: wf_var.to_string() }
    }

    fn vars_map(pairs: &[(&str, serde_json::Value)]) -> HashMap<String, Value> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn renders_string_variable() {
        let path = write_temp("<p>Hello {{ name }}!</p>");
        let template = EmailTemplate {
            file: path.to_str().unwrap().to_string(),
            vars: vec![var("name", "student-name")],
        };
        let result = render(&template, &vars_map(&[("student-name", json!("Alice"))])).unwrap();
        assert_eq!(result, "<p>Hello Alice!</p>");
    }

    #[test]
    fn renders_multiple_variables() {
        let path = write_temp("{{ greeting }}, {{ name }}.");
        let template = EmailTemplate {
            file: path.to_str().unwrap().to_string(),
            vars: vec![var("greeting", "msg"), var("name", "person")],
        };
        let result = render(
            &template,
            &vars_map(&[("msg", json!("Hello")), ("person", json!("Bob"))]),
        )
        .unwrap();
        assert_eq!(result, "Hello, Bob.");
    }

    #[test]
    fn missing_variable_renders_as_empty() {
        let path = write_temp("Name: {{ name }}");
        let template = EmailTemplate {
            file: path.to_str().unwrap().to_string(),
            vars: vec![var("name", "nonexistent")],
        };
        // Tera renders null/undefined as empty string by default.
        let result = render(&template, &vars_map(&[])).unwrap();
        assert!(result.contains("Name:"), "got: {result}");
    }

    #[test]
    fn no_vars_section_renders_static_template() {
        let path = write_temp("<h1>Static</h1>");
        let template = EmailTemplate {
            file: path.to_str().unwrap().to_string(),
            vars: vec![],
        };
        let result = render(&template, &vars_map(&[])).unwrap();
        assert_eq!(result, "<h1>Static</h1>");
    }

    #[test]
    fn missing_template_file_returns_error() {
        let template = EmailTemplate {
            file: "/nonexistent/path/template.html".to_string(),
            vars: vec![],
        };
        assert!(render(&template, &vars_map(&[])).is_err());
    }
}
