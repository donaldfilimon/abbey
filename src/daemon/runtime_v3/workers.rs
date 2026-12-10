//! Local-IPC worker inventory and job control over ABI worker contracts.
//!
//! Negotiation grants `read_workers` / `cancel_jobs` only when a startup
//! adapter binds an exact local worker inventory. Absent that adapter the
//! commands stay capability-denied. Network/mTLS workers remain out of scope.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use abi_worker::{
    Admission, CancellationRequest, CoordinatorTrustStore, JobEnvelope, JobLease, JobRequest,
    MemoryControlStore, WorkerCapability, WorkerIdentity, WorkerLimits, WorkerManager,
};
use ed25519_dalek::SigningKey;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::app_core::{
    V3Action, V3EntityPage, V3EntityRecord, V3Event, V3OperationState, V3OperationStatus,
    V3PageQuery, V3ResourceQuery,
};
use crate::runtime::{AuditMetadata, NewAuditEvent, RuntimeStore};

use super::{HandlerFailure, invalid_command_failure};

const CONFIG_VERSION: u32 = 1;
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const DEFAULT_MAX_ACTIVE_JOBS: u32 = 4;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StartupDocument {
    version: u32,
    workers: Vec<WorkerEntry>,
    #[serde(default = "default_max_active_jobs")]
    max_active_jobs: u32,
    coordinator_key_id: String,
    coordinator_audience: String,
    /// 64-char hex Ed25519 secret used only inside the owner-only startup document.
    coordinator_signing_key_hex: String,
}

const fn default_max_active_jobs() -> u32 {
    DEFAULT_MAX_ACTIVE_JOBS
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerEntry {
    worker_id: String,
    namespace: String,
    label: String,
    capability: String,
    capability_revision: String,
}

struct TrackedJob {
    lease: JobLease,
    worker_id: String,
    namespace: String,
    state: V3OperationState,
    expires_at_unix_ms: i64,
}

#[allow(dead_code)] // read by submit_local_job (test/local automation entrypoint)
struct BoundWorker {
    namespace: String,
    capability: String,
    capability_revision: String,
    manager: Mutex<WorkerManager<MemoryControlStore>>,
}

struct Inner {
    inventory: Vec<V3EntityRecord>,
    workers: BTreeMap<String, BoundWorker>,
    signing_key: SigningKey,
    signer_key_id: String,
    coordinator_audience: String,
    #[allow(dead_code)] // enforced inside submit_local_job
    max_active_jobs: u32,
    jobs: Mutex<BTreeMap<String, TrackedJob>>,
    store: Arc<RuntimeStore>,
}

// Local job admission is reachable from tests and future local automation; the
// protocol still has no SubmitJob command, so the lib binary does not call it.

/// Startup-bound local IPC worker authority.
#[derive(Clone)]
pub(in crate::daemon) struct WorkerAuthority {
    inner: Arc<Inner>,
}

impl WorkerAuthority {
    /// Open one owner-only startup inventory. Requests cannot select workers.
    pub(in crate::daemon) fn open(
        config_path: &Path,
        store: Arc<RuntimeStore>,
    ) -> Result<Self, ()> {
        validate_private_file(config_path)?;
        let document: StartupDocument =
            serde_json::from_str(&read_bounded(config_path, MAX_CONFIG_BYTES)?).map_err(|_| ())?;
        if document.version != CONFIG_VERSION
            || document.workers.is_empty()
            || document.max_active_jobs == 0
            || document.coordinator_key_id.is_empty()
            || document.coordinator_audience.is_empty()
        {
            return Err(());
        }
        let signing_bytes = parse_hex_key(&document.coordinator_signing_key_hex)?;
        let signing_key = SigningKey::from_bytes(&signing_bytes);
        let mut trust = CoordinatorTrustStore::new();
        trust
            .insert(
                document.coordinator_key_id.clone(),
                document.coordinator_audience.clone(),
                signing_key.verifying_key().as_bytes(),
            )
            .map_err(|_| ())?;

        let mut inventory = Vec::with_capacity(document.workers.len());
        let mut workers = BTreeMap::new();
        for entry in &document.workers {
            validate_id(&entry.worker_id)?;
            validate_id(&entry.namespace)?;
            validate_id(&entry.capability)?;
            validate_id(&entry.capability_revision)?;
            if entry.label.is_empty() || entry.label.len() > 256 {
                return Err(());
            }
            let identity = WorkerIdentity::new(
                entry.worker_id.clone(),
                entry.namespace.clone(),
                vec![document.coordinator_audience.clone()],
            )
            .map_err(|_| ())?;
            let capability =
                WorkerCapability::new(entry.capability.clone(), entry.capability_revision.clone(), 1)
                    .map_err(|_| ())?;
            let limits = WorkerLimits {
                active_jobs: document.max_active_jobs as usize,
                active_jobs_per_principal: document.max_active_jobs as usize,
                lease_ms: 5_000,
                ..WorkerLimits::default()
            };
            let manager = WorkerManager::new(
                identity,
                [capability],
                trust.clone(),
                limits,
                MemoryControlStore::new(),
            )
            .map_err(|_| ())?;
            workers.insert(
                entry.worker_id.clone(),
                BoundWorker {
                    namespace: entry.namespace.clone(),
                    capability: entry.capability.clone(),
                    capability_revision: entry.capability_revision.clone(),
                    manager: Mutex::new(manager),
                },
            );
            inventory.push(V3EntityRecord {
                id: entry.worker_id.clone(),
                label: entry.label.clone(),
                state: V3OperationState::Available,
            });
        }
        inventory.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(Self {
            inner: Arc::new(Inner {
                inventory,
                workers,
                signing_key,
                signer_key_id: document.coordinator_key_id,
                coordinator_audience: document.coordinator_audience,
                max_active_jobs: document.max_active_jobs,
                jobs: Mutex::new(BTreeMap::new()),
                store,
            }),
        })
    }

    pub(in crate::daemon) fn list_clusters(
        &self,
        page: V3PageQuery,
    ) -> Result<V3Event, HandlerFailure> {
        page_entities(&[], page).map(V3Event::Clusters)
    }

    pub(in crate::daemon) fn list_workers(
        &self,
        page: V3PageQuery,
    ) -> Result<V3Event, HandlerFailure> {
        page_entities(&self.inner.inventory, page).map(V3Event::Workers)
    }

    pub(in crate::daemon) fn worker_health(
        &self,
        query: V3ResourceQuery,
    ) -> Result<V3Event, HandlerFailure> {
        query.validate().map_err(|_| invalid_command_failure())?;
        let record = self
            .inner
            .inventory
            .iter()
            .find(|worker| worker.id == query.resource_id)
            .cloned()
            .ok_or_else(not_found_failure)?;
        Ok(V3Event::WorkerHealth(record))
    }

    pub(in crate::daemon) fn job_status(
        &self,
        query: V3ResourceQuery,
    ) -> Result<V3Event, HandlerFailure> {
        query.validate().map_err(|_| invalid_command_failure())?;
        self.expire_jobs().map_err(|_| runtime_failure())?;
        let jobs = self.inner.jobs.lock().map_err(|_| runtime_failure())?;
        let job = jobs.get(&query.resource_id).ok_or_else(not_found_failure)?;
        Ok(V3Event::JobStatus(job_status_event(
            &query.resource_id,
            job,
        )))
    }

    pub(in crate::daemon) fn cancel_job(
        &self,
        action: V3Action,
    ) -> Result<V3Event, HandlerFailure> {
        action.validate().map_err(|_| invalid_command_failure())?;
        self.expire_jobs().map_err(|_| runtime_failure())?;
        let mut jobs = self.inner.jobs.lock().map_err(|_| runtime_failure())?;
        let job = jobs
            .get_mut(&action.resource_id)
            .ok_or_else(not_found_failure)?;
        if job.state != V3OperationState::Running {
            return Err(conflict_failure());
        }
        let worker = self
            .inner
            .workers
            .get(&job.worker_id)
            .ok_or_else(not_found_failure)?;
        let now = i64::try_from(now_ms().map_err(|_| runtime_failure())?).map_err(|_| runtime_failure())?;
        let cancel = CancellationRequest::sign(
            job.lease.job_id,
            job.lease.request_digest.clone(),
            "operator",
            job.worker_id.clone(),
            job.namespace.clone(),
            self.inner.coordinator_audience.clone(),
            now,
            "operator-cancel",
            self.inner.signer_key_id.clone(),
            &self.inner.signing_key,
        )
        .map_err(|_| runtime_failure())?;
        worker
            .manager
            .lock()
            .map_err(|_| runtime_failure())?
            .cancel(&cancel, now)
            .map_err(|_| runtime_failure())?;
        job.state = V3OperationState::Cancelled;
        let status = job_status_event(&action.resource_id, job);
        drop(jobs);
        self.audit("cancel_job", &status)?;
        Ok(V3Event::JobStatus(status))
    }

    /// Admit one local signed job for tests and local automation.
    #[allow(dead_code)]
    pub(in crate::daemon) fn submit_local_job(
        &self,
        worker_id: &str,
        operation_id: &str,
        lease_ms: i64,
    ) -> Result<V3OperationStatus, HandlerFailure> {
        validate_id(worker_id).map_err(|_| invalid_command_failure())?;
        validate_id(operation_id).map_err(|_| invalid_command_failure())?;
        self.expire_jobs().map_err(|_| runtime_failure())?;
        {
            let jobs = self.inner.jobs.lock().map_err(|_| runtime_failure())?;
            let active = jobs
                .values()
                .filter(|job| job.state == V3OperationState::Running)
                .count();
            if active as u32 >= self.inner.max_active_jobs {
                return Err(HandlerFailure::new(
                    "resource_exhausted",
                    "worker job quota exhausted",
                ));
            }
            if jobs.contains_key(operation_id) {
                return Err(conflict_failure());
            }
        }
        let worker = self
            .inner
            .workers
            .get(worker_id)
            .ok_or_else(not_found_failure)?;
        let now = i64::try_from(now_ms().map_err(|_| runtime_failure())?).map_err(|_| runtime_failure())?;
        let request = JobRequest::new(
            worker.capability.clone(),
            worker.capability_revision.clone(),
            "local-ipc",
            json!({}),
            1024,
            1,
        )
        .map_err(|_| runtime_failure())?;
        let envelope = JobEnvelope::sign(
            Uuid::new_v4(),
            "operator",
            worker_id,
            worker.namespace.clone(),
            self.inner.coordinator_audience.clone(),
            now,
            now.saturating_add(lease_ms.max(1)),
            Uuid::new_v4(),
            request,
            self.inner.signer_key_id.clone(),
            &self.inner.signing_key,
        )
        .map_err(|_| runtime_failure())?;
        let admission = worker
            .manager
            .lock()
            .map_err(|_| runtime_failure())?
            .submit(&envelope, now)
            .map_err(|_| runtime_failure())?;
        let lease = match admission {
            Admission::Leased(lease) | Admission::ExistingLease(lease) => lease,
            Admission::Cached(_) => return Err(conflict_failure()),
        };
        let tracked = TrackedJob {
            lease,
            worker_id: worker_id.to_owned(),
            namespace: worker.namespace.clone(),
            state: V3OperationState::Running,
            expires_at_unix_ms: now.saturating_add(lease_ms.max(1)),
        };
        let status = job_status_event(operation_id, &tracked);
        self.inner
            .jobs
            .lock()
            .map_err(|_| runtime_failure())?
            .insert(operation_id.to_owned(), tracked);
        self.audit("submit_job", &status)?;
        Ok(status)
    }

    fn expire_jobs(&self) -> Result<(), ()> {
        let now = i64::try_from(now_ms()?).map_err(|_| ())?;
        let mut jobs = self.inner.jobs.lock().map_err(|_| ())?;
        for job in jobs.values_mut() {
            if job.state == V3OperationState::Running && job.expires_at_unix_ms <= now {
                job.state = V3OperationState::Failed;
            }
        }
        Ok(())
    }

    fn audit(&self, action: &str, status: &V3OperationStatus) -> Result<(), HandlerFailure> {
        self.inner
            .store
            .record_audit(NewAuditEvent {
                run_id: None,
                action: format!("v3_worker_{action}"),
                outcome: match status.state {
                    V3OperationState::Running => "accepted",
                    V3OperationState::Cancelled => "cancelled",
                    V3OperationState::Failed | V3OperationState::Denied => "refused",
                    _ => "accepted",
                }
                .to_owned(),
                metadata: AuditMetadata::new(json!({
                    "operation_id": status.operation_id,
                    "resource_id": status.resource_id,
                    "state": format!("{:?}", status.state),
                }))
                .map_err(|_| runtime_failure())?,
            })
            .map_err(|_| runtime_failure())?;
        Ok(())
    }
}

fn job_status_event(operation_id: &str, job: &TrackedJob) -> V3OperationStatus {
    V3OperationStatus {
        operation_id: operation_id.to_owned(),
        resource_id: job.worker_id.clone(),
        state: job.state,
        progress_basis_points: match job.state {
            V3OperationState::Running => 100,
            V3OperationState::Succeeded | V3OperationState::Cancelled => 10_000,
            _ => 0,
        },
    }
}

fn page_entities(
    records: &[V3EntityRecord],
    page: V3PageQuery,
) -> Result<V3EntityPage, HandlerFailure> {
    page.validate().map_err(|_| invalid_command_failure())?;
    let snapshot = u64::try_from(records.len()).map_err(|_| runtime_failure())?;
    let through = page.through.unwrap_or(snapshot);
    if through > snapshot || page.after > through {
        return Err(invalid_command_failure());
    }
    let available = through.saturating_sub(page.after);
    let take = available.min(u64::from(page.limit));
    let skip = usize::try_from(page.after).map_err(|_| invalid_command_failure())?;
    let take = usize::try_from(take).map_err(|_| invalid_command_failure())?;
    Ok(V3EntityPage {
        after: page.after,
        through,
        records: records.iter().skip(skip).take(take).cloned().collect(),
    })
}

fn parse_hex_key(value: &str) -> Result<[u8; 32], ()> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(());
    }
    let mut out = [0_u8; 32];
    for (index, chunk) in value.as_bytes().chunks(2).enumerate() {
        let text = std::str::from_utf8(chunk).map_err(|_| ())?;
        out[index] = u8::from_str_radix(text, 16).map_err(|_| ())?;
    }
    Ok(out)
}

fn validate_id(value: &str) -> Result<(), ()> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
    {
        return Err(());
    }
    Ok(())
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

const fn not_found_failure() -> HandlerFailure {
    HandlerFailure::new("not_found", "worker resource was not found")
}

const fn conflict_failure() -> HandlerFailure {
    HandlerFailure::new("conflict", "worker job conflicts with durable state")
}

const fn runtime_failure() -> HandlerFailure {
    HandlerFailure::new(
        "runtime_unavailable",
        "worker authority is temporarily unavailable",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::{V3Capability, V3CapabilitySet, V3Command, V3GrantRequest};
    use super::super::{MemoryEffectRoute, V3RuntimeAuthority};
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "abbey-worker-authority-{}-{}-{}",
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

    fn authority(root: &Path, max_active_jobs: u32) -> WorkerAuthority {
        let config = root.join("workers.json");
        let key = "11".repeat(32);
        write_private(
            &config,
            &format!(
                r#"{{
                    "version": 1,
                    "max_active_jobs": {max_active_jobs},
                    "coordinator_key_id": "coord-1",
                    "coordinator_audience": "coord-audience",
                    "coordinator_signing_key_hex": "{key}",
                    "workers": [{{
                        "worker_id": "worker-a",
                        "namespace": "local",
                        "label": "Local IPC worker A",
                        "capability": "echo",
                        "capability_revision": "1"
                    }}]
                }}"#
            ),
        );
        let store = Arc::new(RuntimeStore::open(&root.join("runtime.sqlite")).unwrap());
        WorkerAuthority::open(&config, store).unwrap()
    }

    #[test]
    fn local_ipc_worker_inventory_is_truthful_and_negotiated() {
        let root = scratch("inventory");
        let workers = authority(&root, 2);
        let store = Arc::new(RuntimeStore::open(Path::new(":memory:")).unwrap());
        let authority = V3RuntimeAuthority::from_provider_routes(
            [],
            Vec::new(),
            store,
            MemoryEffectRoute::new(root.clone(), "sqlite".to_owned()),
            None,
            None,
            Some(workers.clone()),
        )
        .unwrap();
        let requested = V3CapabilitySet::from_sorted(vec![V3Capability::ReadWorkers]).unwrap();
        let V3Event::Negotiated(negotiated) = authority
            .handle(V3Command::Negotiate(V3GrantRequest {
                supported_versions: vec![3],
                requested,
            }))
            .unwrap()
        else {
            panic!("expected negotiation");
        };
        assert!(negotiated.granted.contains(V3Capability::ReadWorkers));
        let V3Event::Workers(page) = authority
            .handle(V3Command::ListWorkers(V3PageQuery::default()))
            .unwrap()
        else {
            panic!("expected workers");
        };
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].id, "worker-a");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_job_lease_expires_and_is_reported_not_retried_silently() {
        let root = scratch("expire");
        let workers = authority(&root, 2);
        workers
            .submit_local_job("worker-a", "job-expire", 1)
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let V3Event::JobStatus(status) = workers
            .job_status(V3ResourceQuery {
                resource_id: "job-expire".into(),
            })
            .unwrap()
        else {
            panic!("expected job status");
        };
        assert_eq!(status.state, V3OperationState::Failed);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancel_job_reaches_the_worker_and_is_acknowledged() {
        let root = scratch("cancel");
        let workers = authority(&root, 2);
        workers
            .submit_local_job("worker-a", "job-cancel", 5_000)
            .unwrap();
        let V3Event::JobStatus(status) = workers
            .cancel_job(V3Action {
                resource_id: "job-cancel".into(),
                operation_id: "cancel-1".into(),
            })
            .unwrap()
        else {
            panic!("expected cancel status");
        };
        assert_eq!(status.state, V3OperationState::Cancelled);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn quota_exhaustion_refuses_new_jobs() {
        let root = scratch("quota");
        let workers = authority(&root, 1);
        workers
            .submit_local_job("worker-a", "job-1", 5_000)
            .unwrap();
        let error = workers
            .submit_local_job("worker-a", "job-2", 5_000)
            .unwrap_err();
        assert_eq!(error.code(), "resource_exhausted");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn worker_authority_is_denied_without_a_startup_adapter() {
        let authority = V3RuntimeAuthority::from_provider_routes(
            [],
            Vec::new(),
            Arc::new(RuntimeStore::open(Path::new(":memory:")).unwrap()),
            MemoryEffectRoute::new(PathBuf::from("/tmp"), "sqlite".to_owned()),
            None,
            None,
            None,
        )
        .unwrap();
        let requested = V3CapabilitySet::from_sorted(vec![V3Capability::ReadWorkers]).unwrap();
        let V3Event::Negotiated(negotiated) = authority
            .handle(V3Command::Negotiate(V3GrantRequest {
                supported_versions: vec![3],
                requested,
            }))
            .unwrap()
        else {
            panic!("expected negotiation");
        };
        assert!(negotiated.granted.as_slice().is_empty());
        assert_eq!(
            authority
                .handle(V3Command::ListWorkers(V3PageQuery::default()))
                .unwrap_err()
                .code(),
            "capability_denied"
        );
    }
}
