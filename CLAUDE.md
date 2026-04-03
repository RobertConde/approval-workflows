# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

A Rust server that executes declarative approval workflows defined in YAML. Each workflow is a sequence of typed steps that integrate with external services (Formbricks for forms, SMTP for email). The goal is to load a workflow YAML, process incoming triggers (e.g., a Formbricks form submission), advance workflow state through steps, and call external APIs as needed.

## Commands

```bash
# Build
cargo build

# Run
cargo run

# Run tests
cargo test

# Run a single test
cargo test <test_name>

# Check for errors without compiling
cargo check

# Lint
cargo clippy

# Format
cargo fmt

# Regenerate schemas/workflow.schema.json from Rust types
cargo run --bin gen-schema
```

## Workflow Specification

Workflows are YAML files (see `docs/cpe-approval-workflow.yaml` for the reference example). Each workflow has:

- **`type`**: Always `approval-workflow`
- **`id`**: Unique identifier for the workflow
- **`steps`**: Ordered list of steps, each with a `type` that determines behavior

### Step Types

| Type | Description |
|---|---|
| `formbricks-submission` | Waits for a Formbricks survey submission; captures named fields from block IDs into workflow variables |
| `formbricks-prefilled-link` | Generates a Formbricks survey link pre-filled with workflow variables; stores the URL as a variable |
| `send-email` | Sends an email using a Handlebars/template file, with `to`/`cc` fields that can reference workflow variables via `var:` |

### Variable System

Steps capture data into named variables (`as: variable-name`) and reference them later (`var: variable-name`). The runtime must maintain a variable context that flows through all steps.

## Architecture Intent

The server should:
1. Load workflow YAML files from a configured directory at startup
2. Expose a webhook endpoint that Formbricks can POST to when a form is submitted
3. Match the incoming submission to the correct waiting `formbricks-submission` step
4. Advance the workflow: capture variables, then execute the next steps in sequence (generate links, send emails, etc.)
5. Persist workflow instance state so the server can resume after a crash or restart

Key integration points:
- **Formbricks API**: Used to generate pre-filled survey links
- **Email (SMTP or API)**: Used to send templated HTML emails
- **Webhook receiver**: Formbricks posts submission data here to trigger step completion

## Docs

- `docs/cpe-approval-workflow.yaml` — Reference workflow showing all step types and variable wiring
