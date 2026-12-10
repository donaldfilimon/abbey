-- Durable protocol-v3 poll-event cursor (fixed-watermark pages).
--
-- Sequences are dense and append-only. operation_json is a V3OperationStatus.

CREATE TABLE v3_poll_events (
    sequence INTEGER PRIMARY KEY CHECK (sequence >= 1),
    operation_json TEXT NOT NULL CHECK (
        length(operation_json) BETWEEN 2 AND 4096
        AND json_valid(operation_json)
        AND json_type(operation_json) = 'object'
    ),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0)
);
CREATE TRIGGER v3_poll_events_append_only_update BEFORE UPDATE ON v3_poll_events
BEGIN SELECT RAISE(ABORT, 'append-only v3 poll event'); END;
CREATE TRIGGER v3_poll_events_append_only_delete BEFORE DELETE ON v3_poll_events
BEGIN SELECT RAISE(ABORT, 'append-only v3 poll event'); END;
