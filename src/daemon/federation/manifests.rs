//! Durable `ApplyManifest` federation adapter.

use serde_json::Value;

use super::{FederationError, FederationErrorCode, FederationRequest};
use crate::runtime::{RuntimeStore, StoreError};

pub(super) fn handle(
    store: &RuntimeStore,
    request: &FederationRequest,
) -> Result<Value, FederationError> {
    store
        .federation_apply_manifest(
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
            message: "ApplyManifest digest mismatch".into(),
        },
        other => FederationError {
            code: FederationErrorCode::Internal,
            message: format!("ApplyManifest adapter failed: {other}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{request, scratch_service};
    use super::super::FederationMethod;
    use serde_json::json;

    #[test]
    fn apply_manifest_is_enabled_once_its_adapter_exists() {
        let service = scratch_service();
        let caps = service
            .handle(request(FederationMethod::ListCapabilities, json!({})))
            .unwrap();
        let row = caps["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "federation.manifests.apply")
            .unwrap();
        assert_eq!(row["enabled"], true);
    }

    #[test]
    fn apply_manifest_records_intent_before_local_effect() {
        let service = scratch_service();
        let effect = service
            .handle(request(
                FederationMethod::ApplyManifest,
                json!({"note": "enable-local"}),
            ))
            .unwrap();
        assert_eq!(effect["phase"], "effect");
        assert_eq!(effect["intent_recorded"], true);
        assert_eq!(effect["applied"], true);
        // Replay is idempotent.
        let again = service
            .handle(request(
                FederationMethod::ApplyManifest,
                json!({"note": "enable-local"}),
            ))
            .unwrap();
        assert_eq!(effect, again);
    }
}
