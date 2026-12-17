use crate::{
  ArtflowError, ExecutionClass, LocalNode, NodeContext, NodeDescriptor, NodeOutput, NodePack,
  NodeRegistry, Result, SocketSpec, Value, ValueType,
};
use serde_json::Value as JsonValue;

fn deep_merge(base: &mut JsonValue, overlay: &JsonValue) {
  match (base, overlay) {
    (JsonValue::Object(dst), JsonValue::Object(src)) => {
      for (k, v) in src {
        if let Some(existing) = dst.get_mut(k) {
          deep_merge(existing, v);
        } else {
          dst.insert(k.clone(), v.clone());
        }
      }
    }
    (dst, src) => {
      *dst = src.clone();
    }
  }
}

pub struct ParamsMergeNode;

impl LocalNode for ParamsMergeNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "params.merge@1".into(),
      title: "Merge Params".into(),
      category: "Params".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![SocketSpec::required(
        "items",
        ValueType::List(Box::new(ValueType::Params)),
      )],
      outputs: vec![SocketSpec::required("params", ValueType::Params)],
    }
  }

  fn live_preview(&self) -> bool {
    true
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&[])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let items = ctx.input("items")?.as_list()?;
    if items.is_empty() {
      return Ok(NodeOutput::single("params", Value::Params(JsonValue::Object(Default::default()))));
    }
    let mut merged = items[0].as_params()?.clone();
    for item in &items[1..] {
      deep_merge(&mut merged, item.as_params()?);
    }
    Ok(NodeOutput::single("params", Value::Params(merged)))
  }
}

pub struct ParamsPickNode;

impl LocalNode for ParamsPickNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "params.pick@1".into(),
      title: "Pick Param".into(),
      category: "Params".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![SocketSpec::required("params", ValueType::Params)],
      outputs: vec![SocketSpec::required("params", ValueType::Params)],
    }
  }

  fn live_preview(&self) -> bool {
    true
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["key"])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let root = ctx.input("params")?.as_params()?;
    let key = ctx.param_str("key")?;
    let mut cur = root;
    for part in key.split('.') {
      cur = cur.get(part).ok_or_else(|| ArtflowError::NodeExecution {
        node: ctx.node_id.into(),
        node_type: "params.pick@1".into(),
        message: format!("Param key `{key}` not found"),
      })?;
    }
    Ok(NodeOutput::single("params", Value::Params(cur.clone())))
  }
}

pub struct ParamsPack;

impl NodePack for ParamsPack {
  fn id(&self) -> &'static str {
    "params"
  }

  fn register(&self, registry: &mut NodeRegistry) {
    registry.register_local(ParamsMergeNode);
    registry.register_local(ParamsPickNode);
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;
  use std::collections::BTreeMap;

  #[test]
  fn merge_deeply_overlays_objects_and_pick_extracts_nested_key() {
    let merge_in = BTreeMap::from([(
      "items".into(),
      Value::List(vec![
        Value::Params(json!({ "lighting": { "gloss": 0.4, "rim": 0.2 }, "scale": 1.0 })),
        Value::Params(json!({ "lighting": { "gloss": 0.8 } })),
      ]),
    )]);
    let merged = ParamsMergeNode
      .execute(&NodeContext {
        node_id: "m",
        inputs: &merge_in,
        params: &BTreeMap::new(),
      })
      .unwrap();
    let val = merged.values["params"].as_params().unwrap();
    assert_eq!(val["lighting"]["gloss"], json!(0.8));
    assert_eq!(val["lighting"]["rim"], json!(0.2));
    assert_eq!(val["scale"], json!(1.0));

    let pick_in = BTreeMap::from([("params".into(), merged.values["params"].clone())]);
    let picked = ParamsPickNode
      .execute(&NodeContext {
        node_id: "p",
        inputs: &pick_in,
        params: &BTreeMap::from([("key".into(), json!("lighting.rim"))]),
      })
      .unwrap();
    assert_eq!(picked.values["params"].as_params().unwrap(), &json!(0.2));
  }
}
