use crate::error::{ArtflowError, Result};
use crate::provider::{
  FrozenProviderRequest, ProviderAdapter, ProviderDispatchError, ProviderResponse,
};
use base64::Engine as _;
use serde_json::json;

const ALLOWED_HOST: &str = "https://generativelanguage.googleapis.com";
/// Human-only environment variable (deliberately NOT the generic GEMINI_API_KEY
/// that agent harnesses may inherit, so agent shells stay isolated from billing).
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

  let mut generation_config = serde_json::Map::new();
  generation_config.insert("responseModalities".into(), json!(["IMAGE"]));
  if !image_config.is_empty() {
    generation_config.insert("imageConfig".into(), serde_json::Value::Object(image_config));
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
      message: sanitize_error(msg),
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

fn sanitize_error(raw: &str) -> String {
  // Never echo potential bearer/API key fragments.
  if let Ok(key) = std::env::var(HUMAN_API_KEY_ENV)
    && !key.is_empty()
  {
    return raw.replace(&key, "[REDACTED]");
  }
  raw.to_string()
}

pub struct GoogleProvider;

impl ProviderAdapter for GoogleProvider {
  fn name(&self) -> &str {
    "google"
  }

  fn dispatch(
    &self,
    req: &FrozenProviderRequest,
  ) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
    if !req.endpoint.starts_with(ALLOWED_HOST) {
      return Err(ProviderDispatchError::LocalError(format!(
        "Endpoint `{}` is not in the fixed Google allowlist",
        req.endpoint
      )));
    }
    let api_key = std::env::var(HUMAN_API_KEY_ENV)
      .ok()
      .filter(|k| !k.trim().is_empty())
      .ok_or_else(|| {
        ProviderDispatchError::LocalError(format!(
          "Missing human-only credential `{HUMAN_API_KEY_ENV}`. Set it only in your interactive terminal session."
        ))
      })?;

    let payload = build_request_payload(req);
    let config = ureq::Agent::config_builder()
      .max_redirects(0)
      .http_status_as_error(false)
      .timeout_global(Some(std::time::Duration::from_secs(120)))
      .build();
    let agent: ureq::Agent = config.into();

    let resp = agent
      .post(&req.endpoint)
      .header("x-goog-api-key", &api_key)
      .header("content-type", "application/json")
      .send_json(&payload)
      .map_err(|e| ProviderDispatchError::UnknownOutcome {
        message: sanitize_error(&format!("Transport error after dispatch: {e}")),
      })?;

    let status = resp.status().as_u16();
    let raw_bytes = resp
      .into_body()
      .read_to_vec()
      .map_err(|e| ProviderDispatchError::UnknownOutcome {
        message: sanitize_error(&format!("Failed reading response body (HTTP {status}): {e}")),
      })?;

    if !(200..300).contains(&status) {
      let parsed_msg = serde_json::from_slice::<serde_json::Value>(&raw_bytes)
        .ok()
        .and_then(|v| {
          v.get("error")
            .and_then(|e| e.get("message"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
        })
        .unwrap_or_else(|| format!("HTTP {status}"));
      return Err(ProviderDispatchError::Rejected {
        message: sanitize_error(&format!("Google API HTTP {status}: {parsed_msg}")),
        raw_response: Some(raw_bytes),
      });
    }

    parse_response_payload(&raw_bytes)
  }
}
