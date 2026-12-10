//! Startup-owned protocol-v3 training authority over the durable ledger.
//!
//! `ManageTraining` records consent-gated ledger transitions only. It never
//! mutates model weights. Without a configured trainer every start refuses with
//! a typed reason after the ledger row exists.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::json;

use crate::app_core::{
    V3Action, V3EntityRecord, V3Event, V3MetricPage, V3MetricQuery, V3OperationState,
    V3OperationStatus, V3ResourceQuery, V3TrainingStart,
};
use crate::runtime::{
    AuditMetadata, NewAuditEvent, RuntimeStore, StoreError, TrainingOperation, TrainingState,
};
use crate::train::consent::{self, Consent};

use super::{HandlerFailure, MemoryEffectRoute, invalid_command_failure};

const CONFIG_VERSION: u32 = 1;
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const TRAIN_CANDIDATES_DATASET: &str = "train-candidates";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StartupDocument {
    version: u32,
    /// Absolute owner-only consent file. Absent or unreadable → no consent digest.
    #[serde(default)]
    consent_path: Option<PathBuf>,
    /// Trainer binding. Missing/`null` means no weight-changing trainer.
    #[serde(default)]
    trainer: Option<TrainerKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TrainerKind {
    /// Hold a running ledger row without mutating weights (cancel/tests only).
    Inert,
}

/// Startup-bound training ledger authority.
#[derive(Clone)]
pub(in crate::daemon) struct TrainingAuthority {
    store: Arc<RuntimeStore>,
    memory: MemoryEffectRoute,
    consent: Option<Consent>,
    trainer: Option<TrainerKind>,
}

impl TrainingAuthority {
    /// Open one owner-only startup document. Requests cannot select paths.
    pub(in crate::daemon) fn open(
        config_path: &Path,
        memory: MemoryEffectRoute,
        store: Arc<RuntimeStore>,
    ) -> Result<Self, ()> {
        validate_private_file(config_path)?;
        let document: StartupDocument =
            serde_json::from_str(&read_bounded(config_path, MAX_CONFIG_BYTES)?).map_err(|_| ())?;
        if document.version != CONFIG_VERSION {
            return Err(());
        }
        let consent = match document.consent_path {
            Some(path) => {
                validate_private_file(&path)?;
                Some(consent::read(&path).map_err(|_| ())?)
            }
            None => None,
        };
        Ok(Self {
            store,
            memory,
            consent,
            trainer: document.trainer,
        })
    }

    pub(in crate::daemon) fn dataset_status(
        &self,
        query: V3ResourceQuery,
    ) -> Result<V3Event, HandlerFailure> {
        query.validate().map_err(|_| invalid_command_failure())?;
        if query.resource_id != TRAIN_CANDIDATES_DATASET {
            return Err(not_found_failure());
        }
        let count = self.train_candidate_count().map_err(|_| runtime_failure())?;
        let state = if count == 0 {
            V3OperationState::NotDownloaded
        } else {
            V3OperationState::Available
        };
        let record = V3EntityRecord {
            id: TRAIN_CANDIDATES_DATASET.to_owned(),
            label: format!("train_candidate rows={count}"),
            state,
        };
        record.validate().map_err(|_| runtime_failure())?;
        Ok(V3Event::TrainingDatasetStatus(record))
    }

    pub(in crate::daemon) fn start(
        &self,
        request: V3TrainingStart,
    ) -> Result<V3Event, HandlerFailure> {
        request.validate().map_err(|_| invalid_command_failure())?;
        if request.dataset_id != TRAIN_CANDIDATES_DATASET {
            return Err(invalid_command_failure());
        }
        let now = now_ms().map_err(|_| runtime_failure())?;
        let Some(consent) = &self.consent else {
            let created = self
                .store
                .create_training_operation(&request, now)
                .map_err(map_store)?;
            let refused = self
                .store
                .transition_training_operation_with_reason(
                    &created.operation_id,
                    TrainingState::Refused,
                    "missing_consent_digest",
                    now.saturating_add(1),
                )
                .map_err(map_store)?;
            self.audit(&refused, "start_refused_missing_consent")?;
            return Ok(V3Event::TrainingStatus(status(&refused)));
        };
        let _consent_digest = &consent.digest;
        let created = self
            .store
            .create_training_operation(&request, now)
            .map_err(map_store)?;
        match self.trainer {
            None => {
                let refused = self
                    .store
                    .transition_training_operation_with_reason(
                        &created.operation_id,
                        TrainingState::Refused,
                        "no_trainer_configured",
                        now.saturating_add(1),
                    )
                    .map_err(map_store)?;
                self.audit(&refused, "start_refused_no_trainer")?;
                Ok(V3Event::TrainingStatus(status(&refused)))
            }
            Some(TrainerKind::Inert) => {
                let running = self
                    .store
                    .transition_training_operation(
                        &created.operation_id,
                        TrainingState::Running,
                        now.saturating_add(1),
                    )
                    .map_err(map_store)?;
                self.audit(&running, "start_inert_running")?;
                Ok(V3Event::TrainingStatus(status(&running)))
            }
        }
    }

    pub(in crate::daemon) fn status(
        &self,
        query: V3ResourceQuery,
    ) -> Result<V3Event, HandlerFailure> {
        query.validate().map_err(|_| invalid_command_failure())?;
        let record = self
            .store
            .training_operation(&query.resource_id)
            .map_err(map_store)?;
        Ok(V3Event::TrainingStatus(status(&record)))
    }

    pub(in crate::daemon) fn cancel(&self, action: V3Action) -> Result<V3Event, HandlerFailure> {
        action.validate().map_err(|_| invalid_command_failure())?;
        let now = now_ms().map_err(|_| runtime_failure())?;
        let current = self
            .store
            .training_operation(&action.resource_id)
            .map_err(map_store)?;
        if !matches!(
            current.state,
            TrainingState::Prepared | TrainingState::Running | TrainingState::Evaluated
        ) {
            return Err(conflict_failure());
        }
        let cancelled = self
            .store
            .transition_training_operation(&action.resource_id, TrainingState::Cancelled, now)
            .map_err(map_store)?;
        self.audit(&cancelled, "cancel")?;
        Ok(V3Event::TrainingStatus(status(&cancelled)))
    }

    pub(in crate::daemon) fn metrics(
        &self,
        query: V3MetricQuery,
    ) -> Result<V3Event, HandlerFailure> {
        query.validate().map_err(|_| invalid_command_failure())?;
        let record = self
            .store
            .training_operation(&query.operation_id)
            .map_err(map_store)?;
        let after = query.page.after;
        let through = query.page.through.unwrap_or(after);
        let page = V3MetricPage {
            operation_id: record.operation_id,
            after,
            through,
            metrics: Vec::new(),
        };
        page.validate().map_err(|_| runtime_failure())?;
        Ok(V3Event::TrainingMetrics(page))
    }

    pub(in crate::daemon) fn promote(&self, action: V3Action) -> Result<V3Event, HandlerFailure> {
        self.refuse_adapter_mutation(action, "promote_refused_no_weights")
    }

    pub(in crate::daemon) fn rollback(&self, action: V3Action) -> Result<V3Event, HandlerFailure> {
        self.refuse_adapter_mutation(action, "rollback_refused_no_weights")
    }

    fn refuse_adapter_mutation(
        &self,
        action: V3Action,
        audit_action: &str,
    ) -> Result<V3Event, HandlerFailure> {
        action.validate().map_err(|_| invalid_command_failure())?;
        let now = now_ms().map_err(|_| runtime_failure())?;
        let current = self
            .store
            .training_operation(&action.resource_id)
            .map_err(map_store)?;
        if current.state.terminal_for_adapter() {
            return Err(conflict_failure());
        }
        let refused = self
            .store
            .transition_training_operation_with_reason(
                &action.resource_id,
                TrainingState::Refused,
                "no_trainer_configured",
                now,
            )
            .map_err(map_store)?;
        self.audit(&refused, audit_action)?;
        Ok(V3Event::AdapterStatus(status(&refused)))
    }

    fn train_candidate_count(&self) -> anyhow::Result<usize> {
        let store =
            crate::memory::open_backend_exact(self.memory.state_root(), self.memory.backend())?;
        let rows = store.filter(Some("train_candidate"), None, 10_000)?;
        Ok(rows.len())
    }

    fn audit(&self, record: &TrainingOperation, action: &str) -> Result<(), HandlerFailure> {
        self.store
            .record_audit(NewAuditEvent {
                run_id: None,
                action: format!("v3_training_{action}"),
                outcome: record.state.as_audit_outcome().to_owned(),
                metadata: AuditMetadata::new(json!({
                    "operation_id": record.operation_id,
                    "dataset_ref": record.dataset_ref,
                    "base_model_id": record.base_model_id,
                    "base_revision": record.base_revision,
                    "state": record.state.as_str(),
                    "refuse_reason": record.refuse_reason,
                    "weights_mutated": false,
                }))
                .map_err(|_| runtime_failure())?,
            })
            .map_err(|_| runtime_failure())?;
        Ok(())
    }
}

trait TrainingStateExt {
    fn as_str(self) -> &'static str;
    fn as_audit_outcome(self) -> &'static str;
    fn terminal_for_adapter(self) -> bool;
}

impl TrainingStateExt for TrainingState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Running => "running",
            Self::Evaluated => "evaluated",
            Self::Promoted => "promoted",
            Self::Refused => "refused",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    fn as_audit_outcome(self) -> &'static str {
        match self {
            Self::Prepared | Self::Running | Self::Evaluated => "accepted",
            Self::Promoted => "succeeded",
            Self::Refused | Self::Cancelled | Self::Interrupted => "refused",
        }
    }

    fn terminal_for_adapter(self) -> bool {
        matches!(
            self,
            Self::Promoted | Self::Refused | Self::Cancelled | Self::Interrupted
        )
    }
}

fn status(record: &TrainingOperation) -> V3OperationStatus {
    V3OperationStatus {
        operation_id: record.operation_id.clone(),
        resource_id: record.dataset_ref.clone(),
        state: match record.state {
            TrainingState::Prepared => V3OperationState::Queued,
            TrainingState::Running => V3OperationState::Running,
            TrainingState::Evaluated | TrainingState::Promoted => V3OperationState::Succeeded,
            TrainingState::Refused => V3OperationState::Denied,
            TrainingState::Cancelled => V3OperationState::Cancelled,
            TrainingState::Interrupted => V3OperationState::Failed,
        },
        progress_basis_points: match record.state {
            TrainingState::Prepared => 0,
            TrainingState::Running => 100,
            TrainingState::Evaluated => 9_000,
            TrainingState::Promoted => 10_000,
            TrainingState::Refused | TrainingState::Cancelled | TrainingState::Interrupted => 0,
        },
    }
}

fn map_store(error: StoreError) -> HandlerFailure {
    match error {
        StoreError::TrainingOperationNotFound(_) => not_found_failure(),
        StoreError::TrainingOperationConflict => conflict_failure(),
        StoreError::TrainingOperationCapacity => HandlerFailure::new(
            "resource_exhausted",
            "training operation ledger reached its bounded capacity",
        ),
        StoreError::InvalidInput(_) => invalid_command_failure(),
        _ => runtime_failure(),
    }
}

const fn not_found_failure() -> HandlerFailure {
    HandlerFailure::new("not_found", "training resource was not found")
}

const fn conflict_failure() -> HandlerFailure {
    HandlerFailure::new(
        "conflict",
        "training operation conflicts with durable state",
    )
}

const fn runtime_failure() -> HandlerFailure {
    HandlerFailure::new(
        "runtime_unavailable",
        "training authority is temporarily unavailable",
    )
}

fn read_bounded(path: &Path, maximum: u64) -> Result<String, ()> {
    let metadata = std::fs::metadata(path).map_err(|_| ())?;
    if !metadata.is_file() || metadata.len() > maximum {
        return Err(());
    }
    std::fs::read_to_string(path).map_err(|_| ())
}

#[cfg(unix)]
fn validate_private_file(path: &Path) -> Result<(), ()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    let metadata = std::fs::symlink_metadata(path).map_err(|_| ())?;
    if !path.is_absolute()
        || !metadata.file_type().is_file()
        || metadata.file_type().is_symlink()
        || metadata.uid() != nix::unistd::Uid::effective().as_raw()
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(());
    }
    Ok(())
}

#[cfg(not(unix))]
fn validate_private_file(_path: &Path) -> Result<(), ()> {
    Err(())
}

fn now_ms() -> Result<u64, ()> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ())?;
    u64::try_from(elapsed.as_millis()).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::V3PageQuery;
    use crate::daemon::runtime_v3::V3RuntimeAuthority;
    use crate::runtime::RuntimeStore;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::Arc;

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "abbey-training-authority-{}-{}-{}",
            name,
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    fn write_private(path: &Path, body: &str) {
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn authority(root: &Path, consent: bool, trainer: Option<&str>) -> TrainingAuthority {
        let consent_path = root.join("consent.txt");
        if consent {
            write_private(&consent_path, "abbey-train-consent: v1\n");
        }
        let config = root.join("training.json");
        let trainer_json = match trainer {
            Some(value) => format!(r#""{value}""#),
            None => "null".to_owned(),
        };
        let consent_json = if consent {
            format!(r#""{}""#, consent_path.display())
        } else {
            "null".to_owned()
        };
        write_private(
            &config,
            &format!(
                r#"{{"version":1,"consent_path":{consent_json},"trainer":{trainer_json}}}"#
            ),
        );
        let store = Arc::new(RuntimeStore::open(&root.join("runtime.sqlite")).unwrap());
        let memory = MemoryEffectRoute::new(root.to_path_buf(), "sqlite".to_owned());
        TrainingAuthority::open(&config, memory, store).unwrap()
    }

    #[test]
    fn manage_training_contract_states_it_does_not_mutate_weights_without_a_trainer() {
        let root = scratch("no-trainer");
        let auth = authority(&root, true, None);
        let status = match auth
            .start(V3TrainingStart {
                dataset_id: TRAIN_CANDIDATES_DATASET.to_owned(),
                base_model_id: "gemma-e4b".to_owned(),
                base_revision: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                operation_id: "op-no-trainer".to_owned(),
                seed: 1,
            })
            .unwrap()
        {
            V3Event::TrainingStatus(status) => status,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(status.state, V3OperationState::Denied);
        assert_eq!(
            auth.store.training_operation("op-no-trainer").unwrap().refuse_reason,
            "no_trainer_configured"
        );
        assert!(!root.join("adapter.bin").exists());
        assert!(!root.join("weights.bin").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn start_training_without_a_consent_digest_is_refused() {
        let root = scratch("no-consent");
        let auth = authority(&root, false, None);
        let status = match auth
            .start(V3TrainingStart {
                dataset_id: TRAIN_CANDIDATES_DATASET.to_owned(),
                base_model_id: "gemma-e4b".to_owned(),
                base_revision: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                operation_id: "op-no-consent".to_owned(),
                seed: 2,
            })
            .unwrap()
        {
            V3Event::TrainingStatus(status) => status,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(status.state, V3OperationState::Denied);
        assert_eq!(
            auth.store
                .training_operation("op-no-consent")
                .unwrap()
                .refuse_reason,
            "missing_consent_digest"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancel_training_signals_the_running_operation() {
        let root = scratch("cancel");
        let auth = authority(&root, true, Some("inert"));
        auth.start(V3TrainingStart {
            dataset_id: TRAIN_CANDIDATES_DATASET.to_owned(),
            base_model_id: "gemma-e4b".to_owned(),
            base_revision: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            operation_id: "op-cancel".to_owned(),
            seed: 3,
        })
        .unwrap();
        let cancelled = match auth
            .cancel(V3Action {
                resource_id: "op-cancel".to_owned(),
                operation_id: "cancel-1".to_owned(),
            })
            .unwrap()
        {
            V3Event::TrainingStatus(status) => status,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(cancelled.state, V3OperationState::Cancelled);
        assert_eq!(
            auth.store.training_operation("op-cancel").unwrap().state,
            TrainingState::Cancelled
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn training_authority_negotiates_only_with_startup_document() {
        use crate::app_core::{V3Capability, V3CapabilitySet, V3Command, V3GrantRequest};

        let store = Arc::new(RuntimeStore::open(Path::new(":memory:")).unwrap());
        let memory = MemoryEffectRoute::new(PathBuf::from("/tmp"), "sqlite".to_owned());
        let without = V3RuntimeAuthority::from_provider_routes(
            [],
            Vec::new(),
            Arc::clone(&store),
            memory,
            None,
            None,
            None,
        )
        .unwrap();
        let requested = V3CapabilitySet::from_sorted(vec![V3Capability::ReadTraining]).unwrap();
        let V3Event::Negotiated(negotiated) = without
            .handle(V3Command::Negotiate(V3GrantRequest {
                supported_versions: vec![3],
                requested: requested.clone(),
            }))
            .unwrap()
        else {
            panic!("expected negotiation");
        };
        assert!(negotiated.granted.as_slice().is_empty());
        let root = scratch("negotiate");
        let training = authority(&root, true, None);
        let with = V3RuntimeAuthority::from_provider_routes(
            [],
            Vec::new(),
            store,
            MemoryEffectRoute::new(root.clone(), "sqlite".to_owned()),
            None,
            Some(training),
            None,
        )
        .unwrap();
        let V3Event::Negotiated(negotiated) = with
            .handle(V3Command::Negotiate(V3GrantRequest {
                supported_versions: vec![3],
                requested: V3CapabilitySet::from_sorted(vec![
                    V3Capability::ReadTraining,
                    V3Capability::ManageTraining,
                ])
                .unwrap(),
            }))
            .unwrap()
        else {
            panic!("expected negotiation");
        };
        assert!(negotiated.granted.contains(V3Capability::ReadTraining));
        assert!(negotiated.granted.contains(V3Capability::ManageTraining));
        let _ = V3PageQuery::default();
        let _ = fs::remove_dir_all(&root);
    }
}
