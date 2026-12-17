use artflow::nodes::image_ops::parse_hex_rgb;
use artflow::{
  AlphaMode, ColorSpace, ExecutionClass, ImageData, LocalNode, NodeContext, NodeDescriptor,
  NodeOutput, NodePack, NodeRegistry, NodeUiBundle, Result, SocketSpec, UiAsset, Value, ValueType,
};
use serde_json::json;

/// Example custom node that generates a tinted geometric emblem badge purely from typed inputs.
struct TintBadgeNode;

impl LocalNode for TintBadgeNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "demo.tint_badge@1".into(),
      title: "Tint Badge".into(),
      category: "Demo".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![SocketSpec::required("color", ValueType::Params)],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let hex = ctx
      .input("color")?
      .as_params()?
      .as_str()
      .unwrap_or("#4a90d9");
    let rgb = parse_hex_rgb(hex)?;
    let size = ctx
      .param("size")
      .and_then(serde_json::Value::as_u64)
      .unwrap_or(64)
      .clamp(8, 512) as u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let center = (size as f32 - 1.0) * 0.5;
    let radius = size as f32 * 0.42;
    for y in 0..size {
      for x in 0..size {
        let dx = x as f32 - center;
        let dy = y as f32 - center;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist <= radius {
          let shade = (1.0 - (dist / radius) * 0.25).clamp(0.0, 1.0);
          let off = ((y * size + x) * 4) as usize;
          rgba[off] = (rgb[0] as f32 * shade) as u8;
          rgba[off + 1] = (rgb[1] as f32 * shade) as u8;
          rgba[off + 2] = (rgb[2] as f32 * shade) as u8;
          rgba[off + 3] = 255;
        }
      }
    }
    let img = ImageData::new(size, size, ColorSpace::Srgb, AlphaMode::Straight, rgba)?;
    Ok(
      NodeOutput::single("rgba", Value::Image(img))
        .with_metric("size", json!(size))
        .with_metric("tint", json!(hex)),
    )
  }
}

const DEMO_UI_JS: &str = r#"
export function register(api) {
  api.registerNodeUi('demo.tint_badge@1', {
    cardSize: ({ hasImage }) => ({ w: 220, thumbH: hasImage ? 140 : 0 }),
  });
}
"#;

struct DemoPack;

impl NodePack for DemoPack {
  fn id(&self) -> &'static str {
    "demo"
  }

  fn register(&self, registry: &mut NodeRegistry) {
    registry.register_local(TintBadgeNode);
  }

  fn ui_bundle(&self) -> Option<NodeUiBundle> {
    Some(NodeUiBundle {
      id: "demo".into(),
      entry_js: UiAsset::Embedded(DEMO_UI_JS),
      styles_css: None,
    })
  }
}

fn main() {
  let mut registry = artflow::default_registry();
  registry.register_pack(DemoPack);
  if let Err(err) = artflow::run_cli(registry) {
    eprintln!("artflow error: {err}");
    std::process::exit(1);
  }
}
