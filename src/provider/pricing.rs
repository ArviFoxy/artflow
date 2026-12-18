//! Centralized provider model pricing constants and usage/cost estimation helpers.
//!
//! All per-model USD rates live in this single file so pricing numbers are never
//! scattered across provider adapters, CLI commands, or the frontend.
//!
//! Official sources verified on `PRICING_AS_OF`:
//! - Google Gemini Developer API: https://ai.google.dev/gemini-api/docs/pricing.md.txt
//! - OpenAI API: https://developers.openai.com/api/docs/pricing.md

use crate::store::{AttemptOutcome, AttemptRecord};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Date the built-in official rate constants below were verified.
pub const PRICING_AS_OF: &str = "2026-12-18";

/// Standard-tier per-1M-token USD pricing for one image-generation model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelPricing {
  /// Canonical model ID matched exactly or by hyphen-delimited prefix.
  pub model: &'static str,
  /// Text input USD per 1M tokens.
  pub input_text_per_mtok: f64,
  /// Image input USD per 1M tokens.
  pub input_image_per_mtok: f64,
  /// Text and thinking output USD per 1M tokens.
  pub output_text_per_mtok: f64,
  /// Image output USD per 1M tokens.
  pub output_image_per_mtok: f64,
  /// Typical input token count per reference image (for pre-flight estimates).
  pub typical_input_image_tokens: u64,
  /// Typical image output token count at 1K / default size (for pre-flight estimates).
  pub typical_output_image_tokens_1k: u64,
  /// Typical image output token count at 2K size (for pre-flight estimates).
  pub typical_output_image_tokens_2k: u64,
  /// Typical image output token count at 4K size (for pre-flight estimates).
  pub typical_output_image_tokens_4k: u64,
}

/// Single centralized table of standard-tier image model rates (USD per 1M tokens).
pub const MODEL_PRICING: &[ModelPricing] = &[
  // --- Google Gemini Image Models (ai.google.dev/gemini-api/docs/pricing.md.txt) ---
  ModelPricing {
    model: "gemini-nano-banana-3",
    input_text_per_mtok: 1.50,
    input_image_per_mtok: 1.50,
    output_text_per_mtok: 7.50,
    output_image_per_mtok: 30.00,
    typical_input_image_tokens: 560,
    typical_output_image_tokens_1k: 1_120,
    typical_output_image_tokens_2k: 1_680,
    typical_output_image_tokens_4k: 3_780,
  },
  ModelPricing {
    model: "gemini-nano-banana-2.1",
    input_text_per_mtok: 1.50,
    input_image_per_mtok: 1.50,
    output_text_per_mtok: 7.50,
    output_image_per_mtok: 30.00,
    typical_input_image_tokens: 560,
    typical_output_image_tokens_1k: 1_120,
    typical_output_image_tokens_2k: 1_680,
    typical_output_image_tokens_4k: 3_780,
  },
  ModelPricing {
    model: "gemini-3.1-flash-lite-image",
    input_text_per_mtok: 0.25,
    input_image_per_mtok: 0.25,
    output_text_per_mtok: 1.50,
    output_image_per_mtok: 30.00,
    typical_input_image_tokens: 560,
    typical_output_image_tokens_1k: 1_120,
    typical_output_image_tokens_2k: 1_680,
    typical_output_image_tokens_4k: 2_520,
  },
  ModelPricing {
    model: "gemini-3.1-flash-image",
    input_text_per_mtok: 0.50,
    input_image_per_mtok: 0.50,
    output_text_per_mtok: 3.00,
    output_image_per_mtok: 60.00,
    typical_input_image_tokens: 560,
    typical_output_image_tokens_1k: 1_120,
    typical_output_image_tokens_2k: 1_680,
    typical_output_image_tokens_4k: 2_520,
  },
  ModelPricing {
    model: "gemini-3-pro-image",
    input_text_per_mtok: 2.00,
    input_image_per_mtok: 2.00,
    output_text_per_mtok: 12.00,
    output_image_per_mtok: 120.00,
    typical_input_image_tokens: 560,
    typical_output_image_tokens_1k: 1_120,
    typical_output_image_tokens_2k: 1_120,
    typical_output_image_tokens_4k: 2_000,
  },
  ModelPricing {
    model: "gemini-2.5-flash-image",
    input_text_per_mtok: 0.30,
    input_image_per_mtok: 0.30,
    output_text_per_mtok: 2.50,
    output_image_per_mtok: 30.00,
    typical_input_image_tokens: 258,
    typical_output_image_tokens_1k: 1_290,
    typical_output_image_tokens_2k: 1_290,
    typical_output_image_tokens_4k: 1_290,
  },
  // --- OpenAI GPT Image Models (developers.openai.com/api/docs/pricing.md) ---
  ModelPricing {
    model: "gpt-image-2.6-sunburst",
    input_text_per_mtok: 5.00,
    input_image_per_mtok: 8.00,
    output_text_per_mtok: 0.0,
    output_image_per_mtok: 30.00,
    typical_input_image_tokens: 512,
    typical_output_image_tokens_1k: 1_056,
    typical_output_image_tokens_2k: 2_000,
    typical_output_image_tokens_4k: 4_160,
  },
  ModelPricing {
    model: "gpt-image-2.6-flare",
    input_text_per_mtok: 5.00,
    input_image_per_mtok: 8.00,
    output_text_per_mtok: 0.0,
    output_image_per_mtok: 30.00,
    typical_input_image_tokens: 512,
    typical_output_image_tokens_1k: 1_056,
    typical_output_image_tokens_2k: 2_000,
    typical_output_image_tokens_4k: 4_160,
  },
  ModelPricing {
    model: "gpt-image-2.5-sunburst",
    input_text_per_mtok: 5.00,
    input_image_per_mtok: 8.00,
    output_text_per_mtok: 0.0,
    output_image_per_mtok: 30.00,
    typical_input_image_tokens: 512,
    typical_output_image_tokens_1k: 1_056,
    typical_output_image_tokens_2k: 2_000,
    typical_output_image_tokens_4k: 4_160,
  },
  ModelPricing {
    model: "gpt-image-2.5-flare",
    input_text_per_mtok: 5.00,
    input_image_per_mtok: 8.00,
    output_text_per_mtok: 0.0,
    output_image_per_mtok: 30.00,
    typical_input_image_tokens: 512,
    typical_output_image_tokens_1k: 1_056,
    typical_output_image_tokens_2k: 2_000,
    typical_output_image_tokens_4k: 4_160,
  },
  ModelPricing {
    model: "gpt-image-2",
    input_text_per_mtok: 5.00,
    input_image_per_mtok: 8.00,
    output_text_per_mtok: 0.0,
    output_image_per_mtok: 30.00,
    typical_input_image_tokens: 512,
    typical_output_image_tokens_1k: 1_056,
    typical_output_image_tokens_2k: 2_000,
    typical_output_image_tokens_4k: 4_160,
  },
  // Historical OpenAI image models (kept for archived attempts / legacy fixtures).
  ModelPricing {
    model: "gpt-image-1.5",
    input_text_per_mtok: 5.00,
    input_image_per_mtok: 8.00,
    output_text_per_mtok: 0.0,
    output_image_per_mtok: 32.00,
    typical_input_image_tokens: 512,
    typical_output_image_tokens_1k: 1_056,
    typical_output_image_tokens_2k: 1_584,
    typical_output_image_tokens_4k: 4_160,
  },
  ModelPricing {
    model: "gpt-image-1-mini",
    input_text_per_mtok: 2.00,
    input_image_per_mtok: 2.50,
    output_text_per_mtok: 0.0,
    output_image_per_mtok: 8.00,
    typical_input_image_tokens: 512,
    typical_output_image_tokens_1k: 1_056,
    typical_output_image_tokens_2k: 1_584,
    typical_output_image_tokens_4k: 4_160,
  },
  ModelPricing {
    model: "gpt-image-1",
    input_text_per_mtok: 5.00,
    input_image_per_mtok: 10.00,
    output_text_per_mtok: 0.0,
    output_image_per_mtok: 40.00,
    typical_input_image_tokens: 512,
    typical_output_image_tokens_1k: 1_056,
    typical_output_image_tokens_2k: 1_584,
    typical_output_image_tokens_4k: 4_160,
  },
];

/// Exact provider-reported token counts parsed from an API response.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderUsage {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub input_text_tokens: Option<u64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub input_image_tokens: Option<u64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub cached_input_tokens: Option<u64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub output_text_tokens: Option<u64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub output_image_tokens: Option<u64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub thoughts_tokens: Option<u64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub total_tokens: Option<u64>,
}

impl ProviderUsage {
  pub fn is_empty(&self) -> bool {
    self.input_text_tokens.is_none()
      && self.input_image_tokens.is_none()
      && self.cached_input_tokens.is_none()
      && self.output_text_tokens.is_none()
      && self.output_image_tokens.is_none()
      && self.thoughts_tokens.is_none()
      && self.total_tokens.is_none()
  }

  /// Concise single-line human summary of modality token counts.
  pub fn summary_line(&self) -> String {
    let mut parts = Vec::new();
    let in_text = self.input_text_tokens.unwrap_or(0);
    let in_img = self.input_image_tokens.unwrap_or(0);
    if in_text > 0 || in_img > 0 {
      if in_text > 0 && in_img > 0 {
        parts.push(format!("{} in ({in_text} text, {in_img} img)", in_text + in_img));
      } else if in_img > 0 {
        parts.push(format!("{in_img} img in"));
      } else {
        parts.push(format!("{in_text} text in"));
      }
    }
    if let Some(out_img) = self.output_image_tokens
      && out_img > 0
    {
      parts.push(format!("{out_img} img out"));
    }
    let out_text = self.output_text_tokens.unwrap_or(0) + self.thoughts_tokens.unwrap_or(0);
    if out_text > 0 {
      parts.push(format!("{out_text} text/thinking out"));
    }
    if parts.is_empty()
      && let Some(total) = self.total_tokens
    {
      parts.push(format!("{total} total tokens"));
    }
    parts.join(" · ")
  }
}

/// Estimated USD cost derived from `ProviderUsage` (or pre-flight params) and `MODEL_PRICING`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostEstimate {
  pub estimated_usd: f64,
  pub rate_as_of: String,
  pub matched_model: String,
  pub input_text_usd: f64,
  pub input_image_usd: f64,
  pub output_text_usd: f64,
  pub output_image_usd: f64,
}

/// Rolling estimated spend summary computed from archived `AttemptRecord`s.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SpendSummary {
  pub last_1h_usd: f64,
  pub last_1h_calls: usize,
  pub last_24h_usd: f64,
  pub last_24h_calls: usize,
  pub total_usd: f64,
  pub total_calls: usize,
  pub unknown_cost_calls: usize,
  pub maybe_billed_calls: usize,
  pub rate_as_of: String,
}

/// Looks up pricing for `model` by exact match first, then longest hyphen-bounded prefix.
pub fn lookup_model_pricing(model: &str) -> Option<&'static ModelPricing> {
  let trimmed = model.trim().trim_start_matches("models/").to_ascii_lowercase();
  if trimmed.is_empty() {
    return None;
  }
  if let Some(exact) = MODEL_PRICING.iter().find(|p| p.model == trimmed) {
    return Some(exact);
  }
  MODEL_PRICING
    .iter()
    .filter(|p| {
      trimmed
        .strip_prefix(p.model)
        .is_some_and(|rest| rest.starts_with('-') || rest.starts_with('@'))
    })
    .max_by_key(|p| p.model.len())
}

fn round_usd(v: f64) -> f64 {
  (v * 1_000_000.0).round() / 1_000_000.0
}

/// Calculates estimated USD cost from exact provider-reported token counts.
pub fn estimate_cost_from_usage(model: &str, usage: &ProviderUsage) -> Option<CostEstimate> {
  if usage.is_empty() {
    return None;
  }
  let rates = lookup_model_pricing(model)?;
  let input_text_usd =
    (usage.input_text_tokens.unwrap_or(0) as f64 / 1_000_000.0) * rates.input_text_per_mtok;
  let input_image_usd =
    (usage.input_image_tokens.unwrap_or(0) as f64 / 1_000_000.0) * rates.input_image_per_mtok;
  let out_text_tokens = usage.output_text_tokens.unwrap_or(0) + usage.thoughts_tokens.unwrap_or(0);
  let output_text_usd = (out_text_tokens as f64 / 1_000_000.0) * rates.output_text_per_mtok;
  let output_image_usd =
    (usage.output_image_tokens.unwrap_or(0) as f64 / 1_000_000.0) * rates.output_image_per_mtok;
  let estimated_usd = input_text_usd + input_image_usd + output_text_usd + output_image_usd;

  Some(CostEstimate {
    estimated_usd: round_usd(estimated_usd),
    rate_as_of: PRICING_AS_OF.into(),
    matched_model: rates.model.into(),
    input_text_usd: round_usd(input_text_usd),
    input_image_usd: round_usd(input_image_usd),
    output_text_usd: round_usd(output_text_usd),
    output_image_usd: round_usd(output_image_usd),
  })
}

fn preflight_output_image_tokens(
  rates: &ModelPricing,
  params: &BTreeMap<String, serde_json::Value>,
) -> u64 {
  let size = params
    .get("size")
    .and_then(serde_json::Value::as_str)
    .map(|s| s.trim().to_ascii_lowercase());
  let quality = params
    .get("quality")
    .and_then(serde_json::Value::as_str)
    .map(|s| s.trim().to_ascii_lowercase());

  if rates.model.starts_with("gpt-image-") {
    let landscape_or_portrait = size
      .as_deref()
      .is_some_and(|s| s.contains("1536") || s.contains("2048") || s.contains("3840"));
    return match quality.as_deref() {
      Some("low") => {
        if landscape_or_portrait {
          416
        } else {
          272
        }
      }
      Some("high" | "xhigh" | "max") => {
        if landscape_or_portrait {
          6_240
        } else {
          4_160
        }
      }
      _ => {
        if landscape_or_portrait {
          rates.typical_output_image_tokens_2k
        } else {
          rates.typical_output_image_tokens_1k
        }
      }
    };
  }

  match size.as_deref() {
    Some("0.5k" | "512" | "512x512") if rates.model == "gemini-3.1-flash-image" => 747,
    Some("2k" | "2048" | "2048x2048") => rates.typical_output_image_tokens_2k,
    Some("4k" | "4096" | "4096x4096") => rates.typical_output_image_tokens_4k,
    Some("8k" | "8192" | "8192x8192") if rates.model == "gemini-nano-banana-3" => 11_340,
    _ => rates.typical_output_image_tokens_1k,
  }
}

/// Estimates USD cost before dispatching a request using prompt length, input image count, and params.
pub fn estimate_preflight_cost(
  model: &str,
  prompt_bytes: usize,
  input_image_count: usize,
  params: &BTreeMap<String, serde_json::Value>,
) -> Option<CostEstimate> {
  let rates = lookup_model_pricing(model)?;
  let est_text_tokens = ((prompt_bytes as u64).saturating_add(3) / 4).max(1);
  let est_img_in_tokens = (input_image_count as u64) * rates.typical_input_image_tokens;
  let est_img_out_tokens = preflight_output_image_tokens(rates, params);
  let usage = ProviderUsage {
    input_text_tokens: Some(est_text_tokens),
    input_image_tokens: (est_img_in_tokens > 0).then_some(est_img_in_tokens),
    output_image_tokens: Some(est_img_out_tokens),
    total_tokens: Some(est_text_tokens + est_img_in_tokens + est_img_out_tokens),
    ..ProviderUsage::default()
  };
  estimate_cost_from_usage(model, &usage)
}

/// Formats a pre-flight price note for `PrepRecord` and CLI/UI prompts.
pub fn format_preflight_price_note(
  model: &str,
  prompt_bytes: usize,
  input_image_count: usize,
  params: &BTreeMap<String, serde_json::Value>,
) -> String {
  match estimate_preflight_cost(model, prompt_bytes, input_image_count, params) {
    Some(est) => format!(
      "Est. ~{} ({}, rates as of {})",
      format_usd(est.estimated_usd),
      est.matched_model,
      est.rate_as_of
    ),
    None => format!(
      "Pricing unavailable for model `{model}` (rates as of {PRICING_AS_OF}); billed per provider pricing"
    ),
  }
}

/// Formats a USD amount compactly for CLI and UI display.
pub fn format_usd(usd: f64) -> String {
  if usd <= 0.0 {
    "$0.00".into()
  } else if usd >= 1.0 {
    format!("${usd:.2}")
  } else if usd >= 0.01 {
    format!("${usd:.3}")
  } else {
    format!("${usd:.4}")
  }
}

/// Aggregates rolling 1h, 24h, and total estimated spend across archived attempts.
pub fn summarize_spend(attempts: &[AttemptRecord]) -> SpendSummary {
  let now = Utc::now();
  let cutoff_1h = now - Duration::minutes(60);
  let cutoff_24h = now - Duration::hours(24);
  let mut summary = SpendSummary {
    rate_as_of: PRICING_AS_OF.into(),
    ..SpendSummary::default()
  };

  for att in attempts {
    let in_1h = att.dispatched_at >= cutoff_1h;
    let in_24h = att.dispatched_at >= cutoff_24h;
    match att.outcome {
      AttemptOutcome::Succeeded => {
        summary.total_calls += 1;
        if in_24h {
          summary.last_24h_calls += 1;
        }
        if in_1h {
          summary.last_1h_calls += 1;
        }
        if let Some(cost) = &att.cost_estimate {
          summary.total_usd += cost.estimated_usd;
          if in_24h {
            summary.last_24h_usd += cost.estimated_usd;
          }
          if in_1h {
            summary.last_1h_usd += cost.estimated_usd;
          }
        } else {
          summary.unknown_cost_calls += 1;
        }
      }
      AttemptOutcome::Unknown | AttemptOutcome::Dispatched => {
        summary.maybe_billed_calls += 1;
      }
      AttemptOutcome::Rejected | AttemptOutcome::Failed => {}
    }
  }

  summary.last_1h_usd = round_usd(summary.last_1h_usd);
  summary.last_24h_usd = round_usd(summary.last_24h_usd);
  summary.total_usd = round_usd(summary.total_usd);
  summary
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn model_lookup_matches_exact_and_hyphen_bounded_prefixes_without_collisions() {
    assert_eq!(
      lookup_model_pricing("gemini-3-pro-image-preview").map(|p| p.model),
      Some("gemini-3-pro-image")
    );
    assert_eq!(
      lookup_model_pricing("models/gemini-3-pro-image-preview-001").map(|p| p.model),
      Some("gemini-3-pro-image")
    );
    assert_eq!(
      lookup_model_pricing("gemini-3.1-flash-lite-image-preview").map(|p| p.model),
      Some("gemini-3.1-flash-lite-image")
    );
    assert_eq!(
      lookup_model_pricing("gemini-3.1-flash-image-preview").map(|p| p.model),
      Some("gemini-3.1-flash-image")
    );
    assert_eq!(
      lookup_model_pricing("gpt-image-1-mini").map(|p| p.model),
      Some("gpt-image-1-mini")
    );
    assert_eq!(
      lookup_model_pricing("gpt-image-2.6-sunburst").map(|p| p.model),
      Some("gpt-image-2.6-sunburst")
    );
    assert_eq!(lookup_model_pricing("mock-unknown-model"), None);
  }

  #[test]
  fn modality_cost_math_separates_image_output_from_text_and_thinking() {
    let usage = ProviderUsage {
      input_text_tokens: Some(154),
      input_image_tokens: Some(560),
      output_text_tokens: Some(100),
      thoughts_tokens: Some(400),
      output_image_tokens: Some(1_120),
      total_tokens: Some(2_334),
      ..ProviderUsage::default()
    };
    let est = estimate_cost_from_usage("gemini-3-pro-image-preview", &usage).unwrap();
    assert_eq!(est.matched_model, "gemini-3-pro-image");
    // 154/1e6 * $2 = $0.000308
    assert!((est.input_text_usd - 0.000308).abs() < 1e-6);
    // 560/1e6 * $2 = $0.001120
    assert!((est.input_image_usd - 0.001120).abs() < 1e-6);
    // (100+400)/1e6 * $12 = $0.006000
    assert!((est.output_text_usd - 0.006000).abs() < 1e-6);
    // 1120/1e6 * $120 = $0.134400
    assert!((est.output_image_usd - 0.134400).abs() < 1e-6);
    assert!((est.estimated_usd - 0.141828).abs() < 1e-6);
  }

  #[test]
  fn unmapped_model_returns_none_never_zero() {
    let usage = ProviderUsage {
      input_text_tokens: Some(50),
      output_image_tokens: Some(1_120),
      ..ProviderUsage::default()
    };
    assert!(estimate_cost_from_usage("custom-unmapped-model", &usage).is_none());
    assert!(estimate_preflight_cost("custom-unmapped-model", 100, 1, &BTreeMap::new()).is_none());
  }

  #[test]
  fn preflight_estimate_reflects_resolution_and_quality() {
    let mut params = BTreeMap::new();
    let est_1k = estimate_preflight_cost("gemini-nano-banana-3", 200, 1, &params).unwrap();
    params.insert("size".into(), json!("4K"));
    let est_4k = estimate_preflight_cost("gemini-nano-banana-3", 200, 1, &params).unwrap();
    assert!(est_4k.estimated_usd > est_1k.estimated_usd * 2.5);

    let mut oai_low = BTreeMap::new();
    oai_low.insert("quality".into(), json!("low"));
    let mut oai_high = BTreeMap::new();
    oai_high.insert("quality".into(), json!("high"));
    let low = estimate_preflight_cost("gpt-image-2.6-sunburst", 120, 0, &oai_low).unwrap();
    let high = estimate_preflight_cost("gpt-image-2.6-sunburst", 120, 0, &oai_high).unwrap();
    assert!(high.estimated_usd > low.estimated_usd * 10.0);
  }
}
