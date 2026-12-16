use crate::error::{ArtflowError, Result};
use crate::graph::{LoadedProject, ResolvedPipeline, check_not_lfs_pointer};
use crate::store::Store;
use crate::value::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedEntry {
  pub node: String,
  pub request_digest: String,
  pub attempt_id: String,
  pub artifact_sha256: String,
  pub original_file: String,
  pub provider: String,
  pub model: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub provider_request_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineLockfile {
  pub format: u32,
  pub pipeline_id: String,
  #[serde(default)]
  pub pins: BTreeMap<String, PinnedEntry>,
}

impl PipelineLockfile {
  pub fn empty(pipeline_id: &str) -> Self {
    Self {
      format: 1,
      pipeline_id: pipeline_id.to_string(),
      pins: BTreeMap::new(),
    }
  }
}

pub fn lockfile_path_for(pipeline: &ResolvedPipeline) -> PathBuf {
  pipeline
    .path
    .parent()
    .unwrap_or_else(|| Path::new("."))
    .join("artflow.lock")
}

pub fn load_lockfile(pipeline: &ResolvedPipeline) -> Result<PipelineLockfile> {
  let path = lockfile_path_for(pipeline);
  if !path.is_file() {
    return Ok(PipelineLockfile::empty(&pipeline.id));
  }
  let raw = fs::read_to_string(&path).map_err(|e| ArtflowError::io(&path, e))?;
  let lock: PipelineLockfile =
    serde_yaml_ng::from_str(&raw).map_err(|e| ArtflowError::YamlParse {
      path: path.clone(),
      message: e.to_string(),
    })?;
  if lock.format != 1 {
    return Err(ArtflowError::Verification(format!(
      "Unsupported lockfile format {} in {}",
      lock.format,
      path.display()
    )));
  }
  if lock.pipeline_id != pipeline.id {
    return Err(ArtflowError::Verification(format!(
      "Lockfile pipeline_id `{}` does not match `{}`",
      lock.pipeline_id, pipeline.id
    )));
  }
  Ok(lock)
}

pub fn save_lockfile(pipeline: &ResolvedPipeline, lock: &PipelineLockfile) -> Result<PathBuf> {
  let path = lockfile_path_for(pipeline);
  let yaml = serde_yaml_ng::to_string(lock)
    .map_err(|e| ArtflowError::Other(format!("Serialize lockfile: {e}")))?;
  Store::write_atomic(&path, yaml.as_bytes(), false)?;
  Ok(path)
}

/// Resolves and verifies the tracked original PNG bytes for a pinned entry.
pub fn read_verified_original(
  pipeline: &ResolvedPipeline,
  pin: &PinnedEntry,
) -> Result<Vec<u8>> {
  let pipe_dir = pipeline
    .path
    .parent()
    .unwrap_or_else(|| Path::new("."));
  let orig_path = pipe_dir.join(&pin.original_file);
  if !orig_path.is_file() {
    return Err(ArtflowError::Verification(format!(
      "Pinned original file missing: {}",
      orig_path.display()
    )));
  }
  let bytes = fs::read(&orig_path).map_err(|e| ArtflowError::io(&orig_path, e))?;
  check_not_lfs_pointer(&orig_path, &bytes)?;
  let actual = sha256_hex(&bytes);
  if actual != pin.artifact_sha256 {
    return Err(ArtflowError::Verification(format!(
      "Pinned original {} hash mismatch: expected {}, got {}",
      orig_path.display(),
      pin.artifact_sha256,
      actual
    )));
  }
  Ok(bytes)
}

/// Collects all artifact digests referenced by every lockfile in the project (for cache pruning).
pub fn all_pinned_digests(project: &LoadedProject) -> Result<std::collections::BTreeSet<String>> {
  let mut out = std::collections::BTreeSet::new();
  for pipeline in project.pipelines.values() {
    let lock = load_lockfile(pipeline)?;
    for pin in lock.pins.values() {
      out.insert(pin.artifact_sha256.clone());
    }
  }
  Ok(out)
}
