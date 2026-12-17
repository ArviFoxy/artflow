use crate::nodes::image_ops::parse_hex_rgb;
use crate::{
  ArtflowError, ExecutionClass, LocalNode, NodeContext, NodeDescriptor, NodeOutput, NodePack,
  NodeRegistry, Result, SocketSpec, Value, ValueType,
};
use serde_json::json;

fn srgb_to_linear(c: f64) -> f64 {
  if c <= 0.04045 {
    c / 12.92
  } else {
    ((c + 0.055) / 1.055).powf(2.4)
  }
}

fn linear_to_srgb(c: f64) -> f64 {
  let c = c.clamp(0.0, 1.0);
  if c <= 0.0031308 {
    12.92 * c
  } else {
    1.055 * c.powf(1.0 / 2.4) - 0.055
  }
}

/// Converts sRGB `[0..255]` to OKLab `[L, a, b]`.
pub fn rgb_to_oklab(rgb: [u8; 3]) -> [f64; 3] {
  let r = srgb_to_linear(rgb[0] as f64 / 255.0);
  let g = srgb_to_linear(rgb[1] as f64 / 255.0);
  let b = srgb_to_linear(rgb[2] as f64 / 255.0);

  let l = 0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b;
  let m = 0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b;
  let s = 0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b;

  let l_ = l.cbrt();
  let m_ = m.cbrt();
  let s_ = s.cbrt();

  [
    0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
    1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
    0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
  ]
}

fn oklab_to_linear_rgb(lab: [f64; 3]) -> [f64; 3] {
  let [l, a, b] = lab;
  let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
  let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
  let s_ = l - 0.0894841775 * a - 1.2914855480 * b;

  let l3 = l_ * l_ * l_;
  let m3 = m_ * m_ * m_;
  let s3 = s_ * s_ * s_;

  [
    4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
    -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
    -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3,
  ]
}

fn in_srgb_gamut(lin: [f64; 3]) -> bool {
  lin.iter().all(|&c| (-1e-6..=1.0 + 1e-6).contains(&c))
}

/// Converts OKLCH `[L, C, H_deg]` to gamut-mapped sRGB `[0..255]` via chroma bisection.
pub fn oklch_to_rgb(l: f64, c: f64, h_deg: f64) -> [u8; 3] {
  let l = l.clamp(0.0, 1.0);
  let c = c.max(0.0);
  let h = h_deg.rem_euclid(360.0).to_radians();
  let (sin_h, cos_h) = h.sin_cos();

  let try_c = |chroma: f64| oklab_to_linear_rgb([l, chroma * cos_h, chroma * sin_h]);
  let mut lin = try_c(c);
  if !in_srgb_gamut(lin) {
    let mut lo = 0.0_f64;
    let mut hi = c;
    for _ in 0..24 {
      let mid = 0.5 * (lo + hi);
      if in_srgb_gamut(try_c(mid)) {
        lo = mid;
      } else {
        hi = mid;
      }
    }
    lin = try_c(lo);
  }
  [
    (linear_to_srgb(lin[0]) * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
    (linear_to_srgb(lin[1]) * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
    (linear_to_srgb(lin[2]) * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
  ]
}

pub fn format_hex_rgb(rgb: [u8; 3]) -> String {
  format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

pub struct ColorValueNode;

impl LocalNode for ColorValueNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "color.value@1".into(),
      title: "Color".into(),
      category: "Color".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![],
      outputs: vec![SocketSpec::required("color", ValueType::Params)],
    }
  }

  fn live_preview(&self) -> bool {
    true
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["color"])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let raw = ctx.param_str("color")?;
    let rgb = parse_hex_rgb(raw)?;
    let hex = format_hex_rgb(rgb);
    Ok(NodeOutput::single("color", Value::Params(json!(hex))))
  }
}

pub struct ColorMixNode;

impl LocalNode for ColorMixNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "color.mix@1".into(),
      title: "Mix / Shift Color (OKLCH)".into(),
      category: "Color".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![
        SocketSpec::required("a", ValueType::Params),
        SocketSpec::optional("b", ValueType::Params),
      ],
      outputs: vec![SocketSpec::required("color", ValueType::Params)],
    }
  }

  fn live_preview(&self) -> bool {
    true
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["factor", "lightness_delta", "chroma_scale", "hue_shift"])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let a_hex = ctx
      .input("a")?
      .as_params()?
      .as_str()
      .ok_or_else(|| ArtflowError::Other("Expected hex string on `a`".into()))?;
    let a_lab = rgb_to_oklab(parse_hex_rgb(a_hex)?);

    let mixed_lab = if let Some(b_val) = ctx.inputs.get("b") {
      let b_hex = b_val
        .as_params()?
        .as_str()
        .ok_or_else(|| ArtflowError::Other("Expected hex string on `b`".into()))?;
      let b_lab = rgb_to_oklab(parse_hex_rgb(b_hex)?);
      let t = ctx.param_f64("factor", 0.5)?.clamp(0.0, 1.0);
      [
        a_lab[0] + (b_lab[0] - a_lab[0]) * t,
        a_lab[1] + (b_lab[1] - a_lab[1]) * t,
        a_lab[2] + (b_lab[2] - a_lab[2]) * t,
      ]
    } else {
      a_lab
    };

    let l_delta = ctx.param_f64("lightness_delta", 0.0)?;
    let c_scale = ctx.param_f64("chroma_scale", 1.0)?.max(0.0);
    let h_shift = ctx.param_f64("hue_shift", 0.0)?;

    let l = (mixed_lab[0] + l_delta).clamp(0.0, 1.0);
    let c = (mixed_lab[1].hypot(mixed_lab[2]) * c_scale).max(0.0);
    let h = mixed_lab[2].atan2(mixed_lab[1]).to_degrees() + h_shift;
    let hex = format_hex_rgb(oklch_to_rgb(l, c, h));
    Ok(NodeOutput::single("color", Value::Params(json!(hex))))
  }
}

pub struct ColorPack;

impl NodePack for ColorPack {
  fn id(&self) -> &'static str {
    "color"
  }

  fn register(&self, registry: &mut NodeRegistry) {
    registry.register_local(ColorValueNode);
    registry.register_local(ColorMixNode);
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::BTreeMap;

  #[test]
  fn oklch_roundtrip_and_mix_are_accurate() {
    for hex in ["#ff6b35", "#2b5972", "#ffffff", "#000000", "#8ce5c5"] {
      let rgb = parse_hex_rgb(hex).unwrap();
      let lab = rgb_to_oklab(rgb);
      let c = lab[1].hypot(lab[2]);
      let h = lab[2].atan2(lab[1]).to_degrees();
      let back = oklch_to_rgb(lab[0], c, h);
      for i in 0..3 {
        assert!(rgb[i].abs_diff(back[i]) <= 1, "{hex}: {rgb:?} vs {back:?}");
      }
    }

    let inputs = BTreeMap::from([
      ("a".into(), Value::Params(json!("#000000"))),
      ("b".into(), Value::Params(json!("#ffffff"))),
    ]);
    let out = ColorMixNode
      .execute(&NodeContext {
        node_id: "mix",
        inputs: &inputs,
        params: &BTreeMap::from([("factor".into(), json!(0.5))]),
      })
      .unwrap();
    let mid = parse_hex_rgb(out.values["color"].as_params().unwrap().as_str().unwrap()).unwrap();
    assert!(mid[0].abs_diff(mid[1]) <= 1 && mid[1].abs_diff(mid[2]) <= 1);
    assert!(mid[0] > 80 && mid[0] < 130);
  }
}
