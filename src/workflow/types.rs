use schemars::JsonSchema;
use serde::Deserialize;

#[cfg(test)]
use serde_yaml;

#[derive(Debug, Deserialize, Clone, JsonSchema)]
pub struct Workflow {
    pub id: String,
    #[serde(default)]
    pub summary: Vec<SummaryField>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Deserialize, Clone, JsonSchema)]
pub struct SummaryField {
    pub var: String,
    pub label: String,
}

#[derive(Debug, Deserialize, Clone, JsonSchema)]
pub struct Step {
    pub id: String,
    pub name: Option<String>,
    #[serde(flatten)]
    pub kind: StepKind,
}

#[derive(Debug, Deserialize, Clone, JsonSchema)]
#[serde(tag = "type")]
pub enum StepKind {
    #[serde(rename = "formbricks-submission")]
    FormbricksSubmission {
        /// Survey ID this step is waiting for.
        from: String,
        /// Hidden field ID whose value is the run UUID (for non-first steps).
        #[serde(rename = "run-id-field")]
        run_id_field: Option<String>,
        #[serde(default)]
        capture: Vec<CaptureField>,
    },

    #[serde(rename = "formbricks-prefilled-link")]
    FormbricksPrefilledLink {
        /// Survey ID to generate a link for.
        from: String,
        /// Workflow variable name to store the generated URL in.
        #[serde(rename = "as")]
        as_var: String,
        /// Visible pre-filled fields.
        #[serde(rename = "fill-in", default)]
        fill_in: Vec<FillInField>,
        /// Hidden fields (not shown to the user).
        #[serde(default)]
        hidden: Vec<FillInField>,
    },

    #[serde(rename = "send-email")]
    SendEmail {
        addressed: EmailAddressed,
        template: EmailTemplate,
    },
}

#[derive(Debug, Deserialize, Clone, JsonSchema)]
pub struct CaptureField {
    /// Question/block ID in the Formbricks response.
    pub id: String,
    /// Workflow variable name to store the captured value in.
    #[serde(rename = "as")]
    pub as_var: String,
}

#[derive(Debug, Deserialize, Clone, JsonSchema)]
pub struct FillInField {
    /// Question/hidden-field ID in Formbricks.
    pub id: String,
    /// Workflow variable whose value to use.
    pub var: String,
}

#[derive(Debug, Deserialize, Clone, JsonSchema)]
pub struct EmailAddressed {
    pub to: Vec<EmailRecipient>,
    #[serde(default)]
    pub cc: Vec<EmailRecipient>,
}

/// An email recipient — either a literal address or a workflow variable reference.
#[derive(Debug, Deserialize, Clone, JsonSchema)]
#[serde(untagged)]
pub enum EmailRecipient {
    Variable { var: String },
    Literal(String),
}

#[derive(Debug, Deserialize, Clone, JsonSchema)]
pub struct EmailTemplate {
    pub file: String,
    #[serde(default)]
    pub vars: Vec<TemplateVar>,
}

#[derive(Debug, Deserialize, Clone, JsonSchema)]
pub struct TemplateVar {
    /// Variable name as used in the template (e.g. `{{ student_name }}`).
    pub id: String,
    /// Workflow variable to source the value from.
    pub var: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(yaml: &str) -> Workflow {
        serde_yaml::from_str(yaml).expect("failed to parse workflow YAML")
    }

    #[test]
    fn parses_formbricks_submission_step() {
        let wf = parse(r#"
type: approval-workflow
id: test
steps:
  - id: student-request
    name: Student Request
    type: formbricks-submission
    from: survey-abc
    capture:
      - id: q1
        as: student-name
      - id: q2
        as: student-email
"#);
        assert_eq!(wf.id, "test");
        assert_eq!(wf.steps.len(), 1);
        let step = &wf.steps[0];
        assert_eq!(step.id, "student-request");
        match &step.kind {
            StepKind::FormbricksSubmission { from, run_id_field, capture } => {
                assert_eq!(from, "survey-abc");
                assert!(run_id_field.is_none());
                assert_eq!(capture.len(), 2);
                assert_eq!(capture[0].id, "q1");
                assert_eq!(capture[0].as_var, "student-name");
            }
            _ => panic!("expected FormbricksSubmission"),
        }
    }

    #[test]
    fn parses_run_id_field_on_submission_step() {
        let wf = parse(r#"
type: approval-workflow
id: test
steps:
  - id: company-verify
    type: formbricks-submission
    from: survey-xyz
    run-id-field: hidden-run-id
    capture: []
"#);
        match &wf.steps[0].kind {
            StepKind::FormbricksSubmission { run_id_field, .. } => {
                assert_eq!(run_id_field.as_deref(), Some("hidden-run-id"));
            }
            _ => panic!("expected FormbricksSubmission"),
        }
    }

    #[test]
    fn parses_prefilled_link_step() {
        let wf = parse(r#"
type: approval-workflow
id: test
steps:
  - id: make-link
    type: formbricks-prefilled-link
    from: survey-company
    as: company-link
    fill-in:
      - id: q1
        var: student-name
    hidden:
      - id: h1
        var: _run_id
"#);
        match &wf.steps[0].kind {
            StepKind::FormbricksPrefilledLink { from, as_var, fill_in, hidden } => {
                assert_eq!(from, "survey-company");
                assert_eq!(as_var, "company-link");
                assert_eq!(fill_in.len(), 1);
                assert_eq!(fill_in[0].id, "q1");
                assert_eq!(fill_in[0].var, "student-name");
                assert_eq!(hidden.len(), 1);
                assert_eq!(hidden[0].var, "_run_id");
            }
            _ => panic!("expected FormbricksPrefilledLink"),
        }
    }

    #[test]
    fn parses_send_email_step() {
        let wf = parse(r#"
type: approval-workflow
id: test
steps:
  - id: notify
    type: send-email
    addressed:
      to:
        - var: company-email
      cc:
        - cpe@eng.ufl.edu
    template:
      file: templates/notify.html
      vars:
        - id: student_name
          var: student-name
"#);
        match &wf.steps[0].kind {
            StepKind::SendEmail { addressed, template } => {
                assert_eq!(addressed.to.len(), 1);
                assert!(matches!(&addressed.to[0], EmailRecipient::Variable { var } if var == "company-email"));
                assert_eq!(addressed.cc.len(), 1);
                assert!(matches!(&addressed.cc[0], EmailRecipient::Literal(s) if s == "cpe@eng.ufl.edu"));
                assert_eq!(template.file, "templates/notify.html");
                assert_eq!(template.vars[0].id, "student_name");
                assert_eq!(template.vars[0].var, "student-name");
            }
            _ => panic!("expected SendEmail"),
        }
    }

    #[test]
    fn parses_summary_fields() {
        let wf = parse(r#"
type: approval-workflow
id: test
summary:
  - var: student-name
    label: Student Name
  - var: student-email
    label: Email
steps: []
"#);
        assert_eq!(wf.summary.len(), 2);
        assert_eq!(wf.summary[0].var, "student-name");
        assert_eq!(wf.summary[0].label, "Student Name");
    }
}
