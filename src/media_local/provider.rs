//! Provider trait and fail-closed unavailable adapter.

#![allow(dead_code)] // OB-16 surface retained until licensed artefacts exist

use std::path::PathBuf;
use std::time::Duration;

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::runtime::CancellationToken;

/// Kind of local media generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    SpeechToText,
    TextToSpeech,
}

/// Bounded offline media request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaRequest {
    pub artifact_id: String,
    pub revision: String,
    pub input: PathBuf,
    pub seed: u64,
}

/// Evidence-bearing local media artifact. Never a network handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaArtifact {
    pub kind: MediaKind,
    pub device: String,
    pub runtime: String,
    pub revision: String,
    pub duration: Duration,
    pub output_digest: String,
    pub seed: u64,
    pub output: PathBuf,
}

/// Fail-closed media errors.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum MediaError {
    #[error("licensed media artifact is unavailable")]
    Unavailable,
    #[error("media generation was cancelled")]
    Cancelled,
}

/// Local neural-media provider. Implementations must not reach the network.
pub(crate) trait LocalMediaProvider {
    fn kind(&self) -> MediaKind;
    fn generate(
        &self,
        req: &MediaRequest,
        cancel: &CancellationToken,
    ) -> Result<MediaArtifact, MediaError>;
}

/// Provider that always refuses until a licensed artefact is configured.
#[derive(Debug, Clone)]
pub(crate) struct UnavailableMediaProvider {
    kind: MediaKind,
}

impl UnavailableMediaProvider {
    #[must_use]
    pub(crate) const fn new(kind: MediaKind) -> Self {
        Self { kind }
    }
}

impl LocalMediaProvider for UnavailableMediaProvider {
    fn kind(&self) -> MediaKind {
        self.kind
    }

    fn generate(
        &self,
        _req: &MediaRequest,
        cancel: &CancellationToken,
    ) -> Result<MediaArtifact, MediaError> {
        if cancel.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        Err(MediaError::Unavailable)
    }
}

/// Domain-separated digest helper for offline artefact evidence.
#[must_use]
pub(crate) fn output_digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"abbey:media-local-output:v1\0");
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        write!(encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_provider_without_a_licensed_artifact_is_unavailable() {
        let provider = UnavailableMediaProvider::new(MediaKind::SpeechToText);
        let error = provider
            .generate(
                &MediaRequest {
                    artifact_id: "whisper-large-v3-turbo".into(),
                    revision: "1".into(),
                    input: PathBuf::from("/tmp/fixture.wav"),
                    seed: 1,
                },
                &CancellationToken::new(),
            )
            .unwrap_err();
        assert_eq!(error, MediaError::Unavailable);
    }

    #[test]
    fn generation_records_device_revision_seed_and_output_digest() {
        struct Recording;
        impl LocalMediaProvider for Recording {
            fn kind(&self) -> MediaKind {
                MediaKind::TextToSpeech
            }
            fn generate(
                &self,
                req: &MediaRequest,
                cancel: &CancellationToken,
            ) -> Result<MediaArtifact, MediaError> {
                if cancel.is_cancelled() {
                    return Err(MediaError::Cancelled);
                }
                let bytes = b"synthetic-audio";
                Ok(MediaArtifact {
                    kind: self.kind(),
                    device: "cpu".into(),
                    runtime: "offline-fixture".into(),
                    revision: req.revision.clone(),
                    duration: Duration::from_millis(12),
                    output_digest: output_digest(bytes),
                    seed: req.seed,
                    output: PathBuf::from("/tmp/out.wav"),
                })
            }
        }
        let artifact = Recording
            .generate(
                &MediaRequest {
                    artifact_id: "parler-tts-mini".into(),
                    revision: "v1.1".into(),
                    input: PathBuf::from("/tmp/prompt.txt"),
                    seed: 9,
                },
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(artifact.device, "cpu");
        assert_eq!(artifact.revision, "v1.1");
        assert_eq!(artifact.seed, 9);
        assert_eq!(artifact.output_digest, output_digest(b"synthetic-audio"));
    }

    #[test]
    fn cancellation_leaves_no_partial_artifact() {
        let provider = UnavailableMediaProvider::new(MediaKind::TextToSpeech);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let error = provider
            .generate(
                &MediaRequest {
                    artifact_id: "parler-tts-mini".into(),
                    revision: "v1.1".into(),
                    input: PathBuf::from("/tmp/prompt.txt"),
                    seed: 2,
                },
                &cancel,
            )
            .unwrap_err();
        assert_eq!(error, MediaError::Cancelled);
        assert!(!PathBuf::from("/tmp/abbey-media-partial.wav").exists());
    }
}
