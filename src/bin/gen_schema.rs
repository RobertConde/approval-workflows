/// Generates schemas/workflow.schema.json from the Rust workflow types.
/// Run with: cargo run --bin gen-schema
use approval_workflows::workflow::types::Workflow;
use schemars::schema_for;

fn main() {
    let schema = schema_for!(Workflow);
    let json = serde_json::to_string_pretty(&schema).expect("failed to serialize schema");

    let path = "schemas/workflow.schema.json";
    std::fs::write(path, json + "\n").expect("failed to write schema");
    println!("wrote {path}");
}
