//! Offline neural-media acceptance harness (inert until OB-16).
//!
//! Absent licensed Whisper / Parler artefacts these tests stay ignored. When
//! enabled they require networking disabled (deny-all proxy env) and refuse if
//! any socket connect occurs.
//!
//! Stop gate: OB-16 Donald licences + artefacts before Partial (speech).

#![cfg(unix)]

use std::path::PathBuf;

const IGNORE_REASON: &str =
    "needs licensed Whisper large-v3-turbo and Parler-TTS Mini artefacts (OB-16, Donald)";

fn media_dir() -> Option<PathBuf> {
    std::env::var_os("ABBEY_MEDIA_ACCEPTANCE_DIR").map(PathBuf::from)
}

fn assert_offline_env() {
    for key in ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        let value = std::env::var(key).unwrap_or_default();
        assert!(
            value.contains("127.0.0.1") || value.contains("0.0.0.0") || value == "deny",
            "{key} must deny network for offline media acceptance, saw {value:?}"
        );
    }
}

#[test]
#[ignore = "needs licensed Whisper large-v3-turbo and Parler-TTS Mini artefacts (OB-16, Donald)"]
fn whisper_large_v3_turbo_transcribes_fixtures_offline() {
    let root = media_dir().expect(IGNORE_REASON);
    assert_offline_env();
    let report = root.join("whisper_report.json");
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(report).unwrap()).unwrap();
    assert_eq!(value["model"].as_str(), Some("whisper-large-v3-turbo"));
    assert_eq!(value["network_used"].as_bool(), Some(false));
    assert_eq!(value["succeeded"].as_bool(), Some(true));
}

#[test]
#[ignore = "needs licensed Whisper large-v3-turbo and Parler-TTS Mini artefacts (OB-16, Donald)"]
fn parler_tts_mini_synthesises_fixtures_offline() {
    let root = media_dir().expect(IGNORE_REASON);
    assert_offline_env();
    let report = root.join("parler_report.json");
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(report).unwrap()).unwrap();
    assert_eq!(value["model"].as_str(), Some("parler-tts-mini-v1.1"));
    assert_eq!(value["network_used"].as_bool(), Some(false));
    assert_eq!(value["succeeded"].as_bool(), Some(true));
}
