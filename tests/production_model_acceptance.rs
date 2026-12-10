//! Production model acceptance harness (inert until OB-12/13/14).
//!
//! Absent `ABBEY_PRODUCTION_MODEL_DIR` / `ABBEY_PRODUCTION_MODEL_HOST` the tests
//! stay ignored. Pointing the env var at abi-bigram-v1 artefacts must refuse
//! substitution rather than silently pass.
//!
//! Stop gate: do not claim production-model Current without Donald/sibling
//! evidence for OB-12, OB-13, and OB-14.

#![cfg(unix)]

use std::path::{Path, PathBuf};

const IGNORE_REASON: &str =
    "needs signed Gemma 4 12B artefacts on the named 24 GB host (OB-12/13/14, Donald/sibling)";
const REQUIRED_MODEL: &str = "google/gemma-4-12B-it-qat-w4a16-ct";

fn model_dir() -> Option<PathBuf> {
    std::env::var_os("ABBEY_PRODUCTION_MODEL_DIR").map(PathBuf::from)
}

fn required_host() -> Option<String> {
    std::env::var("ABBEY_PRODUCTION_MODEL_HOST").ok()
}

fn require_env() -> (PathBuf, String) {
    (
        model_dir().expect(IGNORE_REASON),
        required_host().expect(IGNORE_REASON),
    )
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
#[ignore = "needs signed Gemma 4 12B artefacts on the named 24 GB host (OB-12/13/14, Donald/sibling)"]
fn production_model_loads_and_answers_a_4k_context_64_token_smoke() {
    let (root, _host) = require_env();
    let report = read_json(&root.join("smoke_report.json"));
    assert_eq!(report["model_id"].as_str(), Some(REQUIRED_MODEL));
    assert!(report["context_tokens"].as_u64().unwrap_or(0) >= 4096);
    assert!(report["output_tokens"].as_u64().unwrap_or(0) >= 1);
    assert!(report["output_tokens"].as_u64().unwrap_or(0) <= 64);
    assert_eq!(report["succeeded"].as_bool(), Some(true));
}

#[test]
#[ignore = "needs signed Gemma 4 12B artefacts on the named 24 GB host (OB-12/13/14, Donald/sibling)"]
fn production_model_peak_rss_stays_within_20_gb() {
    let (root, _host) = require_env();
    let report = read_json(&root.join("rss_report.json"));
    let peak = report["peak_rss_bytes"].as_u64().unwrap_or(u64::MAX);
    assert!(
        peak <= 20 * 1024 * 1024 * 1024,
        "peak RSS {peak} exceeds 20 GiB"
    );
}

#[test]
#[ignore = "needs signed Gemma 4 12B artefacts on the named 24 GB host (OB-12/13/14, Donald/sibling)"]
fn production_model_tokenizer_matches_its_fixtures() {
    let (root, _host) = require_env();
    let report = read_json(&root.join("tokenizer_report.json"));
    assert_eq!(report["matched"].as_bool(), Some(true));
}

#[test]
#[ignore = "needs signed Gemma 4 12B artefacts on the named 24 GB host (OB-12/13/14, Donald/sibling)"]
fn production_model_emits_valid_structured_tool_calls() {
    let (root, _host) = require_env();
    let report = read_json(&root.join("structured_call_report.json"));
    assert_eq!(report["valid"].as_bool(), Some(true));
}

#[test]
#[ignore = "needs signed Gemma 4 12B artefacts on the named 24 GB host (OB-12/13/14, Donald/sibling)"]
fn cpu_and_metal_outputs_agree_within_the_documented_tolerance() {
    let (root, _host) = require_env();
    let report = read_json(&root.join("oracle_report.json"));
    assert_eq!(report["within_tolerance"].as_bool(), Some(true));
}

#[test]
#[ignore = "needs signed Gemma 4 12B artefacts on the named 24 GB host (OB-12/13/14, Donald/sibling)"]
fn a_wrong_revision_is_refused_without_substitution() {
    let (root, _host) = require_env();
    let report = read_json(&root.join("revision_refusal_report.json"));
    assert_eq!(report["model_id"].as_str(), Some(REQUIRED_MODEL));
    assert_eq!(report["substituted"].as_bool(), Some(false));
    assert_eq!(report["refused"].as_bool(), Some(true));
}
