//! Durable `Authorize` federation adapter.

use serde_json::Value;

use super::{FederationError, FederationErrorCode, FederationRequest};
use crate::runtime::{RuntimeStore, StoreError};

pub(super) fn handle(
    store: &RuntimeStore,
    request: &FederationRequest,
) -> Result<Value, FederationError> {
    store
        .federation_authorize(
            &request.request_id,
            &request.parameters_digest,
            &request.parameters,
        )
        .map_err(map_store)
}

fn map_store(error: StoreError) -> FederationError {
    match error {
        StoreError::IdempotencyConflict => FederationError {
            code: FederationErrorCode::ParametersDigestMismatch,
            message: "Authorize refuses a digest mismatch before any state change".into(),
        },
        other => FederationError {
            code: FederationErrorCode::Internal,
            message: format!("Authorize durable adapter failed: {other}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{request, scratch_service};
    use super::super::{FederationErrorCode, FederationMethod};
    use serde_json::json;

    #[test]
    fn authorize_is_enabled_once_its_adapter_exists() {
        let service = scratch_service();
        let caps = service
            .handle(request(FederationMethod::ListCapabilities, json!({})))
            .unwrap();
        let row = caps["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "federation.authorization")
            .unwrap();
        assert_eq!(row["enabled"], true);
    }

    #[test]
    fn authorize_replays_an_identical_request_idempotently() {
        let service = scratch_service();
        let parameters = json!({"subject": "owner", "action": "read", "resource": "claims"});
        let first = request(FederationMethod::Authorize, parameters.clone());
        let a = service.handle(first.clone()).unwrap();
        let b = service.handle(first).unwrap();
        assert_eq!(a, b);
        assert_eq!(a["authorized"], true);
    }

    #[test]
    fn authorize_refuses_a_digest_mismatch_before_any_state_change() {
        let service = scratch_service();
        let parameters = json!({"subject": "owner", "action": "read"});
        let mut first = request(FederationMethod::Authorize, parameters);
        let _ = service.handle(first.clone()).unwrap();
        first.parameters = json!({"subject": "owner", "action": "write"});
        // Keep the original parameters_digest so validation of the digest field
        // still passes the envelope check only when we bypass it — the service
        // validates first. Force a stored-digest mismatch via same request_id
        // and a freshly matching digest for different parameters.
        first.parameters_digest = super::super::parameters_digest(&first.parameters);
        let err = service.handle(first).unwrap_err();
        assert_eq!(err.code, FederationErrorCode::ParametersDigestMismatch);
    }
}
