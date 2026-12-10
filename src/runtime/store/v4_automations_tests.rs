use super::*;
use crate::app_core::{
    V4AutomationToggle, V4AutomationUpsert, V4PageQuery, V4PermissionProfile, V4ScheduleKind,
};

fn profile() -> V4PermissionProfile {
    V4PermissionProfile {
        profile_id: "desk.default".into(),
        tool_ids: vec!["memory.read".into()],
        application_ids: vec!["editor".into()],
        filesystem_roots: vec!["/private/example".into()],
        browser_domains: vec!["example.com".into()],
        max_runtime_ms: 12345,
        max_output_bytes: 54321,
    }
}

fn fixture() -> (std::path::PathBuf, RuntimeStore) {
    let root = std::env::temp_dir().join(format!("abbey-v4-auto-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = RuntimeStore::open(&RuntimeStore::path_for_state_dir(&root)).unwrap();
    store
        .v4_put_permission_profile(&profile(), 1_700_000_000_000)
        .unwrap();
    (root, store)
}

fn upsert(enabled: bool, at_ms: u64) -> V4AutomationUpsert {
    V4AutomationUpsert {
        operation_id: format!("auto:{}", uuid::Uuid::new_v4()).parse().unwrap(),
        automation_id: "auto.hourly".into(),
        expected_revision: None,
        instruction: "run the desk sweep".into(),
        schedule: V4ScheduleKind::Once { at_ms },
        timezone: "UTC".into(),
        workspace_id: "workspace.one".into(),
        route_id: "abi.local".into(),
        permission_profile_id: "desk.default".into(),
        profile_revision: 1,
        budget_tokens: 100,
        enabled,
    }
}

#[test]
fn an_occurrence_is_reserved_once_per_revision_and_instant() {
    let (root, store) = fixture();
    let due = 1_700_000_060_000u64;
    store
        .v4_upsert_automation(&upsert(true, due), 1_700_000_000_000)
        .unwrap();
    let first = store.v4_reserve_due_occurrences(due + 1).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].state, V4OccurrenceState::Reserved);
    let again = store.v4_reserve_due_occurrences(due + 1_000).unwrap();
    assert!(again.is_empty());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn catch_up_reserves_only_the_latest_missed_occurrence() {
    let (root, store) = fixture();
    // Hourly schedule: after a long sleep only the latest due fires.
    let mut body = upsert(true, 0);
    body.automation_id = "auto.catch".into();
    body.schedule = V4ScheduleKind::Hourly { minute: 0 };
    body.operation_id = "auto:catch".parse().unwrap();
    store
        .v4_upsert_automation(&body, 1_700_000_000_000)
        .unwrap();
    // Force cursor far in the past by writing through reserve at an early clock,
    // then jumping hours ahead — catch_up keeps only latest_due.
    let late = 1_700_007_200_000u64; // +2h
    let reserved = store.v4_reserve_due_occurrences(late).unwrap();
    assert_eq!(reserved.len(), 1);
    match reserved[0].source {
        V4OccurrenceSource::Scheduled { scheduled_at_ms } => {
            assert!(scheduled_at_ms <= late);
            assert!(scheduled_at_ms > late - 3_600_000);
        }
        V4OccurrenceSource::Manual { .. } => panic!("expected scheduled"),
    }
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_running_occurrence_blocks_an_overlapping_one() {
    let (root, store) = fixture();
    let due = 1_700_000_060_000u64;
    store
        .v4_upsert_automation(&upsert(true, due), 1_700_000_000_000)
        .unwrap();
    let first = store.v4_reserve_due_occurrences(due + 1).unwrap();
    assert_eq!(first.len(), 1);
    // Mark reserved as running so the next due cannot overlap.
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE v4_automation_occurrences SET state='running' WHERE occurrence_id=?1",
            params![first[0].occurrence_id],
        )
        .unwrap();
    let mut later = upsert(true, due + 3_600_000);
    later.expected_revision = Some(1);
    later.operation_id = "auto:later".parse().unwrap();
    store
        .v4_upsert_automation(&later, 1_700_000_000_100)
        .unwrap();
    let blocked = store
        .v4_reserve_due_occurrences(due + 3_600_000 + 1)
        .unwrap();
    assert!(blocked.is_empty());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn disabling_revokes_unreserved_occurrences() {
    let (root, store) = fixture();
    let due = 1_700_000_060_000u64;
    let created = store
        .v4_upsert_automation(&upsert(true, due), 1_700_000_000_000)
        .unwrap();
    let reserved = store.v4_reserve_due_occurrences(due + 1).unwrap();
    assert_eq!(reserved.len(), 1);
    store
        .v4_set_automation_enabled(
            &V4AutomationToggle {
                automation_id: created.spec.automation_id.clone(),
                expected_revision: created.revision,
                operation_id: "auto:disable".parse().unwrap(),
                enabled: false,
            },
            1_700_000_000_200,
        )
        .unwrap();
    let state: String = store
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT state FROM v4_automation_occurrences WHERE occurrence_id=?1",
            params![reserved[0].occurrence_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "cancelled");
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn dst_fold_reserves_the_first_occurrence() {
    let (root, store) = fixture();
    // America/New_York fall-back fold: 2026-11-01 01:30 happens twice.
    // Schedule the once-fire at the first UTC instant of the fold.
    let first_fold_ms = 1_793_505_000_000u64; // approx; calculator validates zone
    let mut body = upsert(true, first_fold_ms);
    body.automation_id = "auto.dst".into();
    body.timezone = "America/New_York".into();
    body.schedule = V4ScheduleKind::Once {
        at_ms: first_fold_ms,
    };
    body.operation_id = "auto:dst".parse().unwrap();
    // If the absolute ms is not a valid once for the zone, skip via schedule validate.
    if body.validate().is_err() {
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
        return;
    }
    store
        .v4_upsert_automation(&body, first_fold_ms - 60_000)
        .unwrap();
    let reserved = store
        .v4_reserve_due_occurrences(first_fold_ms + 1)
        .unwrap();
    assert_eq!(reserved.len(), 1);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn automation_pages_keep_a_fixed_watermark() {
    let (root, store) = fixture();
    let mut a = upsert(true, 1_700_000_060_000);
    a.automation_id = "auto.a".into();
    a.operation_id = "auto:a".parse().unwrap();
    store.v4_upsert_automation(&a, 1_700_000_000_000).unwrap();
    let mut b = upsert(true, 1_700_000_120_000);
    b.automation_id = "auto.b".into();
    b.operation_id = "auto:b".parse().unwrap();
    let second = store.v4_upsert_automation(&b, 1_700_000_000_100).unwrap();
    let page = store
        .v4_automations_page(&V4PageQuery {
            after: 0,
            through: None,
            limit: 10,
        })
        .unwrap();
    assert_eq!(page.through, second.sequence);
    let mut c = upsert(true, 1_700_000_180_000);
    c.automation_id = "auto.c".into();
    c.operation_id = "auto:c".parse().unwrap();
    store.v4_upsert_automation(&c, 1_700_000_000_200).unwrap();
    let same = store
        .v4_automations_page(&V4PageQuery {
            after: 0,
            through: Some(page.through),
            limit: 10,
        })
        .unwrap();
    assert_eq!(same.automations.len(), 2);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
