use crate::{
  ArtflowError, ExecutionClass, LocalNode, NodeContext, NodeDescriptor, NodeOutput, Result,
  SocketSpec, Value, ValueType,
};

pub struct FormatString;

fn valid_name(name: &str) -> bool {
  !name.is_empty()
    && name != "template"
    && name
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl LocalNode for FormatString {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "text.format@1".into(),
      title: "Format String".into(),
      category: "Text".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![SocketSpec::required("template", ValueType::Text)],
      outputs: vec![SocketSpec::required("text", ValueType::Text)],
    }
  }

  fn accepts_named_input(&self, name: &str, ty: &ValueType) -> bool {
    valid_name(name)
      && (matches!(ty, ValueType::Text | ValueType::Scalar)
        || matches!(ty,ValueType::Struct(kind) if kind=="yaml"))
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let error = |message: String| ArtflowError::NodeExecution {
      node: ctx.node_id.into(),
      node_type: "text.format@1".into(),
      message,
    };
    // Scan only the original template. Braces in substituted text are literal.
    let mut rest = ctx.input("template")?.as_text()?;
    let mut text = String::with_capacity(rest.len());
    while let Some((prefix, tail)) = rest.split_once("{{") {
      if prefix.contains("}}") {
        return Err(error("Unexpected closing braces".into()));
      }
      text.push_str(prefix);
      let (field, after) = tail
        .split_once("}}")
        .ok_or_else(|| error("Unclosed placeholder".into()))?;
      let name = field.trim();
      if !valid_name(name) {
        return Err(error(format!("Invalid placeholder name '{name}'")));
      }
      match ctx
        .inputs
        .get(name)
        .ok_or_else(|| error(format!("No input connected for '{{{{{name}}}}}'")))?
      {
        Value::Text(s) => text.push_str(s.trim()),
        Value::Scalar(v) => text.push_str(&v.to_string()),
        Value::Struct {
          type_name, json, ..
        } if type_name == "yaml" => match json {
          serde_json::Value::String(s) => text.push_str(s),
          serde_json::Value::Number(_) | serde_json::Value::Bool(_) => {
            text.push_str(&json.to_string())
          }
          _ => return Err(error(format!("Select a scalar YAML value for '{name}'"))),
        },
        _ => return Err(error(format!("Cannot format input '{name}' as text"))),
      }
      rest = after;
    }
    if rest.contains("}}") {
      return Err(error("Unexpected closing braces".into()));
    }
    text.push_str(rest);
    Ok(NodeOutput::single("text", Value::Text(text)))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::BTreeMap;

  fn render(template: &str) -> Result<String> {
    let inputs = BTreeMap::from([
      ("template".into(), Value::Text(template.into())),
      ("label".into(), Value::Text("  {{color}}  ".into())),
      (
        "color".into(),
        Value::Struct {
          type_name: "yaml".into(),
          json: "#123456".into(),
          payload: vec![],
        },
      ),
      ("scale".into(), Value::Scalar(1.5)),
    ]);
    let result = FormatString.execute(&NodeContext {
      node_id: "test",
      inputs: &inputs,
      params: &BTreeMap::new(),
    })?;
    Ok(result.values["text"].as_text()?.to_string())
  }

  #[test]
  fn named_substitutions_are_literal_repeatable_and_typed() {
    assert_eq!(
      render("{{ label }} {{color}}/{{color}} {{scale}}").unwrap(),
      "{{color}} #123456/#123456 1.5"
    );
  }

  #[test]
  fn rejects_missing_and_malformed_fields() {
    for template in [
      "{{unknown}}",
      "{{ }}",
      "{{color",
      "color}}",
      "{{template}}",
      "{{{color}}}",
    ] {
      assert!(render(template).is_err(), "{template}");
    }
  }
}
