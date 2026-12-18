//! Whisper compatibility module for non-`whisper-local` builds (Windows).
//!
//! When `whisper-local` is off, `whisper-rs` is not linked, so the real
//! `whisper` module is unavailable. This module provides the same public
//! API surface (model-filename helpers and a stub `WhisperTranscriber`)
//! so that code which references `crate::transcribe::whisper::…` still
//! compiles. The stub transcriber returns an error on every call, since
//! in-process whisper.cpp is not available in this build.

use super::{RuntimeMetadata, TimedSegment, Transcriber};
use crate::config::WhisperConfig;
use crate::error::TranscribeError;
use std::path::PathBuf;

/// Stub whisper transcriber for builds without `whisper-local`.
///
/// Every method returns an error because the in-process whisper.cpp
/// backend (whisper-rs) is not linked in this configuration.
pub struct WhisperTranscriber;

impl WhisperTranscriber {
    pub fn new(_config: &WhisperConfig) -> Result<Self, TranscribeError> {
        Err(TranscribeError::InitFailed(
            "whisper-local feature is not enabled in this build; use the CLI subprocess mode"
                .to_string(),
        ))
    }
}

impl Transcriber for WhisperTranscriber {
    fn transcribe(&self, _samples: &[f32]) -> Result<String, TranscribeError> {
        Err(TranscribeError::InitFailed(
            "whisper-local feature is not enabled in this build".to_string(),
        ))
    }

    fn transcribe_timed(
        &self,
        _samples: &[f32],
    ) -> Result<Vec<TimedSegment>, TranscribeError> {
        Err(TranscribeError::InitFailed(
            "whisper-local feature is not enabled in this build".to_string(),
        ))
    }

    fn prepare(&self) {}

    fn set_vocabulary(&self, _terms: &[String]) {}

    fn last_detected_language(&self) -> Option<String> {
        None
    }

    fn runtime_metadata(&self) -> RuntimeMetadata {
        RuntimeMetadata::default()
    }
}

/// Get the filename for a model.
pub fn get_model_filename(model: &str) -> String {
    match model {
        "tiny" => "ggml-tiny.bin",
        "tiny.en" => "ggml-tiny.en.bin",
        "base" => "ggml-base.bin",
        "base.en" => "ggml-base.en.bin",
        "small" => "ggml-small.bin",
        "small.en" => "ggml-small.en.bin",
        "medium" => "ggml-medium.bin",
        "medium.en" => "ggml-medium.en.bin",
        "large" | "large-v1" => "ggml-large-v1.bin",
        "large-v2" => "ggml-large-v2.bin",
        "large-v3" => "ggml-large-v3.bin",
        "large-v3-turbo" => "ggml-large-v3-turbo.bin",
        other => other,
    }
    .to_string()
}

/// Check if a model name is valid (Whisper models).
pub(crate) fn model_filename(model: &str) -> Option<&str> {
    Some(match model {
        "tiny" => "ggml-tiny.bin",
        "tiny.en" => "ggml-tiny.en.bin",
        "base" => "ggml-base.bin",
        "base.en" => "ggml-base.en.bin",
        "small" => "ggml-small.bin",
        "small.en" => "ggml-small.en.bin",
        "medium" => "ggml-medium.bin",
        "medium.en" => "ggml-medium.en.bin",
        "large" | "large-v1" => "ggml-large-v1.bin",
        "large-v2" => "ggml-large-v2.bin",
        "large-v3" => "ggml-large-v3.bin",
        "large-v3-turbo" => "ggml-large-v3-turbo.bin",
        other if other.ends_with(".bin") => other,
        _ => return None,
    })
}

/// Resolve local overrides with the same aliases and search paths as inference.
pub(crate) fn resolve_model_path_in(
    models_dir: &std::path::Path,
    model: &str,
) -> Result<PathBuf, TranscribeError> {
    let path = PathBuf::from(model);
    if path.is_absolute() && path.exists() {
        return Ok(path);
    }

    let model_filename = model_filename(model).ok_or_else(|| {
        TranscribeError::ModelNotFound(format!(
            "Unknown model: '{}'. Valid models: tiny, base, small, medium, large-v3, large-v3-turbo",
            model
        ))
    })?;

    let model_path = models_dir.join(model_filename);
    if model_path.exists() {
        return Ok(model_path);
    }

    let cwd_path = PathBuf::from(model_filename);
    if cwd_path.exists() {
        return Ok(cwd_path);
    }

    let local_models_path = PathBuf::from("models").join(model_filename);
    if local_models_path.exists() {
        return Ok(local_models_path);
    }

    Err(TranscribeError::ModelNotFound(format!(
        "Model '{}' not found. Looked in:\n  - {}\n  - {}\n  - {}\n\nDownload with: voxtype setup --download --model {}",
        model,
        model_path.display(),
        cwd_path.display(),
        local_models_path.display(),
        model
    )))
}
