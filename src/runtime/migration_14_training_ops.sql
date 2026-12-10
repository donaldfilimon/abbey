CREATE TABLE training_operations (
    operation_id TEXT PRIMARY KEY,
    dataset_ref TEXT NOT NULL,
    base_model_id TEXT NOT NULL,
    base_revision TEXT NOT NULL,
    seed TEXT NOT NULL CHECK (length(seed) > 0 AND length(seed) <= 20),
    state TEXT NOT NULL CHECK (
        state IN (
            'prepared',
            'running',
            'evaluated',
            'promoted',
            'refused',
            'cancelled',
            'interrupted'
        )
    ),
    refuse_reason TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
);

CREATE INDEX idx_training_operations_dataset
    ON training_operations(dataset_ref, created_at_ms);

CREATE INDEX idx_training_operations_state
    ON training_operations(state, updated_at_ms);
