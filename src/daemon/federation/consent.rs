//! Durable consent-epoch federation adapter.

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
        .ok_or_else(|| invalid("consent parameters must be an object"))?;
    let epoch_id = params
        .get("epoch_id")
        .and_then(Value::as_str)
        .filter(|s| (1..=128).contains(&s.len()))
        .ok_or_else(|| invalid("epoch_id is required"))?;

    match request.method {
        super::FederationMethod::OpenConsentEpoch => store
            .federation_open_consent(&request.request_id, &request.parameters_digest, epoch_id)
            .map_err(map_store),
        super::FederationMethod::AttestConsent => {
            let attestation = params
                .get("attestation")
                .and_then(Value::as_str)
                .filter(|s| (1..=4_096).contains(&s.len()))
                .ok_or_else(|| invalid("attestation is required"))?;
            store
                .federation_attest_consent(
                    &request.request_id,
                    &request.parameters_digest,
                    epoch_id,
                    attestation,
                )
                .map_err(map_store)
        }
        super::FederationMethod::CloseConsentEpoch => store
            .federation_close_consent(&request.request_id, &request.parameters_digest, epoch_id)
            .map_err(map_store),
        super::FederationMethod::ResumeConsentEpoch => {
            let prior = params
                .get("prior_epoch_digest")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("prior_epoch_digest is required"))?;
            store
                .federation_resume_consent(
                    &request.request_id,
                    &request.parameters_digest,
                    epoch_id,
                    prior,
                )
                .map_err(map_store)
        }
        _ => Err(FederationError {
            code: FederationErrorCode::InvalidParameters,
            message: "not a consent method".into(),
        }),
    }
}

fn invalid(message: &'static str) -> FederationError {
    FederationError {
        code: FederationErrorCode::InvalidParameters,
        message: message.into(),
    }
}

fn map_store(error: StoreError) -> FederationError {
    match error {
        StoreError::IdempotencyConflict => FederationError {
            code: FederationErrorCode::InvalidParameters,
            message: "consent epoch transition refused".into(),
        },
        StoreError::Database(ref e)
            if e.to_string().contains("UNIQUE") || e.to_string().contains("no rows") =>
        {
            FederationError {
                code: FederationErrorCode::InvalidParameters,
                message: "consent epoch is unknown or already recorded".into(),
            }
        }
        other => FederationError {
            code: FederationErrorCode::Internal,
            message: format!("consent adapter failed: {other}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{request, scratch_service};
    use super::super::{FederationErrorCode, FederationMethod};
    use serde_json::json;
    // json! used by tests only

    #[test]
    fn consent_is_enabled_once_its_adapter_exists() {
        let service = scratch_service();
        let caps = service
            .handle(request(FederationMethod::ListCapabilities, json!({})))
            .unwrap();
        let row = caps["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "federation.consent")
            .unwrap();
        assert_eq!(row["enabled"], true);
    }

    #[test]
    fn a_closed_epoch_cannot_be_attested() {
        let service = scratch_service();
        let open = service
            .handle(request(
                FederationMethod::OpenConsentEpoch,
                json!({"epoch_id": "epoch-1"}),
            ))
            .unwrap();
        assert_eq!(open["state"], "open");
        service
            .handle(request(
                FederationMethod::CloseConsentEpoch,
                json!({"epoch_id": "epoch-1"}),
            ))
            .unwrap();
        let err = service
            .handle(request(
                FederationMethod::AttestConsent,
                json!({"epoch_id": "epoch-1", "attestation": "yes"}),
            ))
            .unwrap_err();
        assert_eq!(err.code, FederationErrorCode::InvalidParameters);
    }

    #[test]
    fn resume_requires_the_exact_prior_epoch_digest() {
        let service = scratch_service();
        let open = service
            .handle(request(
                FederationMethod::OpenConsentEpoch,
                json!({"epoch_id": "epoch-2"}),
            ))
            .unwrap();
        let digest = open["epoch_digest"].as_str().unwrap().to_owned();
        service
            .handle(request(
                FederationMethod::CloseConsentEpoch,
                json!({"epoch_id": "epoch-2"}),
            ))
            .unwrap();
        let err = service
            .handle(request(
                FederationMethod::ResumeConsentEpoch,
                json!({
                    "epoch_id": "epoch-2",
                    "prior_epoch_digest": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
                }),
            ))
            .unwrap_err();
        assert_eq!(err.code, FederationErrorCode::InvalidParameters);
        let resumed = service
            .handle(request(
                FederationMethod::ResumeConsentEpoch,
                json!({"epoch_id": "epoch-2", "prior_epoch_digest": digest}),
            ))
            .unwrap();
        assert_eq!(resumed["state"], "open");
    }
}
