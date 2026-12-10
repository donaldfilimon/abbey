//! Served admin list entry points must return honest empty pages, never fabricate catalogs.
use super::*;

fn fixture() -> (std::path::PathBuf, RuntimeStore) {
    let root = std::env::temp_dir().join(format!("abbey-unavailable-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = RuntimeStore::open(&RuntimeStore::path_for_state_dir(&root)).unwrap();
    (root, store)
}

fn query() -> V4ConversationQuery {
    V4ConversationQuery {
        search: None,
        after: None,
        limit: 10,
        archived: false,
    }
}

#[test]
fn v4_served_admin_lists_return_empty_pages_instead_of_fabricating_catalogs() {
    let (root, store) = fixture();
    let tasks = store.v4_tasks(&query()).unwrap();
    assert!(tasks.tasks.is_empty());
    let automations = store.v4_automations(&query()).unwrap();
    assert!(automations.automations.is_empty());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
