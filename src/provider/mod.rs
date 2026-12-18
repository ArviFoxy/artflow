pub mod google;
pub mod openai;
pub mod pricing;

pub use pricing::{
  CostEstimate, MODEL_PRICING, ModelPricing, PRICING_AS_OF, ProviderUsage, SpendSummary,
  estimate_cost_from_usage, estimate_preflight_cost, format_preflight_price_note, format_usd,
  lookup_model_pricing, summarize_spend,
};

use crate::error::{ArtflowError, Result};
use crate::graph::{LoadedProject, NodeDescriptor, NodePack, NodeRegistry, ResolvedNode};
use crate::store::{AttemptOutcome, AttemptRecord, Store};
use crate::value::{ImageData, Value};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use uuid::Uuid;

pub const GOOGLE_IMAGE_NODE_TYPE: &str = "google.generate_image@1";
pub const OPENAI_IMAGE_NODE_TYPE: &str = "openai.generate_image@1";
pub const DEFAULT_HOURLY_CALL_LIMIT: usize = 30;
/// Optional environment variable capping rolling 60-minute estimated USD spend (pre-flight only).
pub const HOURLY_USD_LIMIT_ENV: &str = "ARTFLOW_MAX_HOURLY_USD";
/// Upper bound on HTTP response bytes read from external image providers (base64 PNGs can exceed ureq's 10 MB default).
pub(crate) const MAX_PROVIDER_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

/// Reads optional `ARTFLOW_MAX_HOURLY_USD` rolling spend cap.
pub fn env_hourly_usd_limit() -> Option<f64> {
  std::env::var(HOURLY_USD_LIMIT_ENV)
    .ok()
    .and_then(|raw| raw.trim().parse::<f64>().ok())
    .filter(|v| v.is_finite() && *v > 0.0)
}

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
  /// `ARTFLOW_SECRET_<NAME>` (and legacy `ARTFLOW_HUMAN_<NAME>_KEY` /
  /// `ARTFLOW_HUMAN_GEMINI_API_KEY` aliases) when CLI env fallback is enabled.
  pub fn resolve_with_env(&self, name: &str, allow_env: bool) -> Option<String> {
    if let Some(val) = self.get(name) {
      return Some(val.to_string());
    }
    if !allow_env {
      return None;
    }
    let normalized = name.to_ascii_uppercase().replace('-', "_");
    for candidate in [
      format!("ARTFLOW_SECRET_{normalized}"),
      format!("ARTFLOW_HUMAN_{normalized}_KEY"),
    ] {
      if let Ok(v) = std::env::var(&candidate)
        && !v.trim().is_empty()
      {
        return Some(v.trim().to_string());
      }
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
  #[serde(default)]
  pub usage: Option<ProviderUsage>,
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

/// Options for executing a single prepared paid dispatch.
pub struct GenerateOptions {
  pub allow_paid_generation: bool,
  pub prep_id: String,
  pub expected_request_digest: String,
  pub max_requests: u32,
  pub hourly_limit: usize,
  /// Pre-flight-only cap on this request's estimated USD cost (never cancels or discards post-dispatch).
  pub max_cost_usd: Option<f64>,
  /// Pre-flight-only cap on rolling 60-minute estimated USD spend (never cancels or discards post-dispatch).
  pub hourly_usd_limit: Option<f64>,
}

/// Executes at most one prepared paid generation through `dispatch_fn`.
/// Enforces request/cost caps strictly pre-flight (never mid-flight or post-response),
/// writes durable `Dispatched` intent BEFORE sending, archives raw bytes even on validation error,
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

  let preflight_cost = estimate_preflight_cost(
    &frozen.model,
    frozen.prompt_text.len(),
    frozen.input_pngs.len(),
    &frozen.params,
  );

  // Pre-flight-only cost cap checks: block strictly before consuming prep or sending any bytes.
  if let Some(max_usd) = opts.max_cost_usd {
    if !max_usd.is_finite() || max_usd <= 0.0 {
      return Err(ArtflowError::PaidBlocked(format!(
        "`--max-cost-usd` must be a positive number (got {max_usd})"
      )));
    }
    match &preflight_cost {
      None => {
        return Err(ArtflowError::PaidBlocked(format!(
          "Cannot enforce `--max-cost-usd {}` for model `{}` because pricing is unknown (blocked before dispatch; $0 spent)",
          format_usd(max_usd),
          frozen.model
        )));
      }
      Some(est) if est.estimated_usd > max_usd => {
        return Err(ArtflowError::PaidBlocked(format!(
          "Pre-flight estimated cost {} for `{}` exceeds `--max-cost-usd {}` (blocked before dispatch; $0 spent)",
          format_usd(est.estimated_usd),
          est.matched_model,
          format_usd(max_usd)
        )));
      }
      Some(_) => {}
    }
  }

  if let Some(hourly_usd) = opts.hourly_usd_limit
    && hourly_usd.is_finite()
    && hourly_usd > 0.0
  {
    let history = store.list_attempts_enriched(None)?;
    let spend = summarize_spend(&history);
    let projected = spend.last_1h_usd + preflight_cost.as_ref().map_or(0.0, |c| c.estimated_usd);
    if projected > hourly_usd {
      return Err(ArtflowError::PaidBlocked(format!(
        "Hourly paid spend cap reached ({} in last 60m + est. {} > {} cap; blocked before dispatch, $0 spent)",
        format_usd(spend.last_1h_usd),
        preflight_cost
          .as_ref()
          .map_or_else(|| "unknown".into(), |c| format_usd(c.estimated_usd)),
        format_usd(hourly_usd)
      )));
    }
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
    usage: None,
    cost_estimate: None,
    preflight_cost_estimate: preflight_cost,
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
      attempt.usage = resp.usage;
      attempt.cost_estimate = attempt.usage.as_ref().and_then(|u| {
        estimate_cost_from_usage(&attempt.model, u).or_else(|| {
          attempt
            .returned_model
            .as_deref()
            .and_then(|m| estimate_cost_from_usage(m, u))
        })
      });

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
      "usage": attempt.usage,
      "cost_estimate": attempt.cost_estimate,
      "error": attempt.error,
    }),
  );

  Ok(attempt)
}
