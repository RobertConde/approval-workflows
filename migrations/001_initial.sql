CREATE EXTENSION IF NOT EXISTS pgcrypto;

CREATE TABLE workflow_runs (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workflow_id  TEXT NOT NULL,
    status       TEXT NOT NULL CHECK (status IN ('active', 'completed', 'cancelled')),
    head_node_id UUID,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE step_nodes (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    run_id      UUID NOT NULL REFERENCES workflow_runs(id),
    previous_id UUID REFERENCES step_nodes(id),
    step_id     TEXT,
    variables   JSONB NOT NULL DEFAULT '{}',
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

ALTER TABLE workflow_runs
    ADD CONSTRAINT fk_head_node FOREIGN KEY (head_node_id) REFERENCES step_nodes(id);

CREATE INDEX idx_step_nodes_run_id ON step_nodes(run_id);
CREATE INDEX idx_workflow_runs_status ON workflow_runs(status);
