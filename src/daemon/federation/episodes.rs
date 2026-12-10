//! Durable episode proposal adapter (runtime.sqlite; proposals until committed).

use serde_json::Value;

use super::{FederationError, FederationErrorCode, FederationMethod, FederationRequest};
use crate::runtime::{RuntimeStore, StoreError};

pub(super) fn handle(
    store: &RuntimeStore,
    request: &FederationRequest,
) -> Result<Value, FederationError> {
    match request.method {
        FederationMethod::ProposeEpisodeWrite => {
            let payload = request
                .parameters
                .get("episode")
                .cloned()
                .filter(|v| !v.is_null())
                .ok_or_else(|| invalid("episode is required"))?;
            store
                .federation_propose_episode(
                    &request.request_id,
                    &request.parameters_digest,
                    &payload,
                )
                .map_err(map_store)
        }
        FederationMethod::RetrieveEpisodes => {
            let limit = request
                .parameters
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(32) as usize;
            store
                .federation_retrieve_episodes(limit)
                .map_err(map_store)
        }
        _ => Err(invalid("not an episodes method")),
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
            code: FederationErrorCode::ParametersDigestMismatch,
            message: "episode proposal digest mismatch".into(),
        },
        other => FederationError {
            code: FederationErrorCode::Internal,
            message: format!("episodes adapter failed: {other}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{request, scratch_service};
    use super::super::FederationMethod;
    use serde_json::json;

    #[test]
    fn episodes_are_enabled_once_their_adapter_exists() {
        let service = scratch_service();
        let caps = service
            .handle(request(FederationMethod::ListCapabilities, json!({})))
            .unwrap();
        let row = caps["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "federation.episodes")
            .unwrap();
        assert_eq!(row["enabled"], true);
    }

    #[test]
    fn episode_write_is_a_proposal_until_committed() {
        let service = scratch_service();
        let proposed = service
            .handle(request(
                FederationMethod::ProposeEpisodeWrite,
                json!({"episode": {"kind": "note", "body": "hello"}}),
            ))
            .unwrap();
        assert_eq!(proposed["state"], "proposed");
        assert_eq!(proposed["committed"], false);
        let listed = service
            .handle(request(
                FederationMethod::RetrieveEpisodes,
                json!({"limit": 10}),
            ))
            .unwrap();
        assert_eq!(listed["episodes"][0]["state"], "proposed");
    }
}
