use crate::error::{ArtflowError, Result};
use crate::graph::{
  ExecutionClass, LoaderContext, LoaderNode, NodeDescriptor, NodeOutput, NodePack, NodeRegistry,
  SocketSpec,
};
use crate::value::{AssetData, ImageData, Value, ValueType, canonical_json_bytes, sha256_hex};
use serde_json::json;
use std::path::Path;

pub struct LoadPngNode;

impl LoaderNode for LoadPngNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "core.load_png@1".into(),
      title: "Load PNG".into(),
      category: "Input".into(),
      execution_class: ExecutionClass::Loader,
      inputs: vec![],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["file"])
  }

  fn load(&self, ctx: &LoaderContext<'_>) -> Result<(NodeOutput, String)> {
    let file = ctx.primary_file()?;
    let img = ImageData::decode_png(&file.bytes)?;
    let cov = img.alpha_coverage();
    let (w, h) = (img.width, img.height);
    let out = NodeOutput::single("rgba", Value::Image(img))
      .with_metric("width", json!(w))
      .with_metric("height", json!(h))
      .with_metric("alpha_coverage", json!((cov * 10000.0).round() / 10000.0))
      .with_metric("file_sha256", json!(file.sha256));
    Ok((out, file.sha256.clone()))
  }
}

pub struct LoadTextNode;

impl LoaderNode for LoadTextNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "core.load_text@1".into(),
      title: "Load Text".into(),
      category: "Input".into(),
      execution_class: ExecutionClass::Loader,
      inputs: vec![],
      outputs: vec![SocketSpec::required("text", ValueType::Text)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["file"])
  }

  fn load(&self, ctx: &LoaderContext<'_>) -> Result<(NodeOutput, String)> {
    let file = ctx.primary_file()?;
    let text = String::from_utf8(file.bytes.clone()).map_err(|e| ArtflowError::NodeExecution {
      node: ctx.node_id.into(),
      node_type: "core.load_text@1".into(),
      message: format!("Invalid UTF-8 text: {e}"),
    })?;
    let normalized = text.replace("\r\n", "\n");
    let norm_sha = sha256_hex(normalized.as_bytes());
    let line_count = normalized.lines().count();
    let byte_len = normalized.len();
    let out = NodeOutput::single("text", Value::Text(normalized))
      .with_metric("bytes", json!(byte_len))
      .with_metric("lines", json!(line_count))
      .with_metric("text_sha256", json!(norm_sha));
    Ok((out, norm_sha))
  }
}

pub struct LoadYamlNode;

impl LoaderNode for LoadYamlNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "core.load_yaml@1".into(),
      title: "Load Params (YAML)".into(),
      category: "Input".into(),
      execution_class: ExecutionClass::Loader,
      inputs: vec![],
      outputs: vec![SocketSpec::required("params", ValueType::Params)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["file", "key"])
  }

  fn load(&self, ctx: &LoaderContext<'_>) -> Result<(NodeOutput, String)> {
    let file = ctx.primary_file()?;
    let text = String::from_utf8(file.bytes.clone()).map_err(|e| ArtflowError::NodeExecution {
      node: ctx.node_id.into(),
      node_type: "core.load_yaml@1".into(),
      message: format!("Invalid UTF-8 YAML: {e}"),
    })?;
    let parsed: serde_json::Value =
      serde_yaml_ng::from_str(&text).map_err(|e| ArtflowError::YamlParse {
        path: file.rel.clone().into(),
        message: e.to_string(),
      })?;
    let selected = if let Some(key) = ctx.param("key").and_then(serde_json::Value::as_str) {
      let mut cur = &parsed;
      for part in key.split('.') {
        cur = cur.get(part).ok_or_else(|| ArtflowError::NodeExecution {
          node: ctx.node_id.into(),
          node_type: "core.load_yaml@1".into(),
          message: format!("YAML key `{key}` not found in {}", file.rel),
        })?;
      }
      cur.clone()
    } else {
      parsed
    };
    let canon_bytes = canonical_json_bytes(&selected)?;
    let selected_sha = sha256_hex(&canon_bytes);
    let mut out = NodeOutput::single("params", Value::Params(selected))
      .with_metric("selected_sha256", json!(selected_sha))
      .with_metric("file_sha256", json!(file.sha256));
    if let Some(key) = ctx.param("key").and_then(serde_json::Value::as_str) {
      out = out.with_metric("key", json!(key));
    }
    // Key cache strictly on the selected sub-value so editing one key never invalidates siblings.
    Ok((out, selected_sha))
  }
}

pub struct LoadBytesNode;

fn infer_media_type(ext: &str) -> &'static str {
  match ext.to_ascii_lowercase().as_str() {
    "png" => "image/png",
    "jpg" | "jpeg" => "image/jpeg",
    "webp" => "image/webp",
    "wav" => "audio/wav",
    "mp3" => "audio/mpeg",
    "ogg" => "audio/ogg",
    "glb" => "model/gltf-binary",
    "gltf" => "model/gltf+json",
    "json" => "application/json",
    "wgsl" | "glsl" | "hlsl" | "slang" | "txt" => "text/plain",
    _ => "application/octet-stream",
  }
}

impl LoaderNode for LoadBytesNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "core.load_bytes@1".into(),
      title: "Load Binary Asset".into(),
      category: "Input".into(),
      execution_class: ExecutionClass::Loader,
      inputs: vec![],
      outputs: vec![SocketSpec::required("asset", ValueType::Asset)],
    }
  }

  fn allow_multiple_files(&self) -> bool {
    true
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["file", "files", "media_type", "extension"])
  }

  fn load(&self, ctx: &LoaderContext<'_>) -> Result<(NodeOutput, String)> {
    let file = ctx.primary_file()?;
    let ext = ctx
      .param("extension")
      .and_then(serde_json::Value::as_str)
      .map(str::to_string)
      .or_else(|| {
        Path::new(&file.rel)
          .extension()
          .and_then(|s| s.to_str())
          .map(|s| s.to_ascii_lowercase())
      })
      .unwrap_or_default();
    let media_type = ctx
      .param("media_type")
      .and_then(serde_json::Value::as_str)
      .map(str::to_string)
      .unwrap_or_else(|| infer_media_type(&ext).into());
    let byte_len = file.bytes.len();
    let asset = AssetData::new(media_type.clone(), ext.clone(), file.bytes.clone()).with_metadata(
      json!({
        "source": file.rel,
        "extra_files": ctx.files.len().saturating_sub(1),
      }),
    );
    let mut digest_input = file.sha256.clone();
    for extra in ctx.files.iter().skip(1) {
      digest_input.push(':');
      digest_input.push_str(&extra.sha256);
    }
    let semantic_digest = if ctx.files.len() == 1 {
      file.sha256.clone()
    } else {
      sha256_hex(digest_input.as_bytes())
    };
    let out = NodeOutput::single("asset", Value::Asset(asset))
      .with_metric("bytes", json!(byte_len))
      .with_metric("media_type", json!(media_type))
      .with_metric("extension", json!(ext))
      .with_metric("file_sha256", json!(file.sha256));
    Ok((out, semantic_digest))
  }
}

pub struct CoreLoaderPack;

impl NodePack for CoreLoaderPack {
  fn id(&self) -> &'static str {
    "core-loaders"
  }

  fn register(&self, registry: &mut NodeRegistry) {
    registry.register_loader(LoadPngNode);
    registry.register_loader(LoadTextNode);
    registry.register_loader(LoadYamlNode);
    registry.register_loader(LoadBytesNode);
  }
}
