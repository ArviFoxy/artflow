use crate::error::{ArtflowError, Result};
use crate::graph::{Diagnostic, ResolvedPipeline};
use crate::provider::{
  CostEstimate, ProviderUsage, estimate_cost_from_usage, estimate_preflight_cost, google, openai,
};
use crate::value::{
  AssetData, ColorSpace, ImageData, StoredValueMeta, Value, canonical_json_bytes, sha256_hex,
};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
  Cached,
  Succeeded,
  PinnedReplay,
  Prepared,
  Blocked,
  Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeRunRecord {
  pub node_id: String,
  pub uses: String,
  pub status: NodeStatus,
  pub work_key: String,
  pub request_digest: Option<String>,
  pub change_reasons: Vec<String>,
  pub elapsed_ms: u64,
  pub outputs: BTreeMap<String, StoredValueMeta>,
  /// Primary preview PNG SHA-256 for displaying inline on the node canvas.
  pub preview_png_sha256: Option<String>,
  pub metrics: BTreeMap<String, serde_json::Value>,
  pub diagnostics: Vec<Diagnostic>,
  pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirtyFileDiff {
  pub path: String,
  pub status: String,
  pub diff_excerpt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitProvenance {
  pub worktree: String,
  pub branch: String,
  pub commit: String,
  pub dirty: bool,
  pub node_code_changed: bool,
  pub dirty_files: Vec<DirtyFileDiff>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
  pub run_id: String,
  pub project_id: String,
  pub pipeline_id: String,
  pub target: String,
  pub started_at: DateTime<Utc>,
  pub finished_at: DateTime<Utc>,
  pub status: String,
  pub provenance: GitProvenance,
  pub graph: ResolvedPipeline,
  pub nodes: BTreeMap<String, NodeRunRecord>,
  pub target_output: Option<StoredValueMeta>,
  pub materialized_outputs: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedWorkEntry {
  pub work_key: String,
  pub uses: String,
  pub created_at: DateTime<Utc>,
  pub outputs: BTreeMap<String, StoredValueMeta>,
  pub preview_png_sha256: Option<String>,
  pub metrics: BTreeMap<String, serde_json::Value>,
  pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrepRecord {
  pub prep_id: String,
  pub confirm_code: String,
  pub project_id: String,
  pub pipeline_id: String,
  pub target: String,
  pub node_id: String,
  pub created_at: DateTime<Utc>,
  pub worktree: String,
  pub branch: String,
  pub commit: String,
  pub dirty: bool,
  pub provider: String,
  pub endpoint: String,
  pub model: String,
  pub request_digest: String,
  pub prompt_sha256: String,
  pub prompt_preview: String,
  pub input_image_sha256s: Vec<String>,
  pub params: BTreeMap<String, serde_json::Value>,
  pub matching_attempts: Vec<String>,
  pub price_note: String,
  #[serde(default)]
  pub estimated_cost: Option<CostEstimate>,
  pub run_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptOutcome {
  Dispatched,
  Succeeded,
  Rejected,
  Failed,
  Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttemptRecord {
  pub attempt_id: String,
  pub prep_id: String,
  #[serde(default)]
  pub preparation_run_id: Option<String>,
  pub project_id: String,
  pub pipeline_id: String,
  pub target: String,
  pub node_id: String,
  pub run_id: String,
  pub dispatched_at: DateTime<Utc>,
  pub finalized_at: Option<DateTime<Utc>>,
  pub outcome: AttemptOutcome,
  pub provider: String,
  pub endpoint: String,
  pub model: String,
  pub request_digest: String,
  pub prompt_sha256: String,
  pub input_image_sha256s: Vec<String>,
  pub params: BTreeMap<String, serde_json::Value>,
  pub provenance: GitProvenance,
  pub output_png_sha256: Option<String>,
  pub raw_response_blob_sha256: Option<String>,
  pub provider_request_id: Option<String>,
  pub returned_model: Option<String>,
  #[serde(default)]
  pub usage: Option<ProviderUsage>,
  #[serde(default)]
  pub cost_estimate: Option<CostEstimate>,
  #[serde(default)]
  pub preflight_cost_estimate: Option<CostEstimate>,
  pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreEvent {
  pub seq: u64,
  pub timestamp: DateTime<Utc>,
  pub kind: String,
  pub pipeline_id: String,
  pub run_id: Option<String>,
  pub node_id: Option<String>,
  pub payload: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct Store {
  root: PathBuf,
}

impl Store {
  pub fn open(project_id: &str) -> Result<Self> {
    let base = if let Ok(custom) = std::env::var("ARTFLOW_DATA_DIR") {
      PathBuf::from(custom)
    } else if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
      PathBuf::from(local_app_data).join("artflow")
    } else if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
      PathBuf::from(xdg).join("artflow")
    } else if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
      PathBuf::from(home).join(".local").join("share").join("artflow")
    } else {
      std::env::temp_dir().join("artflow")
    };
    Self::open_at(base.join(project_id))
  }

  pub fn open_at(root: PathBuf) -> Result<Self> {
    for sub in [
      "blobs/sha256",
      "work",
      "runs",
      "attempts",
      "preps",
      "preps/consumed",
    ] {
      let dir = root.join(sub);
      fs::create_dir_all(&dir).map_err(|e| ArtflowError::io(&dir, e))?;
    }
    Ok(Self { root })
  }

  pub fn root(&self) -> &Path {
    &self.root
  }

  /// Windows-safe atomic file write (write temp in same dir -> sync -> rename).
  /// When `immutable` is true, an existing destination is treated as success.
  pub fn write_atomic(dest: &Path, bytes: &[u8], immutable: bool) -> Result<()> {
    if immutable && dest.exists() {
      return Ok(());
    }
    let parent = dest
      .parent()
      .ok_or_else(|| ArtflowError::Other("Atomic write target has no parent".into()))?;
    fs::create_dir_all(parent).map_err(|e| ArtflowError::io(parent, e))?;

    let tmp_name = format!(
      ".{}.tmp.{}.{}",
      dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file"),
      std::process::id(),
      Uuid::new_v4().simple()
    );
    let tmp_path = parent.join(tmp_name);
    {
      let mut f = fs::File::create(&tmp_path).map_err(|e| ArtflowError::io(&tmp_path, e))?;
      f.write_all(bytes)
        .map_err(|e| ArtflowError::io(&tmp_path, e))?;
      f.sync_all().map_err(|e| ArtflowError::io(&tmp_path, e))?;
    }

    match fs::rename(&tmp_path, dest) {
      Ok(()) => Ok(()),
      Err(err) => {
        if immutable && dest.exists() {
          let _ = fs::remove_file(&tmp_path);
          return Ok(());
        }
        // On Windows, replacing an existing file can require removing destination first.
        if !immutable && dest.exists() {
          let _ = fs::remove_file(dest);
          if fs::rename(&tmp_path, dest).is_ok() {
            return Ok(());
          }
        }
        let _ = fs::remove_file(&tmp_path);
        Err(ArtflowError::io(dest, err))
      }
    }
  }

  pub fn blob_path(&self, digest: &str) -> PathBuf {
    let prefix = if digest.len() >= 2 { &digest[..2] } else { "00" };
    self.root.join("blobs").join("sha256").join(prefix).join(digest)
  }

  pub fn put_blob(&self, bytes: &[u8]) -> Result<String> {
    let digest = sha256_hex(bytes);
    let path = self.blob_path(&digest);
    Self::write_atomic(&path, bytes, true)?;
    Ok(digest)
  }

  pub fn get_blob(&self, digest: &str) -> Result<Vec<u8>> {
    let path = self.blob_path(digest);
    let bytes = fs::read(&path).map_err(|e| ArtflowError::io(&path, e))?;
    let actual = sha256_hex(&bytes);
    if actual != digest {
      return Err(ArtflowError::Verification(format!(
        "Corrupt CAS blob {digest}: actual sha256 is {actual}"
      )));
    }
    Ok(bytes)
  }

  pub fn store_value(&self, value: &Value) -> Result<StoredValueMeta> {
    match value {
      Value::Scalar(v) => Ok(StoredValueMeta::Scalar { value: *v }),
      Value::Text(s) => {
        let bytes = s.as_bytes();
        let digest = self.put_blob(bytes)?;
        Ok(StoredValueMeta::Text {
          blob_sha256: digest,
          bytes: bytes.len(),
        })
      }
      Value::Params(json) => {
        // Canonical JSON bytes keep content addresses deterministic across runs.
        let _ = canonical_json_bytes(json)?;
        let json_bytes = serde_json::to_vec(json)
          .map_err(|e| ArtflowError::Other(format!("Serialize params json: {e}")))?;
        let json_sha256 = self.put_blob(&json_bytes)?;
        Ok(StoredValueMeta::Params { json_sha256 })
      }
      Value::Asset(asset) => {
        let digest = self.put_blob(&asset.bytes)?;
        Ok(StoredValueMeta::Asset {
          blob_sha256: digest,
          bytes: asset.bytes.len(),
          media_type: asset.media_type.clone(),
          extension: asset.extension.clone(),
          metadata: asset.metadata.clone(),
        })
      }
      Value::Image(img) => {
        let png_bytes = img.encode_png()?;
        let digest = self.put_blob(&png_bytes)?;
        Ok(StoredValueMeta::Image {
          png_sha256: digest,
          width: img.width,
          height: img.height,
          color_space: img.color_space,
          alpha: img.alpha,
        })
      }
      Value::List(items) => {
        let mut stored = Vec::with_capacity(items.len());
        for item in items {
          stored.push(self.store_value(item)?);
        }
        Ok(StoredValueMeta::List { items: stored })
      }
      Value::Struct {
        type_name,
        json,
        payload,
      } => {
        let json_bytes = serde_json::to_vec(json)
          .map_err(|e| ArtflowError::Other(format!("Serialize struct json: {e}")))?;
        let json_sha256 = self.put_blob(&json_bytes)?;
        let payload_sha256 = if payload.is_empty() {
          None
        } else {
          Some(self.put_blob(payload)?)
        };
        Ok(StoredValueMeta::Struct {
          type_name: type_name.clone(),
          json_sha256,
          payload_sha256,
        })
      }
    }
  }

  pub fn load_value(&self, meta: &StoredValueMeta) -> Result<Value> {
    match meta {
      StoredValueMeta::Scalar { value } => Ok(Value::Scalar(*value)),
      StoredValueMeta::Text { blob_sha256, .. } => {
        let bytes = self.get_blob(blob_sha256)?;
        let s = String::from_utf8(bytes)
          .map_err(|e| ArtflowError::Other(format!("Invalid UTF-8 in text blob: {e}")))?;
        Ok(Value::Text(s))
      }
      StoredValueMeta::Params { json_sha256 } => {
        let json_bytes = self.get_blob(json_sha256)?;
        let json: serde_json::Value = serde_json::from_slice(&json_bytes)
          .map_err(|e| ArtflowError::Other(format!("Deserialize params json blob: {e}")))?;
        Ok(Value::Params(json))
      }
      StoredValueMeta::Asset {
        blob_sha256,
        media_type,
        extension,
        metadata,
        ..
      } => Ok(Value::Asset(AssetData {
        media_type: media_type.clone(),
        extension: extension.clone(),
        bytes: self.get_blob(blob_sha256)?,
        metadata: metadata.clone(),
      })),
      StoredValueMeta::Image {
        png_sha256,
        color_space,
        alpha,
        ..
      } => {
        let bytes = self.get_blob(png_sha256)?;
        let mut img = ImageData::decode_png(&bytes)?;
        img.color_space = *color_space;
        img.alpha = *alpha;
        Ok(Value::Image(img))
      }
      StoredValueMeta::List { items } => {
        let mut out = Vec::with_capacity(items.len());
        for item in items {
          out.push(self.load_value(item)?);
        }
        Ok(Value::List(out))
      }
      StoredValueMeta::Struct {
        type_name,
        json_sha256,
        payload_sha256,
      } => {
        let json_bytes = self.get_blob(json_sha256)?;
        let json: serde_json::Value = serde_json::from_slice(&json_bytes)
          .map_err(|e| ArtflowError::Other(format!("Deserialize struct json blob: {e}")))?;
        let payload = match payload_sha256 {
          Some(h) => self.get_blob(h)?,
          None => Vec::new(),
        };
        Ok(Value::Struct {
          type_name: type_name.clone(),
          json,
          payload,
        })
      }
    }
  }

  pub fn get_work(&self, work_key: &str) -> Result<Option<CachedWorkEntry>> {
    let path = self.root.join("work").join(format!("{work_key}.json"));
    if !path.is_file() {
      return Ok(None);
    }
    let raw = fs::read_to_string(&path).map_err(|e| ArtflowError::io(&path, e))?;
    let entry: CachedWorkEntry = match serde_json::from_str(&raw) {
      Ok(e) => e,
      Err(_) => return Ok(None),
    };
    let mut blobs = Vec::new();
    for meta in entry.outputs.values() {
      meta.referenced_blobs(&mut blobs);
    }
    if blobs.iter().all(|h| self.blob_path(h).is_file()) {
      Ok(Some(entry))
    } else {
      Ok(None)
    }
  }

  pub fn put_work(&self, entry: &CachedWorkEntry) -> Result<()> {
    let path = self.root.join("work").join(format!("{}.json", entry.work_key));
    let bytes = serde_json::to_vec_pretty(entry)
      .map_err(|e| ArtflowError::Other(format!("Serialize work entry: {e}")))?;
    Self::write_atomic(&path, &bytes, false)
  }

  pub fn save_run(&self, run: &RunRecord) -> Result<PathBuf> {
    let ts = run.started_at.format("%Y%m%dT%H%M%S%.3fZ");
    let path = self
      .root
      .join("runs")
      .join(format!("{ts}-{}.json", run.run_id));
    let bytes = serde_json::to_vec_pretty(run)
      .map_err(|e| ArtflowError::Other(format!("Serialize run record: {e}")))?;
    Self::write_atomic(&path, &bytes, true)?;
    Ok(path)
  }

  pub fn list_runs(&self, pipeline_filter: Option<&str>) -> Result<Vec<RunRecord>> {
    let dir = self.root.join("runs");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
      .map_err(|e| ArtflowError::io(&dir, e))?
      .filter_map(|e| e.ok().map(|e| e.path()))
      .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
      .collect();
    files.sort();
    files.reverse();
    let mut out = Vec::new();
    for path in files {
      if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(run) = serde_json::from_str::<RunRecord>(&raw)
      {
        if pipeline_filter.is_none_or(|p| p == run.pipeline_id) {
          out.push(run);
        }
      }
    }
    Ok(out)
  }

  pub fn find_run(&self, run_id: &str) -> Result<Option<RunRecord>> {
    for run in self.list_runs(None)? {
      if run.run_id == run_id || run.run_id.starts_with(run_id) {
        return Ok(Some(run));
      }
    }
    Ok(None)
  }

  pub fn latest_run(&self, pipeline_id: &str, target: Option<&str>) -> Result<Option<RunRecord>> {
    for run in self.list_runs(Some(pipeline_id))? {
      if target.is_none_or(|t| t == run.target) {
        return Ok(Some(run));
      }
    }
    Ok(None)
  }

  pub fn save_prep(&self, prep: &PrepRecord) -> Result<PathBuf> {
    let path = self.root.join("preps").join(format!("{}.json", prep.prep_id));
    let bytes = serde_json::to_vec_pretty(prep)
      .map_err(|e| ArtflowError::Other(format!("Serialize prep record: {e}")))?;
    Self::write_atomic(&path, &bytes, true)?;
    Ok(path)
  }

  pub fn list_open_preps(&self, pipeline_filter: Option<&str>) -> Result<Vec<PrepRecord>> {
    let dir = self.root.join("preps");
    let mut out = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| ArtflowError::io(&dir, e))? {
      let Ok(entry) = entry else { continue };
      let path = entry.path();
      if path.is_file()
        && path.extension().is_some_and(|e| e == "json")
        && let Ok(raw) = fs::read_to_string(&path)
        && let Ok(prep) = serde_json::from_str::<PrepRecord>(&raw)
      {
        if pipeline_filter.is_none_or(|p| p == prep.pipeline_id) {
          out.push(prep);
        }
      }
    }
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(out)
  }

  /// Earlier attempts only stored the receipt ID. Resolve its run without
  /// guessing from similar prompts or dispatch timestamps.
  pub(crate) fn preparation_run_id(&self, attempt: &AttemptRecord) -> Option<String> {
    let id = &attempt.prep_id;
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
      return None;
    }
    let path = self.root.join("preps/consumed").join(format!("{id}.json"));
    let prep: PrepRecord = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (prep.prep_id == *id && prep.pipeline_id == attempt.pipeline_id).then_some(prep.run_id)
  }

  /// Atomically consumes an open preparation by renaming it into `preps/consumed/`.
  /// Guarantees a duplicate command or competing process cannot spend it twice.
  pub fn consume_prep(&self, prep_id: &str) -> Result<PrepRecord> {
    let src = self.root.join("preps").join(format!("{prep_id}.json"));
    let dst = self
      .root
      .join("preps")
      .join("consumed")
      .join(format!("{prep_id}.json"));
    if !src.is_file() {
      if dst.is_file() {
        return Err(ArtflowError::PaidBlocked(format!(
          "Preparation `{prep_id}` has already been consumed; run `artflow prepare` for a fresh one"
        )));
      }
      return Err(ArtflowError::PaidBlocked(format!(
        "Preparation `{prep_id}` not found"
      )));
    }
    fs::rename(&src, &dst).map_err(|_| {
      ArtflowError::PaidBlocked(format!(
        "Preparation `{prep_id}` was already claimed by another process"
      ))
    })?;
    let raw = fs::read_to_string(&dst).map_err(|e| ArtflowError::io(&dst, e))?;
    serde_json::from_str(&raw)
      .map_err(|e| ArtflowError::Other(format!("Invalid prep JSON `{prep_id}`: {e}")))
  }

  pub fn save_attempt(&self, attempt: &AttemptRecord) -> Result<PathBuf> {
    let ts = attempt.dispatched_at.format("%Y%m%dT%H%M%S%.3fZ");
    let path = self
      .root
      .join("attempts")
      .join(format!("{ts}-{}.json", attempt.attempt_id));
    let bytes = serde_json::to_vec_pretty(attempt)
      .map_err(|e| ArtflowError::Other(format!("Serialize attempt record: {e}")))?;
    Self::write_atomic(&path, &bytes, false)?;
    Ok(path)
  }

  pub fn list_attempts(&self, pipeline_filter: Option<&str>) -> Result<Vec<AttemptRecord>> {
    let dir = self.root.join("attempts");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
      .map_err(|e| ArtflowError::io(&dir, e))?
      .filter_map(|e| e.ok().map(|e| e.path()))
      .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
      .collect();
    files.sort();
    files.reverse();
    let mut out = Vec::new();
    for path in files {
      if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(att) = serde_json::from_str::<AttemptRecord>(&raw)
      {
        if pipeline_filter.is_none_or(|p| p == att.pipeline_id) {
          out.push(att);
        }
      }
    }
    Ok(out)
  }

  /// Lazily fills missing preparation links, token usage (from archived raw response blobs),
  /// and estimated USD cost on older or un-enriched attempt records.
  pub fn enrich_attempt(&self, attempt: &mut AttemptRecord) {
    if attempt.preparation_run_id.is_none() {
      attempt.preparation_run_id = self.preparation_run_id(attempt);
    }
    if attempt.usage.is_none()
      && attempt.outcome == AttemptOutcome::Succeeded
      && let Some(raw_sha) = &attempt.raw_response_blob_sha256
      && let Ok(bytes) = self.get_blob(raw_sha)
      && let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&bytes)
    {
      attempt.usage = match attempt.provider.as_str() {
        "google" => google::parse_usage_from_json(&parsed),
        "openai" => openai::parse_usage_from_json(&parsed),
        _ => google::parse_usage_from_json(&parsed)
          .or_else(|| openai::parse_usage_from_json(&parsed)),
      };
    }
    if attempt.cost_estimate.is_none()
      && let Some(usage) = &attempt.usage
    {
      attempt.cost_estimate = estimate_cost_from_usage(&attempt.model, usage).or_else(|| {
        attempt
          .returned_model
          .as_deref()
          .and_then(|m| estimate_cost_from_usage(m, usage))
      });
    }
    if attempt.preflight_cost_estimate.is_none()
      && matches!(
        attempt.outcome,
        AttemptOutcome::Unknown | AttemptOutcome::Dispatched
      )
    {
      attempt.preflight_cost_estimate = estimate_preflight_cost(
        &attempt.model,
        0,
        attempt.input_image_sha256s.len(),
        &attempt.params,
      );
    }
  }

  pub fn list_attempts_enriched(
    &self,
    pipeline_filter: Option<&str>,
  ) -> Result<Vec<AttemptRecord>> {
    let mut attempts = self.list_attempts(pipeline_filter)?;
    for att in &mut attempts {
      self.enrich_attempt(att);
    }
    Ok(attempts)
  }

  pub fn find_attempt(&self, attempt_id: &str) -> Result<Option<AttemptRecord>> {
    for mut att in self.list_attempts(None)? {
      if att.attempt_id == attempt_id || att.attempt_id.starts_with(attempt_id) {
        self.enrich_attempt(&mut att);
        return Ok(Some(att));
      }
    }
    Ok(None)
  }

  pub fn attempts_matching_request(&self, request_digest: &str) -> Result<Vec<AttemptRecord>> {
    Ok(
      self
        .list_attempts(None)?
        .into_iter()
        .filter(|a| a.request_digest == request_digest)
        .collect(),
    )
  }

  /// Counts attempts dispatched within the last `within_minutes` directly from
  /// attempt filename timestamps (`{ts}-{id}.json`), so cross-worktree binaries
  /// with newer or older schema fields can never silently undercount the cap.
  pub fn recent_attempt_count(&self, within_minutes: i64) -> Result<usize> {
    let cutoff = Utc::now() - chrono::Duration::minutes(within_minutes);
    let dir = self.root.join("attempts");
    let mut count = 0usize;
    for entry in fs::read_dir(&dir).map_err(|e| ArtflowError::io(&dir, e))? {
      let Ok(entry) = entry else { continue };
      let path = entry.path();
      if !path.is_file() || !path.extension().is_some_and(|ext| ext == "json") {
        continue;
      }
      let ts = path
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(parse_attempt_filename_ts)
        .or_else(|| {
          fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<AttemptRecord>(&raw).ok())
            .map(|a| a.dispatched_at)
        });
      if ts.is_some_and(|t| t >= cutoff) {
        count += 1;
      }
    }
    Ok(count)
  }

  pub fn append_event(
    &self,
    kind: &str,
    pipeline_id: &str,
    run_id: Option<&str>,
    node_id: Option<&str>,
    payload: serde_json::Value,
  ) -> Result<StoreEvent> {
    let path = self.root.join("events.jsonl");
    let next_seq = self.read_events_after(0)?.last().map_or(1, |e| e.seq + 1);
    let event = StoreEvent {
      seq: next_seq,
      timestamp: Utc::now(),
      kind: kind.to_string(),
      pipeline_id: pipeline_id.to_string(),
      run_id: run_id.map(str::to_string),
      node_id: node_id.map(str::to_string),
      payload,
    };
    let mut line = serde_json::to_string(&event)
      .map_err(|e| ArtflowError::Other(format!("Serialize event: {e}")))?;
    line.push('\n');
    let mut file = OpenOptions::new()
      .create(true)
      .append(true)
      .open(&path)
      .map_err(|e| ArtflowError::io(&path, e))?;
    file
      .write_all(line.as_bytes())
      .map_err(|e| ArtflowError::io(&path, e))?;
    Ok(event)
  }

  pub fn read_events_after(&self, after_seq: u64) -> Result<Vec<StoreEvent>> {
    let path = self.root.join("events.jsonl");
    if !path.is_file() {
      return Ok(Vec::new());
    }
    let raw = fs::read_to_string(&path).map_err(|e| ArtflowError::io(&path, e))?;
    let mut out = Vec::new();
    for line in raw.lines() {
      if line.trim().is_empty() {
        continue;
      }
      if let Ok(ev) = serde_json::from_str::<StoreEvent>(line)
        && ev.seq > after_seq
      {
        out.push(ev);
      }
    }
    Ok(out)
  }

  /// Prunes only disposable local work cache entries and unreferenced blobs.
  /// Never removes any run, attempt, prep, or blob referenced by an attempt or pinned hash.
  pub fn prune_local_cache(&self, protected_digests: &BTreeSet<String>) -> Result<usize> {
    let mut keep: BTreeSet<String> = protected_digests.clone();
    for att in self.list_attempts(None)? {
      keep.insert(att.prompt_sha256);
      for h in att.input_image_sha256s {
        keep.insert(h);
      }
      if let Some(h) = att.output_png_sha256 {
        keep.insert(h);
      }
      if let Some(h) = att.raw_response_blob_sha256 {
        keep.insert(h);
      }
    }
    for prep in self.list_open_preps(None)? {
      keep.insert(prep.prompt_sha256);
      for h in prep.input_image_sha256s {
        keep.insert(h);
      }
    }
    for run in self.list_runs(None)? {
      for node in run.nodes.values() {
        if let Some(h) = &node.preview_png_sha256 {
          keep.insert(h.clone());
        }
        let mut blobs = Vec::new();
        for meta in node.outputs.values() {
          meta.referenced_blobs(&mut blobs);
        }
        keep.extend(blobs);
      }
    }

    let work_dir = self.root.join("work");
    let mut removed = 0usize;
    if work_dir.is_dir() {
      for entry in fs::read_dir(&work_dir).map_err(|e| ArtflowError::io(&work_dir, e))? {
        if let Ok(entry) = entry
          && entry.path().is_file()
          && fs::remove_file(entry.path()).is_ok()
        {
          removed += 1;
        }
      }
    }

    let blobs_root = self.root.join("blobs").join("sha256");
    if blobs_root.is_dir() {
      for prefix_entry in fs::read_dir(&blobs_root).map_err(|e| ArtflowError::io(&blobs_root, e))? {
        let Ok(prefix_entry) = prefix_entry else { continue };
        if !prefix_entry.path().is_dir() {
          continue;
        }
        for blob_entry in fs::read_dir(prefix_entry.path())
          .map_err(|e| ArtflowError::io(prefix_entry.path(), e))?
        {
          let Ok(blob_entry) = blob_entry else { continue };
          let digest = blob_entry.file_name().to_string_lossy().to_string();
          if !keep.contains(&digest) && fs::remove_file(blob_entry.path()).is_ok() {
            removed += 1;
          }
        }
      }
    }
    Ok(removed)
  }
}

fn parse_attempt_filename_ts(file_name: &str) -> Option<DateTime<Utc>> {
  let prefix = file_name.split_once('-')?.0;
  let naive = NaiveDateTime::parse_from_str(prefix, "%Y%m%dT%H%M%S%.fZ").ok()?;
  Some(DateTime::from_naive_utc_and_offset(naive, Utc))
}

pub fn default_color_space() -> ColorSpace {
  ColorSpace::Srgb
}
