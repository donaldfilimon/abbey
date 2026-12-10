# Model-store isolation — Branch A decision (2026-12-10)

Plan Task 8 Step 1 spike.

## Call sites

```text
rg -n 'StorageRoot::resolve' src
→ src/daemon/runtime_v3/model_inventory.rs (inventory only)
```

`model_lifecycle.rs` already takes an absolute `storage_root` from the startup
document and never calls `StorageRoot::resolve()`. No ABI-internal resolution
path is forced on Abbey without a parameter.

**Decision: Branch A (Abbey-only).** No sibling request.

## Fix landed

- `"MODELS_DIR"` added to `SCOPED_ENV_SUFFIXES`
- `Edition::model_storage_root()` defaults to `<state root>/models`
- Inventory uses `StorageRoot::at(edition_root)`
- Differing `ABI_MODELS_DIR` → `ModelStorageError::SharedOverrideRefused`
- Tests in `tests/edition_isolation.rs` + inventory scratch updated

Native host channels remain for the platforms milestone; this receipt only
covers `source` / `automated` Class A evidence candidates.
