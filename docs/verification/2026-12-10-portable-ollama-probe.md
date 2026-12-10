# portable-ollama-probe — repo-side Branch P (2026-12-10)

Supervisor remains `Unsupported` off Unix → Branch P.

## Shipped

- `src/agent/bounded_capture.rs`: `CaptureLimits`, `CaptureOutcome`, `bounded_capture_with_deadline`
- `src/agent/ollama_probe.rs`: Unix supervisor path + `ollama_lists_model_portable`
- Focused tests passed:
  - `agent::bounded_capture::tests::a_child_that_outlives_its_deadline_is_stopped_and_reported_timed_out`
  - `agent::backend::tests::portable_ollama_probe_checks_the_exact_requested_tag`
  - `agent::backend::tests::portable_ollama_probe_treats_a_timeout_as_indeterminate`

## Stop gate

Task 7 / OB-9 native Windows 11 ARM acceptance is **not** done. Requirement stays `in_progress`; do not mark `complete`.
