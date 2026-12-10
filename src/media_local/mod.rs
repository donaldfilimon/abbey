//! Local neural-media provider interface.
//!
//! Providers refuse without a licensed artefact. macOS system speech stays a
//! separate path; cloud speech stays out of scope. No weights ship here.
//!
//! Stop gate: OB-16 Donald licences + artefacts before Partial (speech).

mod provider;

#[allow(unused_imports)] // OB-16 surface retained until licensed artefacts exist
pub(crate) use provider::{
    LocalMediaProvider, MediaArtifact, MediaError, MediaKind, MediaRequest, UnavailableMediaProvider,
};
