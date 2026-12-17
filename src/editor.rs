//! Edit only the tracked source selected by a resolved node. The client
//! supplies values, never a path, Git options, or YAML syntax.
use crate::{
  ArtflowError, LoadedProject, Result, ValueType,
  graph::ExecutionClass,
  value::{canonical_json_bytes, sha256_hex},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
  fs,
  path::{Path, PathBuf},
  process::Command,
};
use tree_sitter::Node;

fn fail(message: impl Into<String>) -> ArtflowError {
  ArtflowError::Other(message.into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
  pub revision: String,
  pub value: Value,
}

#[derive(Serialize)]
pub struct Source {
  file: String,
  revision: String,
  text: bool,
  value: Value,
  #[serde(skip)]
  path: PathBuf,
  #[serde(skip)]
  original: String,
  #[serde(skip)]
  keys: Vec<String>,
}

pub fn source(project: &LoadedProject, pipeline: &str, id: &str) -> Result<Source> {
  let pipe = project
    .pipelines
    .get(pipeline)
    .ok_or_else(|| fail("Unknown pipeline"))?;
  let node = pipe.nodes.get(id).ok_or_else(|| fail("Unknown node"))?;

  let primary_out = node.outputs.first().map(|s| &s.value_type);
  let text = node.execution_class == ExecutionClass::Loader
    && matches!(primary_out, Some(ValueType::Text));

  let (path, keys) = if node.execution_class == ExecutionClass::Loader {
    if !text && !matches!(primary_out, Some(ValueType::Params)) {
      return Err(fail("This source is binary"));
    }
    let path = node
      .resolved_file
      .as_ref()
      .ok_or_else(|| fail("Missing source"))?;
    let keys = node
      .params
      .get("key")
      .and_then(Value::as_str)
      .map(|key| key.split('.').map(str::to_string).collect())
      .unwrap_or_default();
    (path, keys)
  } else {
    if node.params.is_empty() {
      return Err(fail("No editable parameters"));
    }
    (&pipe.path, vec!["nodes".into(), id.into(), "with".into()])
  };

  let rel = path
    .strip_prefix(&project.repo_root)
    .map_err(|_| fail("Source outside project"))?;
  let file = rel
    .to_str()
    .ok_or_else(|| fail("Non UTF-8 path"))?
    .replace('\\', "/");
  let original = fs::read_to_string(path).map_err(|e| ArtflowError::io(path, e))?;
  let value = if text {
    Value::String(original.replace("\r\n", "\n"))
  } else {
    let mut v: Value = serde_yaml_ng::from_str(&original).map_err(|e| fail(e.to_string()))?;
    for key in &keys {
      v = v
        .get_mut(key)
        .ok_or_else(|| fail("Missing YAML property"))?
        .take();
    }
    v
  };

  // Scope revision to `(file, keys, value_at_keys)` so saving a sibling node in
  // `pipeline.yml` or `palette.yml` does not invalidate unrelated open drafts.
  let revision_payload = json!({
    "file": &file,
    "keys": &keys,
    "value": &value,
  });
  let revision = sha256_hex(&canonical_json_bytes(&revision_payload)?);
  Ok(Source {
    file,
    revision,
    text,
    value,
    path: path.clone(),
    keys,
    original,
  })
}

fn children(n: Node<'_>) -> Vec<Node<'_>> {
  let mut c = n.walk();
  n.named_children(&mut c)
    .filter(|v| v.kind() != "comment")
    .collect()
}

fn unwrap_yaml(mut n: Node<'_>) -> Result<Node<'_>> {
  while matches!(
    n.kind(),
    "stream" | "document" | "block_node" | "flow_node" | "block_sequence_item"
  ) {
    let xs = children(n);
    if xs.len() != 1 {
      return Err(fail("Edit this YAML construct in the source file"));
    }
    n = xs[0];
  }
  Ok(n)
}

fn member<'a>(n: Node<'a>, key: &str, raw: &str) -> Result<Node<'a>> {
  for pair in children(unwrap_yaml(n)?) {
    if let Some(k) = pair.child_by_field_name("key")
      && serde_yaml_ng::from_str::<String>(&raw[k.byte_range()])
        .ok()
        .as_deref()
        == Some(key)
      && let Some(v) = pair.child_by_field_name("value")
    {
      return Ok(v);
    }
  }
  Err(fail("YAML field not found"))
}

fn inside_flow_collection(n: Node<'_>) -> bool {
  let mut cur = n.parent();
  while let Some(p) = cur {
    if matches!(p.kind(), "flow_mapping" | "flow_sequence") {
      return true;
    }
    cur = p.parent();
  }
  false
}

fn format_block_scalar(raw: &str, n: Node<'_>, new_str: &str) -> String {
  let line_start = raw[..n.start_byte()]
    .rfind('\n')
    .map_or(0, |i| i + 1);
  let key_indent = raw[line_start..]
    .bytes()
    .take_while(|b| *b == b' ')
    .count();
  let content_indent = " ".repeat(key_indent + 2);
  let eol = if raw.contains("\r\n") { "\r\n" } else { "\n" };

  let normalized = new_str.replace("\r\n", "\n");
  let (chomp, body) = if !normalized.ends_with('\n') {
    ("-", normalized.as_str())
  } else if normalized.ends_with("\n\n") {
    ("+", &normalized[..normalized.len() - 1])
  } else {
    ("", &normalized[..normalized.len() - 1])
  };
  let needs_indent_indicator = body
    .split('\n')
    .find(|line| !line.is_empty())
    .is_some_and(|line| line.starts_with(' '));
  let indent_indicator = if needs_indent_indicator { "2" } else { "" };

  let mut out = format!("|{indent_indicator}{chomp}");
  for line in body.split('\n') {
    out.push_str(eol);
    if !line.is_empty() {
      out.push_str(&content_indent);
      out.push_str(line);
    }
  }
  // Preserve trailing newline if the original block_scalar span included it.
  let orig_span = &raw[n.byte_range()];
  if orig_span.ends_with('\n') {
    out.push_str(eol);
  }
  out
}

fn scalar_changes(
  raw: &str,
  n: Node<'_>,
  old: &Value,
  new: &Value,
  edits: &mut Vec<(std::ops::Range<usize>, String)>,
) -> Result<()> {
  if old == new {
    return Ok(());
  }
  let n = unwrap_yaml(n)?;
  match (old, new) {
    (Value::Object(a), Value::Object(b)) if a.len() == b.len() => {
      for (k, v) in a {
        let replacement = b
          .get(k)
          .ok_or_else(|| fail("Property names must stay the same"))?;
        if v != replacement {
          scalar_changes(raw, member(n, k, raw)?, v, replacement, edits)?;
        }
      }
    }
    (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
      let xs = children(n);
      if xs.len() != a.len() {
        return Err(fail("Ambiguous YAML list"));
      }
      for (i, v) in a.iter().enumerate() {
        scalar_changes(raw, xs[i], v, &b[i], edits)?;
      }
    }
    (Value::Number(_), Value::Number(_)) | (Value::Bool(_), Value::Bool(_)) => {
      if !matches!(
        n.kind(),
        "plain_scalar" | "single_quote_scalar" | "double_quote_scalar"
      ) {
        return Err(fail("Expected a scalar YAML value"));
      }
      edits.push((n.byte_range(), new.to_string()));
    }
    (Value::String(_), Value::String(new_str)) => {
      if !matches!(
        n.kind(),
        "plain_scalar" | "single_quote_scalar" | "double_quote_scalar" | "block_scalar"
      ) {
        return Err(fail("Expected a scalar YAML value"));
      }
      let replacement = if !inside_flow_collection(n)
        && (n.kind() == "block_scalar" || new_str.contains('\n'))
      {
        format_block_scalar(raw, n, new_str)
      } else {
        serde_json::to_string(new_str).map_err(|e| fail(e.to_string()))?
      };
      edits.push((n.byte_range(), replacement));
    }
    _ => return Err(fail("Keep the original property types and structure")),
  }
  Ok(())
}

// JSON in a browser serializes an unmodified 1.0 as 1. Keep its YAML
// representation when another field changes, including in nested lists.
fn preserve_numbers(old: &Value, new: &mut Value) -> Result<()> {
  match (old, new) {
    (Value::Object(a), Value::Object(b)) => {
      for (k, v) in a {
        if let Some(next) = b.get_mut(k) {
          preserve_numbers(v, next)?;
        }
      }
    }
    (Value::Array(a), Value::Array(b)) => {
      for (v, next) in a.iter().zip(b) {
        preserve_numbers(v, next)?;
      }
    }
    (Value::Number(a), Value::Number(b)) => {
      if a != b
        && [a.as_f64(), b.as_f64()]
          .into_iter()
          .flatten()
          .any(|v| v.abs() > 9_007_199_254_740_991.0)
      {
        return Err(fail(
          "This number exceeds the precision of the browser editor",
        ));
      }
      if a.as_f64() == b.as_f64() {
        *b = a.clone();
      }
    }
    _ => {}
  }
  Ok(())
}

fn update_yaml(src: &Source, replacement: &Value) -> Result<String> {
  let mut parser = tree_sitter::Parser::new();
  parser
    .set_language(&tree_sitter_yaml::LANGUAGE.into())
    .map_err(|e| fail(e.to_string()))?;
  let tree = parser
    .parse(&src.original, None)
    .ok_or_else(|| fail("Cannot parse YAML"))?;
  let mut n = tree.root_node();
  if n.has_error() {
    return Err(fail("Resolve YAML errors before editing"));
  }
  let mut expected: Value =
    serde_yaml_ng::from_str(&src.original).map_err(|e| fail(e.to_string()))?;
  let mut target = &mut expected;
  for k in &src.keys {
    n = member(n, k, &src.original)?;
    target = target
      .get_mut(k)
      .ok_or_else(|| fail("Missing YAML property"))?;
  }
  *target = replacement.clone();
  preserve_numbers(&src.value, target)?;
  let mut edits = Vec::new();
  scalar_changes(&src.original, n, &src.value, target, &mut edits)?;
  edits.sort_by_key(|(range, _)| range.start);
  let mut updated = src.original.clone();
  for (range, new) in edits.into_iter().rev() {
    updated.replace_range(range, &new);
  }
  let parsed: Value = serde_yaml_ng::from_str(&updated).map_err(|e| fail(e.to_string()))?;
  if parsed != expected {
    return Err(fail("This edit would affect other YAML values"));
  }
  Ok(updated)
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
  let out = Command::new("git")
    .current_dir(root)
    .arg("--literal-pathspecs")
    .args(args)
    .output()
    .map_err(|e| fail(e.to_string()))?;
  if !out.status.success() {
    return Err(fail(
      String::from_utf8_lossy(&out.stderr).trim().to_string(),
    ));
  }
  Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn replace(path: &Path, expected: &str, new: &str) -> Result<()> {
  use std::io::Write;
  let io = |e| ArtflowError::io(path, e);
  let parent = path
    .parent()
    .ok_or_else(|| fail("Source file has no parent directory"))?;
  let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(io)?;
  temp
    .as_file()
    .set_permissions(fs::metadata(path).map_err(io)?.permissions())
    .map_err(io)?;
  temp.write_all(new.as_bytes()).map_err(io)?;
  temp.as_file().sync_all().map_err(io)?;
  if fs::read_to_string(path).map_err(io)? != expected {
    return Err(fail("Source changed on disk. Reload before saving."));
  }
  temp.persist(path).map_err(|e| io(e.error))?;
  Ok(())
}

pub fn save(project: &LoadedProject, pipeline: &str, id: &str, edit: Edit) -> Result<()> {
  let src = source(project, pipeline, id)?;
  if src.revision != edit.revision {
    return Err(fail(
      "Source changed. Reopen the editor to load the latest version.",
    ));
  }
  if src.value == edit.value {
    return Err(fail("No changes to commit"));
  }
  let updated = if src.text {
    let text = edit
      .value
      .as_str()
      .ok_or_else(|| fail("Expected plain text"))?
      .replace("\r\n", "\n");
    if text.contains('\0') {
      return Err(fail("Expected UTF-8 text"));
    }
    if src.original.contains("\r\n") {
      text.replace('\n', "\r\n")
    } else {
      text
    }
  } else {
    update_yaml(&src, &edit.value)?
  };
  if updated == src.original {
    return Err(fail("No changed values to commit"));
  }
  let root = &project.repo_root;
  let tracked = git(root, &["ls-files", "--stage", "--", &src.file])?;
  if !tracked.starts_with("100644 ") && !tracked.starts_with("100755 ") {
    return Err(fail("Only tracked, regular files can be edited"));
  }
  if !git(root, &["status", "--porcelain=v1", "--", &src.file])?.is_empty() {
    return Err(fail(
      "This file has uncommitted changes. Resolve them before saving.",
    ));
  }
  let message = format!("Edit {pipeline} node {id} in {}", src.file);
  replace(&src.path, &src.original, &updated)?;
  if let Err(err) = git(root, &["commit", "--only", "-m", &message, "--", &src.file]) {
    let _ = replace(&src.path, &updated, &src.original);
    return Err(fail(format!(
      "Commit failed. Your draft is still open. {err}"
    )));
  }
  Ok(())
}
