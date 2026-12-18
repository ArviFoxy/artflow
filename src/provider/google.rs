use crate::error::{ArtflowError, Result};
use crate::graph::{ExecutionClass, NodeDescriptor, ResolvedNode, SocketSpec};
use crate::provider::{
  FrozenProviderRequest, GOOGLE_IMAGE_NODE_TYPE, MAX_PROVIDER_RESPONSE_BYTES, ProviderAdapter,
  ProviderContext, ProviderDispatchError, ProviderNode, ProviderResponse, ProviderUsage,
  redact_secret,
};
use crate::value::{ImageData, Value, ValueType, canonical_json_bytes, sha256_hex};
use base64::Engine as _;
use serde_json::json;

const ALLOWED_HOST: &str = "https://generativelanguage.googleapis.com";
/// Legacy environment variable alias for `ARTFLOW_SECRET_GOOGLE`.
pub const HUMAN_API_KEY_ENV: &str = "ARTFLOW_HUMAN_GEMINI_API_KEY";

pub fn endpoint_for_model(model: &str) -> Result<String> {
  if model.is_empty()
    || !model
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
  {
    return Err(ArtflowError::PaidBlocked(format!(
      "Invalid Google model name `{model}`"
    )));
  }
  Ok(format!(
    "{ALLOWED_HOST}/v1beta/models/{model}:generateContent"
  ))
}

/// Computes the canonical Google request digest strictly from the exact bytes sent
/// (adapter, endpoint, model, prompt bytes, ordered input PNG bytes, explicit params).
pub fn freeze_google_request(
  node: &ResolvedNode,
  prompt_text: String,
  input_images: &[ImageData],
) -> Result<FrozenProviderRequest> {
  let model = node
    .params
    .get("model")
    .and_then(serde_json::Value::as_str)
    .ok_or_else(|| ArtflowError::PaidBlocked("An explicit Gemini model is required".into()))?
    .to_string();
  let endpoint = endpoint_for_model(&model)?;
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

/// Builds the Gemini `generateContent` JSON request body (pure function, fixture-testable).
pub fn build_request_payload(req: &FrozenProviderRequest) -> serde_json::Value {
  let mut parts = Vec::with_capacity(1 + req.input_pngs.len());
  parts.push(json!({ "text": req.prompt_text }));
  for png in &req.input_pngs {
    let encoded = base64::engine::general_purpose::STANDARD.encode(png);
    parts.push(json!({
      "inlineData": {
        "mimeType": "image/png",
        "data": encoded,
      }
    }));
  }

  let mut image_config = serde_json::Map::new();
  if let Some(aspect) = req.params.get("aspect_ratio").and_then(serde_json::Value::as_str) {
    image_config.insert("aspectRatio".into(), json!(aspect));
  }
  if let Some(size) = req.params.get("size").and_then(serde_json::Value::as_str) {
    image_config.insert("imageSize".into(), json!(size));
  }
  if let Some(background) = req.params.get("background").and_then(serde_json::Value::as_str) {
    image_config.insert("background".into(), json!(background.to_ascii_uppercase()));
  }

  let mut generation_config = serde_json::Map::new();
  generation_config.insert("responseModalities".into(), json!(["IMAGE"]));
  if !image_config.is_empty() {
    generation_config.insert(
      "imageConfig".into(),
      serde_json::Value::Object(image_config),
    );
  }
  if let Some(seed) = req.params.get("seed").and_then(serde_json::Value::as_i64) {
    generation_config.insert("seed".into(), json!(seed));
  }

  json!({
    "contents": [{
      "role": "user",
      "parts": parts,
    }],
    "generationConfig": generation_config,
  })
}

/// Parses Gemini `usageMetadata` into modality-split `ProviderUsage`.
pub fn parse_usage_from_json(parsed: &serde_json::Value) -> Option<ProviderUsage> {
  let meta = parsed
    .get("usageMetadata")
    .or_else(|| parsed.get("usage_metadata"))?;
  let u64_field = |k1: &str, k2: &str| {
    meta
      .get(k1)
      .or_else(|| meta.get(k2))
      .and_then(serde_json::Value::as_u64)
  };
  let mut usage = ProviderUsage {
    cached_input_tokens: u64_field("cachedContentTokenCount", "cached_content_token_count"),
    thoughts_tokens: u64_field("thoughtsTokenCount", "thoughts_token_count"),
    total_tokens: u64_field("totalTokenCount", "total_token_count"),
    ..ProviderUsage::default()
  };

  let sum_modality = |arr_k1: &str, arr_k2: &str| -> (Option<u64>, Option<u64>) {
    let Some(arr) = meta
      .get(arr_k1)
      .or_else(|| meta.get(arr_k2))
      .and_then(serde_json::Value::as_array)
    else {
      return (None, None);
    };
    let mut text = 0u64;
    let mut image = 0u64;
    let mut saw_text = false;
    let mut saw_image = false;
    for item in arr {
      let count = item
        .get("tokenCount")
        .or_else(|| item.get("token_count"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
      match item
        .get("modality")
        .and_then(serde_json::Value::as_str)
        .map(str::to_ascii_uppercase)
        .as_deref()
      {
        Some("IMAGE") => {
          image += count;
          saw_image = true;
        }
        Some(_) => {
          text += count;
          saw_text = true;
        }
        None => {}
      }
    }
    (saw_text.then_some(text), saw_image.then_some(image))
  };

  let (in_text, in_img) = sum_modality("promptTokensDetails", "prompt_tokens_details");
  if in_text.is_some() || in_img.is_some() {
    usage.input_text_tokens = in_text;
    usage.input_image_tokens = in_img;
  } else {
    usage.input_text_tokens = u64_field("promptTokenCount", "prompt_token_count");
  }

  let (out_text, out_img) = sum_modality("candidatesTokensDetails", "candidates_tokens_details");
  if out_text.is_some() || out_img.is_some() {
    usage.output_text_tokens = out_text;
    usage.output_image_tokens = out_img;
  } else {
    usage.output_image_tokens = u64_field("candidatesTokenCount", "candidates_token_count");
  }

  (!usage.is_empty()).then_some(usage)
}

/// Parses a Gemini `generateContent` JSON response and extracts the first returned image bytes.
pub fn parse_response_payload(
  raw_bytes: &[u8],
) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
  let parsed: serde_json::Value = serde_json::from_slice(raw_bytes).map_err(|e| {
    ProviderDispatchError::Rejected {
      message: format!("Malformed JSON response from Google API: {e}"),
      raw_response: Some(raw_bytes.to_vec()),
    }
  })?;

  if let Some(err_obj) = parsed.get("error") {
    let msg = err_obj
      .get("message")
      .and_then(serde_json::Value::as_str)
      .unwrap_or("Unknown Google API error");
    return Err(ProviderDispatchError::Rejected {
      message: sanitize_error(msg, None),
      raw_response: Some(raw_bytes.to_vec()),
    });
  }

  let returned_model = parsed
    .get("modelVersion")
    .and_then(serde_json::Value::as_str)
    .map(str::to_string);
  let provider_request_id = parsed
    .get("responseId")
    .and_then(serde_json::Value::as_str)
    .map(str::to_string);
  let usage = parse_usage_from_json(&parsed);

  let candidates = parsed
    .get("candidates")
    .and_then(serde_json::Value::as_array)
    .ok_or_else(|| ProviderDispatchError::Rejected {
      message: "Google API returned no candidates".into(),
      raw_response: Some(raw_bytes.to_vec()),
    })?;

  for cand in candidates {
    if let Some(parts) = cand
      .get("content")
      .and_then(|c| c.get("parts"))
      .and_then(serde_json::Value::as_array)
    {
      for part in parts {
        let inline = part.get("inlineData").or_else(|| part.get("inline_data"));
        if let Some(data_b64) = inline
          .and_then(|d| d.get("data"))
          .and_then(serde_json::Value::as_str)
        {
          let png_bytes = base64::engine::general_purpose::STANDARD
            .decode(data_b64)
            .map_err(|e| ProviderDispatchError::Rejected {
              message: format!("Invalid base64 image data in response: {e}"),
              raw_response: Some(raw_bytes.to_vec()),
            })?;
          return Ok(ProviderResponse {
            png_bytes,
            raw_response_bytes: raw_bytes.to_vec(),
            provider_request_id,
            returned_model,
            usage,
          });
        }
      }
    }
  }

  Err(ProviderDispatchError::Rejected {
    message: "Google API response contained no image part".into(),
    raw_response: Some(raw_bytes.to_vec()),
  })
}

fn sanitize_error(raw: &str, explicit_key: Option<&str>) -> String {
  let mut out = redact_secret(raw, explicit_key);
  for env_name in [
    "ARTFLOW_SECRET_GOOGLE",
    "ARTFLOW_HUMAN_GOOGLE_KEY",
    HUMAN_API_KEY_ENV,
  ] {
    if let Ok(key) = std::env::var(env_name)
      && !key.is_empty()
    {
      out = out.replace(&key, "[REDACTED]");
    }
  }
  out
}

pub(crate) fn dispatch_google(
  req: &FrozenProviderRequest,
  secret: Option<&str>,
) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
  dispatch_google_with_base(req, secret, None)
}

fn dispatch_google_with_base(
  req: &FrozenProviderRequest,
  secret: Option<&str>,
  transport_base: Option<&str>,
) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
  if endpoint_for_model(&req.model).as_deref().ok() != Some(req.endpoint.as_str()) {
    return Err(ProviderDispatchError::LocalError(format!(
      "Endpoint `{}` is not in the fixed Google allowlist",
      req.endpoint
    )));
  }

  let url = match transport_base {
    Some(base) => {
      let suffix = req
        .endpoint
        .strip_prefix(ALLOWED_HOST)
        .unwrap_or(&req.endpoint);
      format!("{}{suffix}", base.trim_end_matches('/'))
    }
    None => req.endpoint.clone(),
  };

  let api_key = secret
    .map(str::trim)
    .filter(|k| !k.is_empty())
    .ok_or_else(|| {
      ProviderDispatchError::LocalError(
        "Missing Google API key. Pass `--secret google=<file>` (or set `ARTFLOW_SECRET_GOOGLE`)."
          .into(),
      )
    })?
    .to_string();

  let payload = build_request_payload(req);
  let agent = ureq::Agent::config_builder()
    .timeout_global(Some(std::time::Duration::from_secs(120)))
    .http_status_as_error(false)
    .build()
    .new_agent();

  let mut response = agent
    .post(&url)
    .header("x-goog-api-key", api_key.trim())
    .header("content-type", "application/json")
    .send_json(&payload)
    .map_err(|e| ProviderDispatchError::UnknownOutcome {
      message: sanitize_error(
        &format!("Transport error after dispatch (never auto-retried): {e}"),
        Some(&api_key),
      ),
    })?;

  let status = response.status().as_u16();
  let raw_bytes = response
    .body_mut()
    .with_config()
    .limit(MAX_PROVIDER_RESPONSE_BYTES)
    .read_to_vec()
    .map_err(|e| ProviderDispatchError::UnknownOutcome {
      message: sanitize_error(
        &format!("Failed reading Google response body after HTTP {status}: {e}"),
        Some(&api_key),
      ),
    })?;

  if !(200..300).contains(&status) {
    let preview = String::from_utf8_lossy(&raw_bytes);
    let snippet: String = preview.chars().take(600).collect();
    return Err(ProviderDispatchError::Rejected {
      message: sanitize_error(&format!("Google API HTTP {status}: {snippet}"), Some(&api_key)),
      raw_response: Some(raw_bytes),
    });
  }

  parse_response_payload(&raw_bytes)
}

#[derive(Default)]
pub struct GoogleImageNode {
  transport_base: Option<String>,
}

impl GoogleImageNode {
  pub fn new() -> Self {
    Self::default()
  }

  #[doc(hidden)]
  pub fn with_transport_base(base: impl Into<String>) -> Self {
    Self {
      transport_base: Some(base.into()),
    }
  }
}

impl ProviderNode for GoogleImageNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: GOOGLE_IMAGE_NODE_TYPE.into(),
      title: "Google Image Generation (Paid)".into(),
      category: "Provider".into(),
      execution_class: ExecutionClass::Provider,
      inputs: vec![
        SocketSpec::required("prompt", ValueType::Text),
        SocketSpec::required("images", ValueType::List(Box::new(ValueType::Image))),
      ],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn secret_name(&self) -> Option<&str> {
    Some("google")
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["model", "size", "aspect_ratio", "background", "seed"])
  }

  fn price_note(&self) -> String {
    "Estimate unavailable offline; billed per Google Gemini image API pricing".into()
  }

  fn freeze_request(&self, ctx: &ProviderContext<'_>) -> Result<FrozenProviderRequest> {
    let prompt_text = ctx.input("prompt")?.as_text()?.to_string();
    let images: Vec<ImageData> = match ctx.input("images")? {
      Value::List(items) => items
        .iter()
        .map(|v| Ok(v.as_image()?.clone()))
        .collect::<Result<Vec<_>>>()?,
      Value::Image(img) => vec![img.clone()],
      other => {
        return Err(ArtflowError::Other(format!(
          "Expected image list for `images`, got {}",
          other.value_type()
        )));
      }
    };
    freeze_google_request(ctx.node, prompt_text, &images)
  }

  fn dispatch(
    &self,
    req: &FrozenProviderRequest,
    secret: Option<&str>,
  ) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
    dispatch_google_with_base(req, secret, self.transport_base.as_deref())
  }
}

pub struct GoogleProvider {
  explicit_api_key: Option<String>,
}

impl Default for GoogleProvider {
  fn default() -> Self {
    Self {
      explicit_api_key: None,
    }
  }
}

impl GoogleProvider {
  pub fn new() -> Self {
    Self::default()
  }

  pub fn with_api_key(key: String) -> Self {
    Self {
      explicit_api_key: Some(key),
    }
  }
}

impl ProviderAdapter for GoogleProvider {
  fn name(&self) -> &str {
    "google"
  }

  fn dispatch(
    &self,
    req: &FrozenProviderRequest,
  ) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
    dispatch_google(req, self.explicit_api_key.as_deref())
  }
}
