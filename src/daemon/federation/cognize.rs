//! Durable `Cognize` federation adapter (local stub; no new provider authority).

use serde_json::Value;

use super::{FederationError, FederationErrorCode, FederationRequest};
use crate::runtime::{RuntimeStore, StoreError};

pub(super) fn handle(
    store: &RuntimeStore,
    request: &FederationRequest,
) -> Result<Value, FederationError> {
    let params = request
        .parameters
        .as_object()
        .ok_or_else(|| invalid("cognize parameters must be an object"))?;
    let epoch_id = params
        .get("epoch_id")
        .and_then(Value::as_str)
        .filter(|s| (1..=128).contains(&s.len()))
        .ok_or_else(|| invalid("epoch_id is required"))?;
    let input = params
        .get("input")
        .and_then(Value::as_str)
        .filter(|s| (1..=65_536).contains(&s.len()))
        .ok_or_else(|| invalid("input is required"))?;
    store
        .federation_cognize(
            &request.request_id,
            &request.parameters_digest,
            epoch_id,
            input,
        )
        .map_err(map_store)
}

fn invalid(message: &'static str) -> FederationError {
    FederationError {
        code: FederationErrorCode::InvalidParameters,
        message: message.into(),
    }
}

fn map_store(error: StoreError) -> FederationError {
    match error {
        StoreError::IdempotencyConflict | StoreError::AssistantNotFound => FederationError {
            code: FederationErrorCode::InvalidParameters,
            message: "Cognize requires an open consent epoch".into(),
        },
        other => FederationError {
            code: FederationErrorCode::Internal,
            message: format!("Cognize adapter failed: {other}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{request, scratch_service};
    use super::super::{FederationErrorCode, FederationMethod};
    use serde_json::json;

    fn open_epoch(service: &super::super::FederationService, epoch_id: &str) {
        service
            .handle(request(
                FederationMethod::OpenConsentEpoch,
                json!({"epoch_id": epoch_id}),
            ))
            .unwrap();
    }

    #[test]
    fn cognize_is_enabled_once_its_adapter_exists() {
        let service = scratch_service();
        let caps = service
            .handle(request(FederationMethod::ListCapabilities, json!({})))
            .unwrap();
        let row = caps["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "federation.cognition")
            .unwrap();
        assert_eq!(row["enabled"], true);
    }

    #[test]
    fn cognize_requires_an_open_consent_epoch() {
        let service = scratch_service();
        let err = service
            .handle(request(
                FederationMethod::Cognize,
                json!({"epoch_id": "missing", "input": "hello"}),
            ))
            .unwrap_err();
        assert_eq!(err.code, FederationErrorCode::InvalidParameters);
        open_epoch(&service, "epoch-c1");
        let ok = service
            .handle(request(
                FederationMethod::Cognize,
                json!({"epoch_id": "epoch-c1", "input": "hello"}),
            ))
            .unwrap();
        assert!(ok["output_digest"].as_str().unwrap().starts_with("sha256:"));
    }

    #[test]
    fn cognize_output_is_bounded_and_digest_bound() {
        let service = scratch_service();
        open_epoch(&service, "epoch-c2");
        let huge = "x".repeat(8_000);
        let out = service
            .handle(request(
                FederationMethod::Cognize,
                json!({"epoch_id": "epoch-c2", "input": huge}),
            ))
            .unwrap();
        let summary = out["output"]["summary"].as_str().unwrap();
        assert!(summary.len() <= 4_096);
        assert!(out["output_digest"].as_str().unwrap().starts_with("sha256:"));
    }
}
