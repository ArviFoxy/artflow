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
    let optional = match ctx.params.get("optional") {
      None => &[][..],
      Some(serde_json::Value::Array(names))
        if names.iter().all(|v| v.as_str().is_some_and(valid_name)) => names.as_slice(),
      _ => return Err(error("Expected a list of optional placeholder names".into())),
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
      let value = ctx.inputs.get(name);
      if optional.iter().any(|field| field == name)
        && (value.is_none() || matches!(value, Some(Value::Text(s)) if s.trim().is_empty()))
      {
        // An omitted paragraph must leave the original prompt bytes unchanged.
        rest = if text.is_empty() || text.ends_with("\n\n") {
          after.strip_prefix("\n\n").unwrap_or(after)
        } else {
          after
        };
        continue;
      }
      match value.ok_or_else(|| error(format!("No input connected for '{{{{{name}}}}}'")))?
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
      ("empty".into(), Value::Text("  ".into())),
      ("scale".into(), Value::Scalar(1.5)),
    ]);
    let result = FormatString.execute(&NodeContext {
      node_id: "test",
      inputs: &inputs,
      params: &BTreeMap::from([("optional".into(), serde_json::json!(["empty", "extra"]))]),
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
  fn optional_paragraphs_leave_no_separator_when_blank_or_unconnected() {
    assert_eq!(render("First\n\n{{empty}}\n\n{{extra}}\n\nLast").unwrap(), "First\n\nLast");
    assert_eq!(render("{{extra}}\n\nLast").unwrap(), "Last");
    assert_eq!(render("a{{empty}} b").unwrap(), "a b");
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
