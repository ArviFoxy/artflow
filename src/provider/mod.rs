pub mod google;

use crate::error::{ArtflowError, Result};
use crate::graph::{
  ExecutionClass, LoadedProject, NodeDescriptor, NodeRegistry, ResolvedNode, SocketSpec,
};
use crate::store::{AttemptOutcome, AttemptRecord, PrepRecord, Store};
use crate::value::{ImageData, ValueType, canonical_json_bytes, sha256_hex};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};
use uuid::Uuid;

pub const GOOGLE_IMAGE_NODE_TYPE: &str = "google.generate_image@1";
pub const DEFAULT_HOURLY_CALL_LIMIT: usize = 30;

pub fn register_provider_descriptors(registry: &mut NodeRegistry) {
  registry.register_builtin_descriptor(NodeDescriptor {
    type_id: GOOGLE_IMAGE_NODE_TYPE.into(),
    title: "Nano Banana 3 (Paid)".into(),
    category: "Provider".into(),
    execution_class: ExecutionClass::Provider,
    inputs: vec![
      SocketSpec::required("prompt", ValueType::Text),
      SocketSpec::required("images", ValueType::List(Box::new(ValueType::Image))),
    ],
    outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
  });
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

/// Computes the canonical provider request digest strictly from the exact bytes sent
/// (adapter, endpoint, model, prompt bytes, ordered input PNG bytes, explicit params).
/// Deliberately excludes secrets, transient headers, and upstream Rust source hashes.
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
  let model = node
    .params
    .get("model")
    .and_then(serde_json::Value::as_str)
    .ok_or_else(|| ArtflowError::PaidBlocked("An explicit Gemini model is required".into()))?
    .to_string();
  let endpoint = google::endpoint_for_model(&model)?;
  let prompt_sha256 = sha256_hex(prompt_text.as_bytes());
  let mut input_pngs = Vec::with_capacity(input_images.len());
  let mut input_image_sha256s = Vec::with_capacity(input_images.len());
  for img in input_images {
    let png_bytes = img.encode_png()?;
    input_image_sha256s.push(sha256_hex(&png_bytes));
    input_pngs.push(png_bytes);
  }

  let canonical_obj = json!({
    "adapter": node.uses,
    "endpoint": endpoint,
    "model": model,
    "prompt_sha256": prompt_sha256,
    "input_image_sha256s": input_image_sha256s,
    "params": node.params,
  });
  let request_digest = sha256_hex(&canonical_json_bytes(&canonical_obj)?);

  Ok(FrozenProviderRequest {
    provider: "google".into(),
    endpoint,
    model,
    prompt_text,
    prompt_sha256,
    input_pngs,
    input_image_sha256s,
    params: node.params.clone(),
    request_digest,
  })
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

pub trait ProviderAdapter: Send + Sync {
  fn name(&self) -> &str;
  fn dispatch(&self, req: &FrozenProviderRequest) -> std::result::Result<ProviderResponse, ProviderDispatchError>;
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

/// Executes at most one prepared paid generation through `adapter`.
/// Writes durable `Dispatched` intent BEFORE sending, archives raw bytes even on validation error,
/// and records timeouts/crashes as `AttemptOutcome::Unknown`.
pub fn dispatch_prepared_request(
  project: &LoadedProject,
  store: &Store,
  frozen: &FrozenProviderRequest,
  provenance: crate::store::GitProvenance,
  run_id: &str,
  opts: &GenerateOptions,
  adapter: &dyn ProviderAdapter,
) -> Result<AttemptRecord> {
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

  // Revalidate current request digest matches the user's explicit --request digest.
  if frozen.request_digest != opts.expected_request_digest {
    return Err(ArtflowError::PaidBlocked(format!(
      "Current graph request digest `{}` does not match `--request {}`; run `artflow prepare` again",
      frozen.request_digest, opts.expected_request_digest
    )));
  }

  // Peek at open prep for interactive confirmation before consuming it.
  let open_preps = store.list_open_preps(None)?;
  let Some(preview_prep) = open_preps.iter().find(|p| p.prep_id == opts.prep_id) else {
    // Delegate to consume_prep for consistent consumed/missing error messages.
    let _ = store.consume_prep(&opts.prep_id)?;
    unreachable!();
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

  // Atomically consume the preparation so concurrent processes cannot double-spend.
  let prep = store.consume_prep(&opts.prep_id)?;

  // Persist prompt and input images in CAS so this attempt is permanently explainable.
  let _ = store.put_blob(frozen.prompt_text.as_bytes())?;
  for png in &frozen.input_pngs {
    let _ = store.put_blob(png)?;
  }

  let attempt_id = format!("att-{}", &Uuid::new_v4().simple().to_string()[..12]);
  let mut attempt = AttemptRecord {
    attempt_id: attempt_id.clone(),
    prep_id: prep.prep_id.clone(),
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

  // Write dispatch intent durably BEFORE any network call.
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

  match adapter.dispatch(frozen) {
    Ok(resp) => {
      let raw_sha = store.put_blob(&resp.raw_response_bytes)?;
      attempt.raw_response_blob_sha256 = Some(raw_sha);
      attempt.provider_request_id = resp.provider_request_id;
      attempt.returned_model = resp.returned_model;

      // Always archive the raw returned bytes even if PNG decoding/validation fails.
      let out_sha = store.put_blob(&resp.png_bytes)?;
      attempt.output_png_sha256 = Some(out_sha.clone());

      match ImageData::decode_png(&resp.png_bytes) {
        Ok(_) => {
          attempt.outcome = AttemptOutcome::Succeeded;
        }
        Err(e) => {
          attempt.outcome = AttemptOutcome::Rejected;
          attempt.error = Some(format!(
            "Provider returned invalid PNG (archived as {out_sha}): {e}"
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
      attempt.error = Some(message);
      attempt.finalized_at = Some(Utc::now());
      store.save_attempt(&attempt)?;
    }
    Err(ProviderDispatchError::UnknownOutcome { message }) => {
      attempt.outcome = AttemptOutcome::Unknown;
      attempt.error = Some(message);
      attempt.finalized_at = Some(Utc::now());
      store.save_attempt(&attempt)?;
    }
    Err(ProviderDispatchError::LocalError(message)) => {
      attempt.outcome = AttemptOutcome::Failed;
      attempt.error = Some(message);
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
