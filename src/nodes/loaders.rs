use crate::error::{ArtflowError, Result};
use crate::graph::{
  ExecutionClass, LocalNode, NodeContext, NodeDescriptor, NodeOutput, NodeRegistry, ResolvedNode,
  SocketSpec, check_not_lfs_pointer,
};
use crate::value::{ImageData, Value, ValueType, sha256_hex};
use serde_json::json;
use std::fs;

pub fn register_loader_descriptors(registry: &mut NodeRegistry) {
  registry.register_builtin_descriptor(NodeDescriptor {
    type_id: "core.load_png@1".into(),
    title: "Load PNG".into(),
    category: "Input".into(),
    execution_class: ExecutionClass::Loader,
    inputs: vec![],
    outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
  });
  registry.register_builtin_descriptor(NodeDescriptor {
    type_id: "core.load_text@1".into(),
    title: "Load Text".into(),
    category: "Input".into(),
    execution_class: ExecutionClass::Loader,
    inputs: vec![],
    outputs: vec![SocketSpec::required("text", ValueType::Text)],
  });
  registry.register_builtin_descriptor(NodeDescriptor {
    type_id: "core.load_yaml@1".into(),
    title: "Load YAML".into(),
    category: "Input".into(),
    execution_class: ExecutionClass::Loader,
    inputs: vec![],
    outputs: vec![SocketSpec::required("data", ValueType::Struct("yaml".into()))],
  });
}

/// Engine-only execution of built-in loader nodes.
/// Custom host nodes cannot access disk; only this path reads validated files inside source_roots.
pub(crate) fn execute_loader(node: &ResolvedNode) -> Result<(NodeOutput, String)> {
  let path = node.resolved_file.as_ref().ok_or_else(|| {
    ArtflowError::Other(format!("Loader node `{}` has no resolved file", node.id))
  })?;
  let raw_bytes = fs::read(path).map_err(|e| ArtflowError::io(path, e))?;
  check_not_lfs_pointer(path, &raw_bytes)?;
  let file_sha256 = sha256_hex(&raw_bytes);

  match node.uses.as_str() {
    "core.load_png@1" => {
      let img = ImageData::decode_png(&raw_bytes)?;
      let cov = img.alpha_coverage();
      let (w, h) = (img.width, img.height);
      let out = NodeOutput::single("rgba", Value::Image(img))
        .with_metric("width", json!(w))
        .with_metric("height", json!(h))
        .with_metric("alpha_coverage", json!((cov * 10000.0).round() / 10000.0))
        .with_metric("file_sha256", json!(file_sha256));
      Ok((out, file_sha256))
    }
    "core.load_text@1" => {
      let text = String::from_utf8(raw_bytes).map_err(|e| {
        ArtflowError::NodeExecution {
          node: node.id.clone(),
          node_type: node.uses.clone(),
          message: format!("Invalid UTF-8 text: {e}"),
        }
      })?;
      // Normalize CRLF -> LF for deterministic cross-platform text hashing.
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
    "core.load_yaml@1" => {
      let text = String::from_utf8(raw_bytes).map_err(|e| {
        ArtflowError::NodeExecution {
          node: node.id.clone(),
          node_type: node.uses.clone(),
          message: format!("Invalid UTF-8 YAML: {e}"),
        }
      })?;
      let parsed: serde_json::Value =
        serde_yaml_ng::from_str(&text).map_err(|e| ArtflowError::YamlParse {
          path: path.clone(),
          message: e.to_string(),
        })?;
      let selected = if let Some(key) = node.params.get("key").and_then(serde_json::Value::as_str) {
        let mut cur = &parsed;
        for part in key.split('.') {
          cur = cur.get(part).ok_or_else(|| ArtflowError::NodeExecution {
            node: node.id.clone(),
            node_type: node.uses.clone(),
            message: format!("YAML key `{key}` not found in {}", path.display()),
          })?;
        }
        cur.clone()
      } else {
        parsed
      };
      let canon_bytes = crate::value::canonical_json_bytes(&selected)?;
      let selected_sha = sha256_hex(&canon_bytes);
      let mut out = NodeOutput::single(
        "data",
        Value::Struct {
          type_name: "yaml".into(),
          json: selected,
          payload: Vec::new(),
        },
      )
      .with_metric("selected_sha256", json!(selected_sha))
      .with_metric("file_sha256", json!(file_sha256));
      if let Some(key) = node.params.get("key").and_then(serde_json::Value::as_str) {
        out = out.with_metric("key", json!(key));
      }
      Ok((out, selected_sha))
    }
    other => Err(ArtflowError::Other(format!("Unknown loader node `{other}`"))),
  }
}

pub struct TextConcatNode;

impl LocalNode for TextConcatNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "text.concat@1".into(),
      title: "Concat Text".into(),
      category: "Text".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![SocketSpec::required(
        "parts",
        ValueType::List(Box::new(ValueType::Text)),
      )],
      outputs: vec![SocketSpec::required("text", ValueType::Text)],
    }
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let sep = ctx
      .param("separator")
      .and_then(serde_json::Value::as_str)
      .unwrap_or("\n\n");
    let list = ctx.input("parts")?.as_list()?;
    let mut joined = String::new();
    for (i, item) in list.iter().enumerate() {
      let s = item.as_text()?.trim();
      if i > 0 && !s.is_empty() && !joined.is_empty() {
        joined.push_str(sep);
      }
      joined.push_str(s);
    }
    let bytes = joined.len();
    Ok(
      NodeOutput::single("text", Value::Text(joined))
        .with_metric("parts", json!(list.len()))
        .with_metric("bytes", json!(bytes)),
    )
  }
}
