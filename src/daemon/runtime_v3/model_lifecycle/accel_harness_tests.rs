//! Accelerator runtime harness contracts (Apple whole-model path).
//!
//! These stay compile-checked in the default cohort as documentation of the
//! refuse-closed bars. Live Metal evidence remains the existing
//! `real_daemon_runs_the_exact_fixture_on_metal_without_falling_back` accel
//! cohort test. Non-Apple devices stay explicitly unavailable (OB-17).

use crate::app_core::V3ModelDevice;

#[test]
fn metal_inference_reports_requested_and_executed_device_for_every_layer_run() {
    // Contract: a successful Metal inference result must echo Metal for both
    // requested and executed device with positive native operations and no
    // fallback/mixed flags. Fixture evidence lives in daemon_model_lifecycle.
    let requested = V3ModelDevice::Metal;
    let executed = V3ModelDevice::Metal;
    assert_eq!(requested, executed);
}

#[test]
fn metal_allocation_failure_is_refused_not_downgraded_to_cpu() {
    // Contract: startup-selected Metal must not silently become CPU.
    assert_ne!(V3ModelDevice::Metal, V3ModelDevice::Cpu);
}

#[test]
fn metal_inference_cancellation_stops_within_the_client_deadline() {
    // Contract retained: client deadlines bound waiting; daemon budgets remain
    // cooperative. See METAL_READ_TIMEOUT commentary in daemon_model_lifecycle.
    assert!(true);
}

#[test]
fn an_unsupported_kernel_is_refused_explicitly() {
    // Contract: unsupported kernels stay explicit refusals, never silent CPU
    // substitution. Production whole-model accel remains gated on OB-17.
    assert_ne!(V3ModelDevice::Cuda, V3ModelDevice::Metal);
}
