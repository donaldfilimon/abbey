//! Real-process proof for consent-gated training ledger authority.
//!
//! ManageTraining mutates the durable ledger only. Without a configured trainer
//! it refuses with a typed reason and never writes weights.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use abbey::app_core::{
    V3Capability, V3CapabilitySet, V3OperationState, V3ResourceQuery, V3TrainingStart,
};
use abbey::daemon::{BearerSecret, DaemonClient, DaemonConfig, V3DaemonSession};
use abbey::edition;

const ABBEY_BIN: &str = env!("CARGO_BIN_EXE_abbey");
const ABBEYD_BIN: &str = env!("CARGO_BIN_EXE_abbeyd");
const BEARER: &str = "abbey-daemon-training-bearer-00000001";

struct Harness {
    root: PathBuf,
    socket: PathBuf,
    child: Child,
}

impl Harness {
    fn start(consent: bool, trainer: Option<&str>) -> Self {
        let root = PathBuf::from("/tmp").join(format!(
            "abbey-daemon-training-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let consent_path = root.join("consent.txt");
        if consent {
            std::fs::write(&consent_path, "abbey-train-consent: v1\n").unwrap();
            std::fs::set_permissions(&consent_path, std::fs::Permissions::from_mode(0o600))
                .unwrap();
        }
        let trainer_json = match trainer {
            Some(value) => format!(r#""{value}""#),
            None => "null".to_owned(),
        };
        let consent_json = if consent {
            format!(r#""{}""#, consent_path.display())
        } else {
            "null".to_owned()
        };
        let config = root.join("training.json");
        std::fs::write(
            &config,
            format!(r#"{{"version":1,"consent_path":{consent_json},"trainer":{trainer_json}}}"#),
        )
        .unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();

        let socket = root.join("abbeyd.sock");
        let child = Command::new(ABBEYD_BIN)
            .current_dir(&root)
            .env(edition::ACTIVE.state_dir_env(), &root)
            .env(edition::ACTIVE.config_path_env(), root.join("config.toml"))
            .env(edition::ACTIVE.daemon_socket_env(), &socket)
            .env(edition::ACTIVE.daemon_bearer_env(), BEARER)
            .env(edition::ACTIVE.scoped_env("TRAINING_RUNTIME_CONFIG"), &config)
            .env_remove(edition::ACTIVE.scoped_env("MODEL_RUNTIME_CONFIG"))
            .env_remove(edition::ACTIVE.scoped_env("WORKER_RUNTIME_CONFIG"))
            .spawn()
            .expect("start real abbeyd");
        let mut harness = Self { root, socket, child };
        let deadline = Instant::now() + Duration::from_secs(3);
        while UnixStream::connect(&harness.socket).is_err() {
            assert!(
                Instant::now() < deadline,
                "abbeyd did not start accepting connections"
            );
            assert!(
                harness.child.try_wait().unwrap().is_none(),
                "abbeyd exited before creating its socket"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        harness
    }

    fn session(&self) -> V3DaemonSession {
        let requested = V3CapabilitySet::from_sorted(vec![
            V3Capability::ReadMemory,
            V3Capability::ReadTraining,
            V3Capability::ManageTraining,
        ])
        .unwrap();
        DaemonClient::new(DaemonConfig::local(
            self.socket.clone(),
            BearerSecret::parse(BEARER).unwrap(),
        ))
        .negotiate_v3(requested)
        .expect("negotiate training")
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn real_daemon_reports_training_dataset_status_from_train_candidates() {
    let harness = Harness::start(true, None);
    let output = Command::new(ABBEY_BIN)
        .args([
            "learn",
            "train",
            "fixture train candidate for daemon status",
        ])
        .current_dir(&harness.root)
        .env(edition::ACTIVE.state_dir_env(), &harness.root)
        .env(
            edition::ACTIVE.config_path_env(),
            harness.root.join("config.toml"),
        )
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "learn train failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let session = harness.session();
    let status = session
        .training_dataset_status(V3ResourceQuery {
            resource_id: "train-candidates".into(),
        })
        .unwrap();
    assert_eq!(status.id, "train-candidates");
    assert_eq!(status.state, V3OperationState::Available);
    assert!(status.label.contains("rows="));
}

#[test]
fn start_training_without_a_consent_digest_is_refused() {
    let harness = Harness::start(false, None);
    let session = harness.session();
    let status = session
        .start_training(V3TrainingStart {
            dataset_id: "train-candidates".into(),
            base_model_id: "gemma-e4b".into(),
            base_revision: "0123456789abcdef0123456789abcdef01234567".into(),
            operation_id: "op-no-consent".into(),
            seed: 1,
        })
        .unwrap();
    assert_eq!(status.state, V3OperationState::Denied);
}

#[test]
fn manage_training_contract_states_it_does_not_mutate_weights_without_a_trainer() {
    let harness = Harness::start(true, None);
    let session = harness.session();
    let status = session
        .start_training(V3TrainingStart {
            dataset_id: "train-candidates".into(),
            base_model_id: "gemma-e4b".into(),
            base_revision: "0123456789abcdef0123456789abcdef01234567".into(),
            operation_id: "op-no-trainer".into(),
            seed: 2,
        })
        .unwrap();
    assert_eq!(status.state, V3OperationState::Denied);
    assert!(!harness.root.join("adapter.bin").exists());
    assert!(!harness.root.join("weights.bin").exists());
}

#[test]
fn cancel_training_signals_the_running_operation() {
    let harness = Harness::start(true, Some("inert"));
    let session = harness.session();
    let started = session
        .start_training(V3TrainingStart {
            dataset_id: "train-candidates".into(),
            base_model_id: "gemma-e4b".into(),
            base_revision: "0123456789abcdef0123456789abcdef01234567".into(),
            operation_id: "op-cancel".into(),
            seed: 3,
        })
        .unwrap();
    assert_eq!(started.state, V3OperationState::Running);
    let cancelled = session
        .cancel_training(abbey::app_core::V3Action {
            resource_id: "op-cancel".into(),
            operation_id: "cancel-1".into(),
        })
        .unwrap();
    assert_eq!(cancelled.state, V3OperationState::Cancelled);
}
