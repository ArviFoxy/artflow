use crate::error::{ArtflowError, Result};
use crate::graph::{ExecutionClass, NodeDescriptor, ResolvedNode, SocketSpec};
use crate::provider::{
  FrozenProviderRequest, OPENAI_IMAGE_NODE_TYPE, ProviderContext, ProviderDispatchError,
  ProviderNode, ProviderResponse, redact_secret,
};
use crate::value::{ImageData, Value, ValueType, canonical_json_bytes, sha256_hex};
use base64::Engine as _;
use serde_json::json;

const ALLOWED_HOST: &str = "https://api.openai.com";
pub const HUMAN_API_KEY_ENV: &str = "ARTFLOW_HUMAN_OPENAI_KEY";

pub fn endpoint_for_request(has_input_images: bool) -> String {
  if has_input_images {
    format!("{ALLOWED_HOST}/v1/images/edits")
  } else {
    format!("{ALLOWED_HOST}/v1/images/generations")
  }
}

pub fn freeze_openai_request(
  node: &ResolvedNode,
  prompt_text: String,
  input_images: &[ImageData],
) -> Result<FrozenProviderRequest> {
  let model = node
    .params
    .get("model")
    .and_then(serde_json::Value::as_str)
    .ok_or_else(|| ArtflowError::PaidBlocked("An explicit OpenAI image model is required".into()))?
    .to_string();
  if model.is_empty()
    || !model
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
  {
    return Err(ArtflowError::PaidBlocked(format!(
      "Invalid OpenAI model name `{model}`"
    )));
  }

  let endpoint = endpoint_for_request(!input_images.is_empty());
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
    provider: "openai".into(),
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

/// Builds the OpenAI Images API JSON request payload (pure function, fixture-testable).
pub fn build_request_payload(req: &FrozenProviderRequest) -> serde_json::Value {
  let mut body = serde_json::Map::new();
  body.insert("model".into(), json!(req.model));
  body.insert("prompt".into(), json!(req.prompt_text));
  body.insert("n".into(), json!(1));
  body.insert("output_format".into(), json!("png"));
  if let Some(size) = req.params.get("size").and_then(serde_json::Value::as_str) {
    body.insert("size".into(), json!(size));
  }
  if let Some(quality) = req.params.get("quality").and_then(serde_json::Value::as_str) {
    body.insert("quality".into(), json!(quality));
  }
  if let Some(background) = req
    .params
    .get("background")
    .and_then(serde_json::Value::as_str)
  {
    body.insert("background".into(), json!(background));
  }
  if !req.input_pngs.is_empty() {
    let encoded: Vec<serde_json::Value> = req
      .input_pngs
      .iter()
      .map(|png| {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        json!(format!("data:image/png;base64,{b64}"))
      })
      .collect();
    body.insert("image".into(), serde_json::Value::Array(encoded));
  }
  serde_json::Value::Object(body)
}

/// Parses an OpenAI Images API JSON response and extracts the first returned PNG image.
pub fn parse_response_payload(
  raw_bytes: &[u8],
) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
  let parsed: serde_json::Value = serde_json::from_slice(raw_bytes).map_err(|e| {
    ProviderDispatchError::Rejected {
      message: format!("Malformed JSON response from OpenAI API: {e}"),
      raw_response: Some(raw_bytes.to_vec()),
    }
  })?;

  if let Some(err_obj) = parsed.get("error") {
    let msg = err_obj
      .get("message")
      .and_then(serde_json::Value::as_str)
      .unwrap_or("Unknown OpenAI API error");
    return Err(ProviderDispatchError::Rejected {
      message: msg.to_string(),
      raw_response: Some(raw_bytes.to_vec()),
    });
  }

  let data = parsed
    .get("data")
    .and_then(serde_json::Value::as_array)
    .ok_or_else(|| ProviderDispatchError::Rejected {
      message: "OpenAI API returned no image data".into(),
      raw_response: Some(raw_bytes.to_vec()),
    })?;

  for item in data {
    if let Some(b64) = item.get("b64_json").and_then(serde_json::Value::as_str) {
      let png_bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| ProviderDispatchError::Rejected {
          message: format!("Invalid base64 image data in OpenAI response: {e}"),
          raw_response: Some(raw_bytes.to_vec()),
        })?;
      let provider_request_id = parsed
        .get("created")
        .and_then(serde_json::Value::as_i64)
        .map(|n| n.to_string());
      return Ok(ProviderResponse {
        png_bytes,
        raw_response_bytes: raw_bytes.to_vec(),
        provider_request_id,
        returned_model: None,
      });
    }
  }

  Err(ProviderDispatchError::Rejected {
    message: "OpenAI API response contained no b64_json image payload".into(),
    raw_response: Some(raw_bytes.to_vec()),
  })
}

pub fn dispatch_openai(
  req: &FrozenProviderRequest,
  secret: Option<&str>,
) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
  let expected_endpoint = endpoint_for_request(!req.input_pngs.is_empty());
  if req.endpoint != expected_endpoint {
    return Err(ProviderDispatchError::LocalError(format!(
      "Endpoint `{}` is not in the fixed OpenAI allowlist",
      req.endpoint
    )));
  }

  let api_key = match secret {
    Some(k) if !k.trim().is_empty() => k.trim().to_string(),
    _ => std::env::var(HUMAN_API_KEY_ENV).map_err(|_| {
      ProviderDispatchError::LocalError(format!(
        "Missing OpenAI API key. Pass `--secret openai=<file>` (or set `{HUMAN_API_KEY_ENV}`)."
      ))
    })?,
  };

  let payload = build_request_payload(req);
  let agent = ureq::Agent::config_builder()
    .timeout_global(Some(std::time::Duration::from_secs(120)))
    .http_status_as_error(false)
    .build()
    .new_agent();

  let mut response = agent
    .post(&req.endpoint)
    .header("authorization", &format!("Bearer {}", api_key.trim()))
    .header("content-type", "application/json")
    .send_json(&payload)
    .map_err(|e| ProviderDispatchError::UnknownOutcome {
      message: redact_secret(
        &format!("Transport error after dispatch (never auto-retried): {e}"),
        Some(&api_key),
      ),
    })?;

  let status = response.status().as_u16();
  let raw_bytes = response
    .body_mut()
    .read_to_vec()
    .map_err(|e| ProviderDispatchError::UnknownOutcome {
      message: redact_secret(
        &format!("Failed reading OpenAI response body after HTTP {status}: {e}"),
        Some(&api_key),
      ),
    })?;

  if !(200..300).contains(&status) {
    let preview = String::from_utf8_lossy(&raw_bytes);
    let snippet: String = preview.chars().take(600).collect();
    return Err(ProviderDispatchError::Rejected {
      message: redact_secret(
        &format!("OpenAI API HTTP {status}: {snippet}"),
        Some(&api_key),
      ),
      raw_response: Some(raw_bytes),
    });
  }

  parse_response_payload(&raw_bytes)
}

pub struct OpenAiImageNode;

impl ProviderNode for OpenAiImageNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: OPENAI_IMAGE_NODE_TYPE.into(),
      title: "OpenAI Image Generation (Paid)".into(),
      category: "Provider".into(),
      execution_class: ExecutionClass::Provider,
      inputs: vec![
        SocketSpec::required("prompt", ValueType::Text),
        SocketSpec::optional("images", ValueType::List(Box::new(ValueType::Image))),
      ],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn secret_name(&self) -> Option<&str> {
    Some("openai")
  }

  fn price_note(&self) -> String {
    "Estimate unavailable offline; billed per OpenAI Images API pricing".into()
  }

  fn freeze_request(&self, ctx: &ProviderContext<'_>) -> Result<FrozenProviderRequest> {
    let prompt_text = ctx.input("prompt")?.as_text()?.to_string();
    let images: Vec<ImageData> = match ctx.inputs.get("images") {
      None => Vec::new(),
      Some(Value::List(items)) => items
        .iter()
        .map(|v| Ok(v.as_image()?.clone()))
        .collect::<Result<Vec<_>>>()?,
      Some(Value::Image(img)) => vec![img.clone()],
      Some(other) => {
        return Err(ArtflowError::Other(format!(
          "Expected image list for `images`, got {}",
          other.value_type()
        )));
      }
    };
    freeze_openai_request(ctx.node, prompt_text, &images)
  }

  fn dispatch(
    &self,
    req: &FrozenProviderRequest,
    secret: Option<&str>,
  ) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
    dispatch_openai(req, secret)
  }
}
