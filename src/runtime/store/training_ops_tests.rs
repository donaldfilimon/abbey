use super::*;
use std::path::Path;

fn start(operation_id: &str, dataset_id: &str) -> V3TrainingStart {
    V3TrainingStart {
        dataset_id: dataset_id.to_owned(),
        base_model_id: "gemma-e4b".to_owned(),
        base_revision: "0123456789abcdef0123456789abcdef01234567".to_owned(),
        operation_id: operation_id.to_owned(),
        seed: 7,
    }
}

#[test]
fn training_seed_round_trips_full_u64_range() {
    let store = RuntimeStore::open(Path::new(":memory:")).unwrap();
    let mut start = start("train-seed-max", "candidates-v1");
    start.seed = u64::MAX;
    let created = store.create_training_operation(&start, 1).unwrap();
    assert_eq!(created.seed, u64::MAX);
    assert_eq!(
        store.training_operation("train-seed-max").unwrap().seed,
        u64::MAX
    );
}

#[test]
fn training_operations_are_single_use_and_monotonic() {
    let store = RuntimeStore::open(Path::new(":memory:")).unwrap();
    let created = store
        .create_training_operation(&start("train-1", "candidates-v1"), 1)
        .unwrap();
    assert_eq!(created.state, TrainingState::Prepared);
    assert!(matches!(
        store.create_training_operation(&start("train-1", "candidates-v1"), 2),
        Err(StoreError::TrainingOperationConflict)
    ));
    store
        .transition_training_operation("train-1", TrainingState::Running, 3)
        .unwrap();
    assert!(matches!(
        store.transition_training_operation("train-1", TrainingState::Prepared, 4),
        Err(StoreError::TrainingOperationConflict)
    ));
    store
        .transition_training_operation("train-1", TrainingState::Evaluated, 5)
        .unwrap();
    store
        .transition_training_operation("train-1", TrainingState::Promoted, 6)
        .unwrap();
    assert!(matches!(
        store.transition_training_operation("train-1", TrainingState::Cancelled, 7),
        Err(StoreError::TrainingOperationConflict)
    ));
}

#[test]
fn restart_marks_running_training_interrupted_not_retried() {
    let store = RuntimeStore::open(Path::new(":memory:")).unwrap();
    store
        .create_training_operation(&start("train-run", "candidates-v1"), 1)
        .unwrap();
    store
        .transition_training_operation("train-run", TrainingState::Running, 2)
        .unwrap();
    assert_eq!(store.recover_training_operations(3).unwrap(), 1);
    let recovered = store.training_operation("train-run").unwrap();
    assert_eq!(recovered.state, TrainingState::Interrupted);
    assert_eq!(store.recover_training_operations(4).unwrap(), 0);
    assert!(matches!(
        store.transition_training_operation("train-run", TrainingState::Running, 5),
        Err(StoreError::TrainingOperationConflict)
    ));
}

#[test]
fn training_records_never_expose_raw_memory_ids() {
    let store = RuntimeStore::open(Path::new(":memory:")).unwrap();
    let raw_memory_id = "11111111-1111-4111-8111-111111111111";
    let created = store
        .create_training_operation(&start("train-opaque", raw_memory_id), 1)
        .unwrap();
    assert_ne!(created.dataset_ref, raw_memory_id);
    assert!(created.dataset_ref.starts_with("trn-"));
    assert!(!created.dataset_ref.contains(raw_memory_id));
    assert_eq!(
        created.dataset_ref,
        opaque_dataset_ref(raw_memory_id),
        "dataset refs stay domain-separated and stable"
    );
}
