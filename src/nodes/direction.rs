use crate::{
  ArtflowError, ExecutionClass, LocalNode, NodeContext, NodeDescriptor, NodeOutput, NodePack,
  NodeRegistry, Result, SocketSpec, Value, ValueType,
};

pub struct Direction3;

/// Right-handed coordinates. Azimuth turns from +X toward +Y in the XY
/// plane. Elevation tilts out of that plane toward +Z. Both are degrees.
pub fn unit_direction(azimuth: f64, elevation: f64) -> Result<[f32; 3]> {
  if !azimuth.is_finite() || !(-90.0..=90.0).contains(&elevation) {
    return Err(ArtflowError::Other(
      "Expected finite azimuth and elevation between -90 and 90 degrees".into(),
    ));
  }
  if elevation.abs() == 90.0 {
    return Ok([0.0, 0.0, elevation.signum() as f32]);
  }
  let az = (azimuth.rem_euclid(360.0) as f32).to_radians();
  let el = (elevation as f32).to_radians();
  Ok([az.cos() * el.cos(), az.sin() * el.cos(), el.sin()])
}

impl LocalNode for Direction3 {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "math.direction3@1".into(),
      title: "3D Direction".into(),
      category: "Math".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![],
      outputs: vec![SocketSpec::required(
        "direction",
        ValueType::Struct("direction3".into()),
      )],
    }
  }

  fn live_preview(&self) -> bool {
    true
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["azimuth", "elevation"])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let direction = unit_direction(
      ctx.param_f64("azimuth", 0.0)?,
      ctx.param_f64("elevation", 0.0)?,
    )?;
    Ok(NodeOutput::single(
      "direction",
      Value::Struct {
        type_name: "direction3".into(),
        json: serde_json::json!(direction),
        payload: Vec::new(),
      },
    ))
  }
}

pub struct ScalarNode;

impl LocalNode for ScalarNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "math.scalar@1".into(),
      title: "Scalar".into(),
      category: "Math".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![],
      outputs: vec![SocketSpec::required("value", ValueType::Scalar)],
    }
  }

  fn live_preview(&self) -> bool {
    true
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["value", "min", "max", "step", "unit"])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let value = ctx.param_f64("value", 0.0)?;
    if let Some(min) = ctx.param("min").and_then(serde_json::Value::as_f64)
      && value < min
    {
      return Err(ArtflowError::Other(format!(
        "Scalar value {value} is below min {min}"
      )));
    }
    if let Some(max) = ctx.param("max").and_then(serde_json::Value::as_f64)
      && value > max
    {
      return Err(ArtflowError::Other(format!(
        "Scalar value {value} exceeds max {max}"
      )));
    }
    Ok(NodeOutput::single("value", Value::Scalar(value)))
  }
}

pub struct MathPack;

impl NodePack for MathPack {
  fn id(&self) -> &'static str {
    "math"
  }

  fn register(&self, registry: &mut NodeRegistry) {
    registry.register_local(Direction3);
    registry.register_local(ScalarNode);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn axes_wraparound_poles_and_oblique_angles() {
    for (az, el, expected) in [
      (0., 0., [1., 0., 0.]),
      (90., 0., [0., 1., 0.]),
      (540., 0., [-1., 0., 0.]),
      (-90., 0., [0., -1., 0.]),
      (15., 90., [0., 0., 1.]),
      (77., -90., [0., 0., -1.]),
      (45., 45., [0.5, 0.5, std::f32::consts::FRAC_1_SQRT_2]),
    ] {
      let v = unit_direction(az, el).unwrap();
      for i in 0..3 {
        assert!((v[i] - expected[i]).abs() < 1e-6);
      }
      assert!((v.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-6);
    }
    assert!(unit_direction(0., 91.).is_err());
    assert!(unit_direction(f64::NAN, 0.).is_err());
  }
}
