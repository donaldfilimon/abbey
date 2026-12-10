-- Abbey.v1 federation authority ledgers (Authorize → consent → Cognize →
-- episodes → manifests → changes). Additive, append-only intent before effect.
-- Digests are lowercase 64-character hex (no sha256: prefix in columns).

CREATE TABLE federation_authorizations (
    request_id TEXT PRIMARY KEY CHECK (length(request_id) BETWEEN 1 AND 64),
    parameters_digest TEXT NOT NULL CHECK (
        length(parameters_digest) BETWEEN 1 AND 80
    ),
    intent_json TEXT NOT NULL CHECK (length(intent_json) BETWEEN 2 AND 65536),
    outcome TEXT NOT NULL CHECK (outcome IN ('authorized', 'refused', 'ambiguous')),
    result_json TEXT NOT NULL CHECK (length(result_json) BETWEEN 2 AND 65536),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0)
);
CREATE TRIGGER federation_authorizations_append_only_update
BEFORE UPDATE ON federation_authorizations
BEGIN SELECT RAISE(ABORT, 'append-only federation authorization'); END;
CREATE TRIGGER federation_authorizations_append_only_delete
BEFORE DELETE ON federation_authorizations
BEGIN SELECT RAISE(ABORT, 'append-only federation authorization'); END;

CREATE TABLE federation_consent_epochs (
    epoch_id TEXT PRIMARY KEY CHECK (length(epoch_id) BETWEEN 1 AND 128),
    epoch_digest TEXT NOT NULL CHECK (length(epoch_digest) = 64),
    state TEXT NOT NULL CHECK (state IN ('open', 'closed')),
    prior_epoch_digest TEXT CHECK (
        prior_epoch_digest IS NULL OR length(prior_epoch_digest) = 64
    ),
    opened_at_ms INTEGER NOT NULL CHECK (opened_at_ms >= 0),
    closed_at_ms INTEGER CHECK (closed_at_ms IS NULL OR closed_at_ms >= opened_at_ms)
);
CREATE TRIGGER federation_consent_epochs_no_delete
BEFORE DELETE ON federation_consent_epochs
BEGIN SELECT RAISE(ABORT, 'durable federation consent epoch'); END;

CREATE TABLE federation_consent_events (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    epoch_id TEXT NOT NULL REFERENCES federation_consent_epochs(epoch_id) ON DELETE RESTRICT,
    kind TEXT NOT NULL CHECK (kind IN ('open', 'attest', 'close', 'resume')),
    request_id TEXT NOT NULL CHECK (length(request_id) BETWEEN 1 AND 64),
    parameters_digest TEXT NOT NULL CHECK (length(parameters_digest) BETWEEN 1 AND 80),
    payload_json TEXT NOT NULL CHECK (length(payload_json) BETWEEN 2 AND 65536),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0)
);
CREATE UNIQUE INDEX federation_consent_events_request
ON federation_consent_events(request_id);
CREATE TRIGGER federation_consent_events_append_only_update
BEFORE UPDATE ON federation_consent_events
BEGIN SELECT RAISE(ABORT, 'append-only federation consent event'); END;
CREATE TRIGGER federation_consent_events_append_only_delete
BEFORE DELETE ON federation_consent_events
BEGIN SELECT RAISE(ABORT, 'append-only federation consent event'); END;

CREATE TABLE federation_cognitions (
    request_id TEXT PRIMARY KEY CHECK (length(request_id) BETWEEN 1 AND 64),
    epoch_id TEXT NOT NULL REFERENCES federation_consent_epochs(epoch_id) ON DELETE RESTRICT,
    parameters_digest TEXT NOT NULL CHECK (length(parameters_digest) BETWEEN 1 AND 80),
    output_digest TEXT NOT NULL CHECK (length(output_digest) = 64),
    output_json TEXT NOT NULL CHECK (length(output_json) BETWEEN 2 AND 65536),
    outcome TEXT NOT NULL CHECK (outcome IN ('ok', 'refused', 'ambiguous')),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0)
);
CREATE TRIGGER federation_cognitions_append_only_update
BEFORE UPDATE ON federation_cognitions
BEGIN SELECT RAISE(ABORT, 'append-only federation cognition'); END;
CREATE TRIGGER federation_cognitions_append_only_delete
BEFORE DELETE ON federation_cognitions
BEGIN SELECT RAISE(ABORT, 'append-only federation cognition'); END;

CREATE TABLE federation_episode_proposals (
    proposal_id TEXT PRIMARY KEY CHECK (length(proposal_id) BETWEEN 1 AND 128),
    request_id TEXT NOT NULL UNIQUE CHECK (length(request_id) BETWEEN 1 AND 64),
    parameters_digest TEXT NOT NULL CHECK (length(parameters_digest) BETWEEN 1 AND 80),
    payload_json TEXT NOT NULL CHECK (length(payload_json) BETWEEN 2 AND 65536),
    state TEXT NOT NULL CHECK (state IN ('proposed', 'committed', 'refused')),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0)
);
CREATE TRIGGER federation_episode_proposals_append_only_delete
BEFORE DELETE ON federation_episode_proposals
BEGIN SELECT RAISE(ABORT, 'append-only federation episode proposal'); END;

CREATE TABLE federation_manifest_applies (
    request_id TEXT PRIMARY KEY CHECK (length(request_id) BETWEEN 1 AND 64),
    parameters_digest TEXT NOT NULL CHECK (length(parameters_digest) BETWEEN 1 AND 80),
    intent_json TEXT NOT NULL CHECK (length(intent_json) BETWEEN 2 AND 65536),
    effect_json TEXT NOT NULL CHECK (length(effect_json) BETWEEN 2 AND 65536),
    outcome TEXT NOT NULL CHECK (outcome IN ('applied', 'refused', 'ambiguous')),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0)
);
CREATE TRIGGER federation_manifest_applies_append_only_update
BEFORE UPDATE ON federation_manifest_applies
BEGIN SELECT RAISE(ABORT, 'append-only federation manifest apply'); END;
CREATE TRIGGER federation_manifest_applies_append_only_delete
BEFORE DELETE ON federation_manifest_applies
BEGIN SELECT RAISE(ABORT, 'append-only federation manifest apply'); END;

CREATE TABLE federation_changes (
    change_id TEXT PRIMARY KEY CHECK (length(change_id) BETWEEN 1 AND 128),
    request_id TEXT NOT NULL UNIQUE CHECK (length(request_id) BETWEEN 1 AND 64),
    parameters_digest TEXT NOT NULL CHECK (length(parameters_digest) BETWEEN 1 AND 80),
    state TEXT NOT NULL CHECK (
        state IN ('proposed', 'approved', 'executed', 'compensated', 'ambiguous', 'refused')
    ),
    intent_json TEXT NOT NULL CHECK (length(intent_json) BETWEEN 2 AND 65536),
    effect_json TEXT CHECK (effect_json IS NULL OR length(effect_json) BETWEEN 2 AND 65536),
    executed_digest TEXT CHECK (
        executed_digest IS NULL OR length(executed_digest) = 64
    ),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
);
CREATE TRIGGER federation_changes_no_delete
BEFORE DELETE ON federation_changes
BEGIN SELECT RAISE(ABORT, 'durable federation change'); END;
