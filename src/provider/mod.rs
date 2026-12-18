pub mod google;
pub mod openai;

use crate::error::{ArtflowError, Result};
use crate::graph::{LoadedProject, NodeDescriptor, NodePack, NodeRegistry, ResolvedNode};
use crate::store::{AttemptOutcome, AttemptRecord, PrepRecord, Store};
use crate::value::{ImageData, Value};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};
use uuid::Uuid;

pub const GOOGLE_IMAGE_NODE_TYPE: &str = "google.generate_image@1";
pub const OPENAI_IMAGE_NODE_TYPE: &str = "openai.generate_image@1";
pub const DEFAULT_HOURLY_CALL_LIMIT: usize = 30;
/// Upper bound on HTTP response bytes read from external image providers (base64 PNGs can exceed ureq's 10 MB default).
pub(crate) const MAX_PROVIDER_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

/// In-memory named secrets owned exclusively by the engine / interactive viewer.
#[derive(Debug, Clone, Default)]
pub struct SecretStore {
  secrets: BTreeMap<String, String>,
}

impl SecretStore {
  pub fn new() -> Self {
    Self::default()
  }

  pub fn insert(&mut self, name: impl Into<String>, secret: impl Into<String>) {
    self
      .secrets
      .insert(name.into().to_ascii_lowercase(), secret.into());
  }

  pub fn get(&self, name: &str) -> Option<&str> {
    self.secrets.get(&name.to_ascii_lowercase()).map(String::as_str)
  }

  pub fn is_empty(&self) -> bool {
    self.secrets.is_empty()
  }

  pub fn available_names(&self) -> Vec<String> {
    self.secrets.keys().cloned().collect()
  }

  /// Resolves a secret from the in-memory store, optionally falling back to
  /// `ARTFLOW_HUMAN_<NAME>_KEY` (and legacy `ARTFLOW_HUMAN_GEMINI_API_KEY` for `"google"`)
  /// when running from an interactive human terminal.
  pub fn resolve_with_env(&self, name: &str, allow_env: bool) -> Option<String> {
    if let Some(val) = self.get(name) {
      return Some(val.to_string());
    }
    if !allow_env {
      return None;
    }
    let normalized = name.to_ascii_uppercase().replace('-', "_");
    let primary_env = format!("ARTFLOW_HUMAN_{normalized}_KEY");
    if let Ok(v) = std::env::var(&primary_env)
      && !v.trim().is_empty()
    {
      return Some(v.trim().to_string());
    }
    if name.eq_ignore_ascii_case("google")
      && let Ok(v) = std::env::var(google::HUMAN_API_KEY_ENV)
      && !v.trim().is_empty()
    {
      return Some(v.trim().to_string());
    }
    None
  }
}

/// Inputs passed to a `ProviderNode::freeze_request`.
pub struct ProviderContext<'a> {
  pub node: &'a ResolvedNode,
  pub inputs: &'a BTreeMap<String, Value>,
  pub params: &'a BTreeMap<String, serde_json::Value>,
}

impl<'a> ProviderContext<'a> {
  pub fn input(&self, name: &str) -> Result<&'a Value> {
    self.inputs.get(name).ok_or_else(|| {
      ArtflowError::Other(format!(
        "Provider node `{}` missing input socket `{name}`",
        self.node.id
      ))
    })
  }
}

#[derive(Debug, Clone)]
pub struct FrozenProviderRequest {
  pub provider: String,
  pub endpoint: String,
  pub model: String,
  pub prompt_text: String,
  pub prompt_sha256: String,
  pub input_pngs: Vec<Vec<u8>>,
  pub input_image_sha256s: Vec<String>,
  pub params: BTreeMap<String, serde_json::Value>,
  pub request_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderResponse {
  pub png_bytes: Vec<u8>,
  pub raw_response_bytes: Vec<u8>,
  pub provider_request_id: Option<String>,
  pub returned_model: Option<String>,
}

#[derive(Debug)]
pub enum ProviderDispatchError {
  Rejected {
    message: String,
    raw_response: Option<Vec<u8>>,
  },
  /// Timeout, dropped connection, or ambiguous post-dispatch failure: never assume it was free.
  UnknownOutcome { message: String },
  /// Failed locally before any outbound bytes left the machine.
  LocalError(String),
}

/// Capability-typed external provider node. The engine enforces preparation, confirmation,
/// hourly limits, secret redaction, durable attempt archiving, and lockfile pinning.
pub trait ProviderNode: Send + Sync {
  fn descriptor(&self) -> NodeDescriptor;

  /// Named secret key required to dispatch this provider (e.g. `"google"`, `"openai"`).
  fn secret_name(&self) -> Option<&str> {
    None
  }

  /// Optional allowlist of `with:` parameter keys validated at pipeline load time.
  fn known_params(&self) -> Option<&'static [&'static str]> {
    None
  }

  /// Human-readable pricing note displayed in preparation/confirmation prompts.
  fn price_note(&self) -> String {
    "Estimate unavailable offline; billed per provider API pricing".into()
  }

  /// Freezes canonical inputs and computes the deterministic `request_digest`.
  fn freeze_request(&self, ctx: &ProviderContext<'_>) -> Result<FrozenProviderRequest>;

  /// Dispatches one frozen request using an engine-provided secret.
  fn dispatch(
    &self,
    req: &FrozenProviderRequest,
    secret: Option<&str>,
  ) -> std::result::Result<ProviderResponse, ProviderDispatchError>;

  /// Decodes raw provider output bytes into `(output_socket_name, Value)`.
  fn decode_output(&self, bytes: &[u8]) -> Result<(String, Value)> {
    let img = ImageData::decode_png(bytes)?;
    Ok(("rgba".into(), Value::Image(img)))
  }
}

/// Backwards-compatible adapter trait for tests injecting mock dispatchers.
pub trait ProviderAdapter: Send + Sync {
  fn name(&self) -> &str;
  fn dispatch(
    &self,
    req: &FrozenProviderRequest,
  ) -> std::result::Result<ProviderResponse, ProviderDispatchError>;
}

/// Standard provider node pack (`google.generate_image@1` and `openai.generate_image@1`).
pub struct StandardProviderPack;

impl NodePack for StandardProviderPack {
  fn id(&self) -> &'static str {
    "providers"
  }

  fn register(&self, registry: &mut NodeRegistry) {
    registry.register_provider(google::GoogleImageNode::new());
    registry.register_provider(openai::OpenAiImageNode::new());
  }
}

/// Redacts an active secret from error messages before persisting or displaying them.
pub fn redact_secret(raw: &str, secret: Option<&str>) -> String {
  let Some(key) = secret.filter(|s| !s.is_empty()) else {
    return raw.to_string();
  };
  raw.replace(key, "[REDACTED]")
}

/// Convenience helper for tests/callers freezing a Google image request directly.
pub fn freeze_provider_request(
  node: &ResolvedNode,
  prompt_text: String,
  input_images: &[ImageData],
) -> Result<FrozenProviderRequest> {
  if node.uses != GOOGLE_IMAGE_NODE_TYPE {
    return Err(ArtflowError::PaidBlocked(format!(
      "Unsupported provider node `{}`",
      node.uses
    )));
  }
  google::freeze_google_request(node, prompt_text, input_images)
}

/// Interactive confirmation gate for real human CLI execution.
pub fn require_human_tty_confirmation(prep: &PrepRecord) -> Result<()> {
  if !io::stdin().is_terminal() {
    return Err(ArtflowError::PaidBlocked(
      "Paid generation requires a real interactive terminal (non-TTY / agent shells are blocked). \
       Run `artflow prepare` from an agent, then run `artflow generate` yourself in an interactive terminal."
        .into(),
    ));
  }
  eprintln!("\n=== PAID GENERATION CONFIRMATION ===");
  eprintln!("Target:         {}:{}", prep.pipeline_id, prep.target);
  eprintln!("Provider/Model: {} / {}", prep.provider, prep.model);
  eprintln!("Request digest: {}", prep.request_digest);
  eprintln!("Input images:   {}", prep.input_image_sha256s.len());
  eprintln!("Dirty checkout: {}", prep.dirty);
  eprintln!("Price note:     {}", prep.price_note);
  if !prep.matching_attempts.is_empty() {
    eprintln!(
      "Note: {} archived attempt(s) already match this exact request: {}",
      prep.matching_attempts.len(),
      prep.matching_attempts.join(", ")
    );
  }
  eprint!("Type `{}` to authorize 1 paid request: ", prep.confirm_code);
  let _ = io::stderr().flush();
  let mut line = String::new();
  io::stdin()
    .read_line(&mut line)
    .map_err(|e| ArtflowError::PaidBlocked(format!("Failed to read confirmation: {e}")))?;
  if line.trim() != prep.confirm_code {
    return Err(ArtflowError::PaidBlocked(
      "Confirmation code did not match; aborted before sending request".into(),
    ));
  }
  Ok(())
}

/// Options for executing a single prepared paid dispatch.
pub struct GenerateOptions {
  pub allow_paid_generation: bool,
  pub prep_id: String,
  pub expected_request_digest: String,
  pub max_requests: u32,
  pub require_tty: bool,
  pub hourly_limit: usize,
}

/// Executes at most one prepared paid generation through `dispatch_fn`.
/// Writes durable `Dispatched` intent BEFORE sending, archives raw bytes even on validation error,
/// redacts any supplied secret from errors, and records timeouts/crashes as `AttemptOutcome::Unknown`.
pub(crate) fn dispatch_prepared_with<F>(
  project: &LoadedProject,
  store: &Store,
  frozen: &FrozenProviderRequest,
  provenance: crate::store::GitProvenance,
  run_id: &str,
  opts: &GenerateOptions,
  secret_to_redact: Option<&str>,
  dispatch_fn: F,
) -> Result<AttemptRecord>
where
  F: FnOnce(&FrozenProviderRequest) -> std::result::Result<ProviderResponse, ProviderDispatchError>,
{
  if !opts.allow_paid_generation {
    return Err(ArtflowError::PaidBlocked(
      "Missing explicit `--allow-paid-generation` flag".into(),
    ));
  }
  if opts.max_requests != 1 {
    return Err(ArtflowError::PaidBlocked(format!(
      "`--max-requests` must be 1 (got {}); batch fan-out is disabled",
      opts.max_requests
    )));
  }

  let recent = store.recent_attempt_count(60)?;
  if recent >= opts.hourly_limit {
    return Err(ArtflowError::PaidBlocked(format!(
      "Hourly paid call limit reached ({recent}/{} in the last 60 minutes)",
      opts.hourly_limit
    )));
  }

  if frozen.request_digest != opts.expected_request_digest {
    return Err(ArtflowError::PaidBlocked(format!(
      "Current graph request digest `{}` does not match `--request {}`; run `artflow prepare` again",
      frozen.request_digest, opts.expected_request_digest
    )));
  }

  let open_preps = store.list_open_preps(None)?;
  let Some(preview_prep) = open_preps.iter().find(|p| p.prep_id == opts.prep_id) else {
    return Err(ArtflowError::PaidBlocked(format!(
      "Preparation `{}` does not exist or was already consumed",
      opts.prep_id
    )));
  };
  if preview_prep.project_id != project.manifest.project_id {
    return Err(ArtflowError::PaidBlocked(
      "Preparation belongs to a different project".into(),
    ));
  }
  if preview_prep.request_digest != frozen.request_digest {
    return Err(ArtflowError::PaidBlocked(format!(
      "Preparation `{}` was frozen for request `{}`, but current graph produces `{}`",
      preview_prep.prep_id, preview_prep.request_digest, frozen.request_digest
    )));
  }

  if opts.require_tty {
    require_human_tty_confirmation(preview_prep)?;
  }

  let prep = store.consume_prep(&opts.prep_id)?;

  let _ = store.put_blob(frozen.prompt_text.as_bytes())?;
  for png in &frozen.input_pngs {
    let _ = store.put_blob(png)?;
  }

  let attempt_id = format!("att-{}", &Uuid::new_v4().simple().to_string()[..12]);
  let mut attempt = AttemptRecord {
    attempt_id: attempt_id.clone(),
    prep_id: prep.prep_id.clone(),
    preparation_run_id: Some(prep.run_id.clone()),
    project_id: project.manifest.project_id.clone(),
    pipeline_id: prep.pipeline_id.clone(),
    target: prep.target.clone(),
    node_id: prep.node_id.clone(),
    run_id: run_id.to_string(),
    dispatched_at: Utc::now(),
    finalized_at: None,
    outcome: AttemptOutcome::Dispatched,
    provider: frozen.provider.clone(),
    endpoint: frozen.endpoint.clone(),
    model: frozen.model.clone(),
    request_digest: frozen.request_digest.clone(),
    prompt_sha256: frozen.prompt_sha256.clone(),
    input_image_sha256s: frozen.input_image_sha256s.clone(),
    params: frozen.params.clone(),
    provenance,
    output_png_sha256: None,
    raw_response_blob_sha256: None,
    provider_request_id: None,
    returned_model: None,
    error: None,
  };

  store.save_attempt(&attempt)?;
  let _ = store.append_event(
    "attempt_dispatched",
    &attempt.pipeline_id,
    Some(run_id),
    Some(&attempt.node_id),
    json!({
      "attempt_id": attempt.attempt_id,
      "request_digest": attempt.request_digest,
      "model": attempt.model,
    }),
  );

  match dispatch_fn(frozen) {
    Ok(resp) => {
      let raw_sha = store.put_blob(&resp.raw_response_bytes)?;
      attempt.raw_response_blob_sha256 = Some(raw_sha);
      attempt.provider_request_id = resp.provider_request_id;
      attempt.returned_model = resp.returned_model;

      let out_sha = store.put_blob(&resp.png_bytes)?;
      attempt.output_png_sha256 = Some(out_sha.clone());

      match ImageData::decode_png(&resp.png_bytes) {
        Ok(_) => {
          attempt.outcome = AttemptOutcome::Succeeded;
        }
        Err(e) => {
          attempt.outcome = AttemptOutcome::Rejected;
          attempt.error = Some(redact_secret(
            &format!("Provider returned invalid PNG (archived as {out_sha}): {e}"),
            secret_to_redact,
          ));
        }
      }
      attempt.finalized_at = Some(Utc::now());
      store.save_attempt(&attempt)?;
    }
    Err(ProviderDispatchError::Rejected {
      message,
      raw_response,
    }) => {
      if let Some(raw) = raw_response {
        attempt.raw_response_blob_sha256 = Some(store.put_blob(&raw)?);
      }
      attempt.outcome = AttemptOutcome::Rejected;
      attempt.error = Some(redact_secret(&message, secret_to_redact));
      attempt.finalized_at = Some(Utc::now());
      store.save_attempt(&attempt)?;
    }
    Err(ProviderDispatchError::UnknownOutcome { message }) => {
      attempt.outcome = AttemptOutcome::Unknown;
      attempt.error = Some(redact_secret(&message, secret_to_redact));
      attempt.finalized_at = Some(Utc::now());
      store.save_attempt(&attempt)?;
    }
    Err(ProviderDispatchError::LocalError(message)) => {
      attempt.outcome = AttemptOutcome::Failed;
      attempt.error = Some(redact_secret(&message, secret_to_redact));
      attempt.finalized_at = Some(Utc::now());
      store.save_attempt(&attempt)?;
    }
  }

  let _ = store.append_event(
    "attempt_finalized",
    &attempt.pipeline_id,
    Some(run_id),
    Some(&attempt.node_id),
    json!({
      "attempt_id": attempt.attempt_id,
      "outcome": attempt.outcome,
      "output_png_sha256": attempt.output_png_sha256,
      "error": attempt.error,
    }),
  );

  Ok(attempt)
}
