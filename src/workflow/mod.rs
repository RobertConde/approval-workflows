pub mod engine;
pub mod types;

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::fs;
use types::Workflow;

/// Loads all `*.yaml` files from `dir` and returns them keyed by workflow ID.
pub fn load_workflows(dir: &str) -> Result<HashMap<String, Workflow>> {
    let mut map = HashMap::new();

    let entries = fs::read_dir(dir)
        .with_context(|| format!("failed to read workflows directory: {dir}"))?;

    for entry in entries {
        let entry = entry?;
        let path = entry.path();

        let is_yaml = path
            .extension()
            .map(|e| e == "yaml" || e == "yml")
            .unwrap_or(false);

        if !is_yaml {
            continue;
        }

        let contents = fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;

        let workflow: Workflow = serde_yaml::from_str(&contents)
            .with_context(|| format!("failed to parse {}", path.display()))?;

        tracing::info!(id = %workflow.id, path = %path.display(), "loaded workflow");
        map.insert(workflow.id.clone(), workflow);
    }

    Ok(map)
}
