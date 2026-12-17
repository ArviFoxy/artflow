use crate::error::{ArtflowError, Result};
use crate::provider::ProviderNode;
use crate::value::{Value, ValueType};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionClass {
  Loader,
  Local,
  Provider,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SocketSpec {
  pub name: String,
  pub value_type: ValueType,
  pub optional: bool,
}

impl SocketSpec {
  pub fn required(name: impl Into<String>, value_type: ValueType) -> Self {
    Self {
      name: name.into(),
      value_type,
      optional: false,
    }
  }

  pub fn optional(name: impl Into<String>, value_type: ValueType) -> Self {
    Self {
      name: name.into(),
      value_type,
      optional: true,
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeDescriptor {
  pub type_id: String,
  pub title: String,
  pub category: String,
  pub execution_class: ExecutionClass,
  pub inputs: Vec<SocketSpec>,
  pub outputs: Vec<SocketSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostic {
  pub severity: String,
  pub code: String,
  pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct NodeOutput {
  pub values: BTreeMap<String, Value>,
  pub metrics: BTreeMap<String, serde_json::Value>,
  pub diagnostics: Vec<Diagnostic>,
}

impl NodeOutput {
  pub fn single(socket: impl Into<String>, value: Value) -> Self {
    let mut values = BTreeMap::new();
    values.insert(socket.into(), value);
    Self {
      values,
      metrics: BTreeMap::new(),
      diagnostics: Vec::new(),
    }
  }

  pub fn with_metric(mut self, key: impl Into<String>, val: serde_json::Value) -> Self {
    self.metrics.insert(key.into(), val);
    self
  }

  pub fn with_diagnostic(
    mut self,
    severity: impl Into<String>,
    code: impl Into<String>,
    message: impl Into<String>,
  ) -> Self {
    self.diagnostics.push(Diagnostic {
      severity: severity.into(),
      code: code.into(),
      message: message.into(),
    });
    self
  }
}

/// Pure, restricted input context given to local nodes.
/// Deliberately exposes NO filesystem paths, NO project root, and NO HTTP clients.
pub struct NodeContext<'a> {
  pub node_id: &'a str,
  pub inputs: &'a BTreeMap<String, Value>,
  pub params: &'a BTreeMap<String, serde_json::Value>,
}

impl<'a> NodeContext<'a> {
  pub fn input(&self, name: &str) -> Result<&'a Value> {
    self.inputs.get(name).ok_or_else(|| {
      ArtflowError::Other(format!(
        "Node `{}` missing input socket `{name}`",
        self.node_id
      ))
    })
  }

  pub fn param(&self, name: &str) -> Option<&'a serde_json::Value> {
    self.params.get(name)
  }

  pub fn param_str(&self, name: &str) -> Result<&'a str> {
    self
      .params
      .get(name)
      .and_then(serde_json::Value::as_str)
      .ok_or_else(|| {
        ArtflowError::Other(format!(
          "Node `{}` requires string param `{name}`",
          self.node_id
        ))
      })
  }

  pub fn param_f64(&self, name: &str, default: f64) -> Result<f64> {
    match self.params.get(name) {
      None => Ok(default),
      Some(v) => v.as_f64().filter(|f| f.is_finite()).ok_or_else(|| {
        ArtflowError::Other(format!(
          "Node `{}` param `{name}` must be a finite number",
          self.node_id
        ))
      }),
    }
  }

  pub fn param_u32(&self, name: &str, default: u32) -> Result<u32> {
    match self.params.get(name) {
      None => Ok(default),
      Some(v) => v
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| {
          ArtflowError::Other(format!(
            "Node `{}` param `{name}` must be a non-negative integer",
            self.node_id
          ))
        }),
    }
  }

  pub fn param_opt_u32(&self, name: &str) -> Result<Option<u32>> {
    match self.params.get(name) {
      None => Ok(None),
      Some(v) => v
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .map(Some)
        .ok_or_else(|| {
          ArtflowError::Other(format!(
            "Node `{}` param `{name}` must be a non-negative integer",
            self.node_id
          ))
        }),
    }
  }

  pub fn param_opt_f64(&self, name: &str) -> Result<Option<f64>> {
    match self.params.get(name) {
      None => Ok(None),
      Some(v) => v
        .as_f64()
        .filter(|f| f.is_finite())
        .map(Some)
        .ok_or_else(|| {
          ArtflowError::Other(format!(
            "Node `{}` param `{name}` must be a finite number",
            self.node_id
          ))
        }),
    }
  }

  pub fn param_bool(&self, name: &str, default: bool) -> Result<bool> {
    match self.params.get(name) {
      None => Ok(default),
      Some(v) => v.as_bool().ok_or_else(|| {
        ArtflowError::Other(format!(
          "Node `{}` param `{name}` must be a boolean",
          self.node_id
        ))
      }),
    }
  }
}

/// Pure local node trait implemented identically by standard library and host domain nodes.
pub trait LocalNode: Send + Sync {
  fn descriptor(&self) -> NodeDescriptor;

  /// Opt in to additional named sockets whose types are inferred from their sources.
  fn accepts_named_input(&self, _name: &str, _ty: &ValueType) -> bool {
    false
  }

  /// Cheap pure nodes can opt into live preview evaluation in the viewer before a full run.
  fn live_preview(&self) -> bool {
    false
  }

  /// Optional allowlist of `with:` parameter keys validated at pipeline load time.
  fn known_params(&self) -> Option<&'static [&'static str]> {
    None
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput>;
}

/// A declared input file already validated against `source_roots` and checked for Git LFS pointers.
#[derive(Debug, Clone)]
pub struct LoadedFile {
  pub rel: String,
  pub bytes: Vec<u8>,
  pub sha256: String,
}

/// Engine-mediated context given to `LoaderNode`s. Loaders never receive raw filesystem access;
/// the engine resolves, LFS-checks, watches, and reads all statically declared files beforehand.
pub struct LoaderContext<'a> {
  pub node_id: &'a str,
  pub files: &'a [LoadedFile],
  pub params: &'a BTreeMap<String, serde_json::Value>,
}

impl<'a> LoaderContext<'a> {
  pub fn primary_file(&self) -> Result<&'a LoadedFile> {
    self.files.first().ok_or_else(|| {
      ArtflowError::Other(format!(
        "Loader node `{}` received no declared input files",
        self.node_id
      ))
    })
  }

  pub fn param(&self, name: &str) -> Option<&'a serde_json::Value> {
    self.params.get(name)
  }
}

/// Capability-typed file loader node. Returns `(output, semantic_digest)` where `semantic_digest`
/// hashes the selected content (e.g. a single YAML key or full file bytes) for fine-grained caching.
pub trait LoaderNode: Send + Sync {
  fn descriptor(&self) -> NodeDescriptor;

  /// Whether this loader accepts more than one file via `with.files`.
  fn allow_multiple_files(&self) -> bool {
    false
  }

  /// Optional allowlist of `with:` parameter keys validated at pipeline load time.
  fn known_params(&self) -> Option<&'static [&'static str]> {
    None
  }

  fn load(&self, ctx: &LoaderContext<'_>) -> Result<(NodeOutput, String)>;
}

/// Static or live-reloaded Lit.js asset attached to a node pack.
#[derive(Debug, Clone)]
pub enum UiAsset {
  Embedded(&'static str),
  File(PathBuf),
}

impl UiAsset {
  pub fn read(&self) -> Result<String> {
    match self {
      Self::Embedded(text) => Ok((*text).to_string()),
      Self::File(path) => std::fs::read_to_string(path).map_err(|e| ArtflowError::io(path, e)),
    }
  }
}

/// Optional Lit.js UI bundle served by the Artflow viewer under `/api/v1/nodes/ui/<id>/...`.
#[derive(Debug, Clone)]
pub struct NodeUiBundle {
  pub id: String,
  pub entry_js: UiAsset,
  pub styles_css: Option<UiAsset>,
}

/// Unified grouping of Rust nodes and optional Lit.js UI assets.
/// Standard library packs and host/third-party packs implement the exact same trait.
pub trait NodePack: Send + Sync {
  fn id(&self) -> &'static str;
  fn register(&self, registry: &mut NodeRegistry);
  fn ui_bundle(&self) -> Option<NodeUiBundle> {
    None
  }
}

pub fn valid_bundle_id(id: &str) -> bool {
  !id.is_empty()
    && id
      .bytes()
      .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

#[derive(Default)]
pub struct NodeRegistry {
  descriptors: BTreeMap<String, NodeDescriptor>,
  local_nodes: BTreeMap<String, Arc<dyn LocalNode>>,
  loader_nodes: BTreeMap<String, Arc<dyn LoaderNode>>,
  provider_nodes: BTreeMap<String, Arc<dyn ProviderNode>>,
  ui_bundles: BTreeMap<String, NodeUiBundle>,
}

impl NodeRegistry {
  pub fn new() -> Self {
    Self::default()
  }

  /// Registers a pure local node (usable identically by standard library and host projects).
  pub fn register_local<N: LocalNode + 'static>(&mut self, node: N) {
    let desc = node.descriptor();
    assert_eq!(
      desc.execution_class,
      ExecutionClass::Local,
      "register_local requires ExecutionClass::Local"
    );
    let id = desc.type_id.clone();
    self.descriptors.insert(id.clone(), desc);
    self.local_nodes.insert(id, Arc::new(node));
  }

  /// Registers an engine-mediated file loader node.
  pub fn register_loader<N: LoaderNode + 'static>(&mut self, node: N) {
    let desc = node.descriptor();
    assert_eq!(
      desc.execution_class,
      ExecutionClass::Loader,
      "register_loader requires ExecutionClass::Loader"
    );
    let id = desc.type_id.clone();
    self.descriptors.insert(id.clone(), desc);
    self.loader_nodes.insert(id, Arc::new(node));
  }

  /// Registers an engine-guarded external provider node.
  pub fn register_provider<N: ProviderNode + 'static>(&mut self, node: N) {
    let desc = node.descriptor();
    assert_eq!(
      desc.execution_class,
      ExecutionClass::Provider,
      "register_provider requires ExecutionClass::Provider"
    );
    let id = desc.type_id.clone();
    self.descriptors.insert(id.clone(), desc);
    self.provider_nodes.insert(id, Arc::new(node));
  }

  /// Registers a Lit.js UI bundle served by the viewer at `/api/v1/nodes/ui/<id>/index.js`.
  pub fn register_ui_bundle(&mut self, bundle: NodeUiBundle) -> Result<()> {
    if !valid_bundle_id(&bundle.id) {
      return Err(ArtflowError::Other(format!(
        "Invalid UI bundle id `{}` (expected lowercase ASCII [a-z0-9_-]+)",
        bundle.id
      )));
    }
    if self.ui_bundles.contains_key(&bundle.id) {
      return Err(ArtflowError::Other(format!(
        "Duplicate node UI bundle id `{}`",
        bundle.id
      )));
    }
    self.ui_bundles.insert(bundle.id.clone(), bundle);
    Ok(())
  }

  /// Registers a node pack (all of its Rust nodes plus its optional Lit.js UI bundle).
  pub fn register_pack<P: NodePack>(&mut self, pack: P) {
    pack.register(self);
    if let Some(bundle) = pack.ui_bundle() {
      if let Err(err) = self.register_ui_bundle(bundle) {
        panic!("Failed to register UI bundle for pack `{}`: {err}", pack.id());
      }
    }
  }

  pub fn descriptor(&self, type_id: &str) -> Option<&NodeDescriptor> {
    self.descriptors.get(type_id)
  }

  pub fn local_node(&self, type_id: &str) -> Option<&Arc<dyn LocalNode>> {
    self.local_nodes.get(type_id)
  }

  pub fn loader_node(&self, type_id: &str) -> Option<&Arc<dyn LoaderNode>> {
    self.loader_nodes.get(type_id)
  }

  pub fn provider_node(&self, type_id: &str) -> Option<&Arc<dyn ProviderNode>> {
    self.provider_nodes.get(type_id)
  }

  pub fn known_params(&self, type_id: &str) -> Option<&'static [&'static str]> {
    if let Some(n) = self.local_nodes.get(type_id) {
      return n.known_params();
    }
    if let Some(n) = self.loader_nodes.get(type_id) {
      return n.known_params();
    }
    if let Some(n) = self.provider_nodes.get(type_id) {
      return n.known_params();
    }
    None
  }

  pub fn ui_bundles(&self) -> Vec<&NodeUiBundle> {
    self.ui_bundles.values().collect()
  }

  pub fn ui_bundle(&self, id: &str) -> Option<&NodeUiBundle> {
    self.ui_bundles.get(id)
  }

  pub fn all_descriptors(&self) -> Vec<&NodeDescriptor> {
    self.descriptors.values().collect()
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportSpec {
  pub target: String,
  #[serde(default = "default_true")]
  pub locked: bool,
}

fn default_true() -> bool {
  true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectManifest {
  pub format: u32,
  pub project_id: String,
  pub pipelines: BTreeMap<String, String>,
  #[serde(default)]
  pub repo_root: Option<String>,
  #[serde(default)]
  pub code_paths: Vec<String>,
  #[serde(default)]
  pub source_roots: Vec<String>,
  #[serde(default)]
  pub owned_dirs: Vec<String>,
  #[serde(default)]
  pub exports: BTreeMap<String, ExportSpec>,
  #[serde(default)]
  pub default_target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InputBinding {
  Single(String),
  List(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupSpec {
  pub title: String,
  #[serde(default)]
  pub color: Option<String>,
  #[serde(default)]
  pub order: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeSpec {
  pub uses: String,
  #[serde(default, rename = "in")]
  pub inputs: BTreeMap<String, InputBinding>,
  #[serde(default)]
  pub with: BTreeMap<String, serde_json::Value>,
  #[serde(default)]
  pub title: Option<String>,
  #[serde(default)]
  pub group: Option<String>,
  #[serde(default)]
  pub hidden: bool,
  /// A terminal local study may replay matching archived attempts but cannot feed any other node or export.
  #[serde(default)]
  pub preview_only: bool,
  /// Optional UI/editor renderer key (display-only; never hashed into work keys or paid digests).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub ui: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineFile {
  pub format: u32,
  pub id: String,
  #[serde(default)]
  pub groups: BTreeMap<String, GroupSpec>,
  pub nodes: BTreeMap<String, NodeSpec>,
  pub targets: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SocketRef {
  pub node: String,
  pub socket: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedEdge {
  pub from_node: String,
  pub from_socket: String,
  pub to_node: String,
  pub to_socket: String,
  pub list_index: Option<usize>,
  pub value_type: ValueType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedNode {
  pub id: String,
  pub title: String,
  pub uses: String,
  pub category: String,
  pub execution_class: ExecutionClass,
  pub inputs: Vec<SocketSpec>,
  pub outputs: Vec<SocketSpec>,
  pub bindings: BTreeMap<String, Vec<SocketRef>>,
  pub params: BTreeMap<String, serde_json::Value>,
  /// Primary resolved absolute path for loader nodes.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub resolved_file: Option<PathBuf>,
  /// All resolved absolute paths for single-file or multi-file loader nodes.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub resolved_files: Vec<PathBuf>,
  /// Repo-relative display path for primary loader file.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub display_file: Option<String>,
  /// Repo-relative display paths for all loader files.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub display_files: Vec<String>,
  /// Optional declarative visual group ID (display-only; never hashed into work keys).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub group: Option<String>,
  /// Optional display flag to hide boilerplate nodes by default in the viewer (edges compose as dotted wires).
  #[serde(default)]
  pub hidden: bool,
  /// A terminal local study may replay matching archived attempts but cannot feed any other node or export.
  #[serde(default)]
  pub preview_only: bool,
  /// Optional UI/editor hint (display-only; never hashed into work keys or paid digests).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub ui: Option<String>,
  /// Named secret required by provider nodes (e.g. `"google"`, `"openai"`).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub secret_name: Option<String>,
  /// Whether this node is eligible for live preview evaluation in the viewer.
  #[serde(default)]
  pub live_preview: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedPipeline {
  pub id: String,
  pub path: PathBuf,
  #[serde(default)]
  pub groups: BTreeMap<String, GroupSpec>,
  pub nodes: BTreeMap<String, ResolvedNode>,
  pub edges: Vec<ResolvedEdge>,
  pub topo_order: Vec<String>,
  pub targets: BTreeMap<String, SocketRef>,
}

#[derive(Debug, Clone)]
pub struct LoadedProject {
  pub repo_root: PathBuf,
  pub manifest_dir: PathBuf,
  pub manifest_path: PathBuf,
  pub manifest: ProjectManifest,
  pub source_roots: Vec<PathBuf>,
  /// Repo-relative forward-slash paths watched for `node_code_changed`.
  pub code_paths: Vec<String>,
  pub pipelines: BTreeMap<String, ResolvedPipeline>,
}

/// Checks raw YAML text for duplicate keys within the same indentation mapping scope.
pub fn check_duplicate_yaml_keys(path: &Path, text: &str) -> Result<()> {
  let mut scopes: Vec<(usize, BTreeSet<String>)> = Vec::new();
  let mut block_scalar_indent: Option<usize> = None;
  for (idx, raw_line) in text.lines().enumerate() {
    let line_no = idx + 1;
    let trimmed = raw_line.trim();
    let indent = raw_line.chars().take_while(|c| *c == ' ').count();
    if let Some(base_indent) = block_scalar_indent {
      if trimmed.is_empty() || indent > base_indent {
        continue;
      }
      block_scalar_indent = None;
    }
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" || trimmed == "..." {
      continue;
    }
    let is_seq_item = trimmed.starts_with("- ");
    while let Some((top_indent, _)) = scopes.last() {
      if indent < *top_indent || (is_seq_item && indent == *top_indent) {
        scopes.pop();
      } else {
        break;
      }
    }
    let content = if let Some(rest) = trimmed.strip_prefix("- ") {
      rest.trim_start()
    } else {
      trimmed
    };
    if content.starts_with('{')
      || content.starts_with('[')
      || content.starts_with('|')
      || content.starts_with('>')
    {
      continue;
    }
    if let Some(colon_pos) = content.find(':') {
      let after = &content[colon_pos + 1..];
      if after.is_empty() || after.starts_with(' ') || after.starts_with('\t') {
        let val_trimmed = after.trim();
        let key = content[..colon_pos]
          .trim()
          .trim_matches('"')
          .trim_matches('\'');
        if !key.is_empty() && !key.contains(' ') {
          let effective_indent = if is_seq_item { indent + 2 } else { indent };
          let needs_new = scopes.last().is_none_or(|(i, _)| effective_indent > *i);
          if needs_new {
            scopes.push((effective_indent, BTreeSet::new()));
          }
          if let Some((_, keys)) = scopes.last_mut() {
            if !keys.insert(key.to_string()) {
              return Err(ArtflowError::DuplicateYamlKey {
                path: path.to_path_buf(),
                key: key.to_string(),
                line: line_no,
              });
            }
          }
          if val_trimmed.starts_with('|') || val_trimmed.starts_with('>') {
            block_scalar_indent = Some(effective_indent);
          }
        }
      }
    }
  }
  Ok(())
}

pub fn check_not_lfs_pointer(path: &Path, bytes: &[u8]) -> Result<()> {
  const LFS_PREFIX: &[u8] = b"version https://git-lfs.github.com/spec/v1";
  if bytes.len() < 512 && bytes.starts_with(LFS_PREFIX) {
    return Err(ArtflowError::UnresolvedLfsPointer {
      path: path.to_path_buf(),
    });
  }
  Ok(())
}

pub fn normalize_lexical(path: &Path) -> PathBuf {
  let mut out = PathBuf::new();
  for comp in path.components() {
    match comp {
      Component::CurDir => {}
      Component::ParentDir => {
        out.pop();
      }
      other => out.push(other.as_os_str()),
    }
  }
  out
}

pub fn resolve_within_roots(base_dir: &Path, rel: &str, roots: &[PathBuf]) -> Result<PathBuf> {
  let candidate = base_dir.join(rel);
  if !candidate.exists() {
    return Err(ArtflowError::Io {
      path: candidate,
      source: std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "Declared input file not found",
      ),
    });
  }
  let canon = std::fs::canonicalize(&candidate).map_err(|e| ArtflowError::io(&candidate, e))?;
  let allowed = roots.iter().any(|root| canon.starts_with(root));
  if !allowed {
    return Err(ArtflowError::PathEscape { path: canon });
  }
  Ok(canon)
}

fn parse_socket_ref(path: &Path, node_id: &str, socket: &str, raw: &str) -> Result<SocketRef> {
  let Some((src_node, src_socket)) = raw.split_once('.') else {
    return Err(ArtflowError::Validation {
      path: path.to_path_buf(),
      node: node_id.to_string(),
      socket: socket.to_string(),
      message: format!("Expected `node.socket` reference, got `{raw}`"),
    });
  };
  if src_node.is_empty() || src_socket.is_empty() || src_socket.contains('.') {
    return Err(ArtflowError::Validation {
      path: path.to_path_buf(),
      node: node_id.to_string(),
      socket: socket.to_string(),
      message: format!("Invalid socket reference `{raw}`"),
    });
  }
  Ok(SocketRef {
    node: src_node.to_string(),
    socket: src_socket.to_string(),
  })
}

/// Discovers `artflow.yml` by walking upward from `start_dir`.
pub fn find_manifest(start_dir: &Path) -> Result<PathBuf> {
  let mut cur = std::fs::canonicalize(start_dir).map_err(|e| ArtflowError::io(start_dir, e))?;
  loop {
    let direct = cur.join("artflow.yml");
    if direct.is_file() {
      return Ok(direct);
    }
    if !cur.pop() {
      return Err(ArtflowError::Other(format!(
        "Could not find `artflow.yml` starting from {} (pass `--manifest <path>` if stored in a subdirectory)",
        start_dir.display()
      )));
    }
  }
}

fn resolve_git_toplevel(dir: &Path) -> Option<PathBuf> {
  let out = Command::new("git")
    .current_dir(dir)
    .args(["rev-parse", "--show-toplevel"])
    .output()
    .ok()?;
  if !out.status.success() {
    return None;
  }
  let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
  if raw.is_empty() {
    return None;
  }
  // Canonicalize so Windows `\\?\` verbatim prefixes match `manifest_dir`.
  std::fs::canonicalize(PathBuf::from(raw)).ok()
}

pub fn load_project(manifest_path: &Path, registry: &NodeRegistry) -> Result<LoadedProject> {
  let canon_manifest =
    std::fs::canonicalize(manifest_path).map_err(|e| ArtflowError::io(manifest_path, e))?;
  let manifest_dir = canon_manifest
    .parent()
    .ok_or_else(|| ArtflowError::Other("Manifest has no parent directory".into()))?
    .to_path_buf();

  let raw_manifest =
    std::fs::read_to_string(&canon_manifest).map_err(|e| ArtflowError::io(&canon_manifest, e))?;
  check_duplicate_yaml_keys(&canon_manifest, &raw_manifest)?;
  let manifest: ProjectManifest = serde_yaml_ng::from_str(&raw_manifest).map_err(|e| {
    ArtflowError::YamlParse {
      path: canon_manifest.clone(),
      message: e.to_string(),
    }
  })?;
  if manifest.format != 1 {
    return Err(ArtflowError::Other(format!(
      "Unsupported manifest format {} in {}",
      manifest.format,
      canon_manifest.display()
    )));
  }

  let repo_root = if let Some(explicit) = &manifest.repo_root {
    let p = manifest_dir.join(explicit);
    std::fs::canonicalize(&p).map_err(|e| ArtflowError::io(&p, e))?
  } else if let Some(git_root) = resolve_git_toplevel(&manifest_dir)
    && manifest_dir.starts_with(&git_root)
  {
    git_root
  } else {
    manifest_dir.clone()
  };

  let mut source_roots = Vec::new();
  if manifest.source_roots.is_empty() {
    source_roots.push(
      std::fs::canonicalize(&manifest_dir).map_err(|e| ArtflowError::io(&manifest_dir, e))?,
    );
  } else {
    for r in &manifest.source_roots {
      let p = manifest_dir.join(r);
      let canon = std::fs::canonicalize(&p).map_err(|e| ArtflowError::io(&p, e))?;
      source_roots.push(canon);
    }
  }

  let mut code_paths = Vec::new();
  for cp in &manifest.code_paths {
    let joined = manifest_dir.join(cp);
    let resolved = std::fs::canonicalize(&joined).unwrap_or_else(|_| normalize_lexical(&joined));
    let rel = resolved
      .strip_prefix(&repo_root)
      .unwrap_or(&resolved)
      .to_string_lossy()
      .replace('\\', "/")
      .trim_end_matches('/')
      .to_string();
    if !rel.is_empty() {
      code_paths.push(rel);
    }
  }

  let owned_roots: Vec<PathBuf> = manifest
    .owned_dirs
    .iter()
    .map(|d| normalize_lexical(&manifest_dir.join(d)))
    .collect();
  let repo_lexical = normalize_lexical(&repo_root);
  for dest_rel in manifest.exports.keys() {
    let dest_path = Path::new(dest_rel);
    if dest_path.is_absolute()
      || dest_path
        .components()
        .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
    {
      return Err(ArtflowError::PathEscape {
        path: dest_path.to_path_buf(),
      });
    }
    let resolved_dest = normalize_lexical(&manifest_dir.join(dest_path));
    if !owned_roots.is_empty() {
      if !owned_roots.iter().any(|root| resolved_dest.starts_with(root)) {
        return Err(ArtflowError::Verification(format!(
          "Export destination `{dest_rel}` must be inside one of `owned_dirs`"
        )));
      }
    } else if !resolved_dest.starts_with(&repo_lexical)
      && !source_roots
        .iter()
        .any(|r| resolved_dest.starts_with(normalize_lexical(r)))
    {
      return Err(ArtflowError::PathEscape {
        path: resolved_dest,
      });
    }
  }

  let mut pipelines = BTreeMap::new();
  for (name, rel_path) in &manifest.pipelines {
    let pipe_path = manifest_dir.join(rel_path);
    let resolved = load_and_validate_pipeline(&pipe_path, &repo_root, &source_roots, registry)?;
    if &resolved.id != name {
      return Err(ArtflowError::Validation {
        path: pipe_path,
        node: "<pipeline>".into(),
        socket: "id".into(),
        message: format!(
          "Pipeline id `{}` does not match manifest key `{name}`",
          resolved.id
        ),
      });
    }
    for (target, socket) in &resolved.targets {
      if resolved.nodes[&socket.node].preview_only
        && manifest
          .exports
          .values()
          .any(|e| e.target == format!("{name}:{target}"))
      {
        return Err(ArtflowError::Verification(format!(
          "Preview-only target {name}:{target} cannot be exported"
        )));
      }
    }
    pipelines.insert(name.clone(), resolved);
  }

  Ok(LoadedProject {
    repo_root,
    manifest_dir,
    manifest_path: canon_manifest,
    manifest,
    source_roots,
    code_paths,
    pipelines,
  })
}

pub fn load_and_validate_pipeline(
  path: &Path,
  repo_root: &Path,
  source_roots: &[PathBuf],
  registry: &NodeRegistry,
) -> Result<ResolvedPipeline> {
  let canon_path = std::fs::canonicalize(path).map_err(|e| ArtflowError::io(path, e))?;
  let pipe_dir = canon_path
    .parent()
    .ok_or_else(|| ArtflowError::Other("Pipeline has no parent dir".into()))?;
  let raw = std::fs::read_to_string(&canon_path).map_err(|e| ArtflowError::io(&canon_path, e))?;
  check_duplicate_yaml_keys(&canon_path, &raw)?;
  let file: PipelineFile =
    serde_yaml_ng::from_str(&raw).map_err(|e| ArtflowError::YamlParse {
      path: canon_path.clone(),
      message: e.to_string(),
    })?;
  if file.format != 1 {
    return Err(ArtflowError::Validation {
      path: canon_path,
      node: "<pipeline>".into(),
      socket: "format".into(),
      message: format!("Unsupported pipeline format {}", file.format),
    });
  }

  // First pass: validate node types and build ResolvedNode map.
  let mut nodes: BTreeMap<String, ResolvedNode> = BTreeMap::new();
  for (node_id, spec) in &file.nodes {
    let desc = registry
      .descriptor(&spec.uses)
      .ok_or_else(|| ArtflowError::Validation {
        path: canon_path.clone(),
        node: node_id.clone(),
        socket: "uses".into(),
        message: format!("Unknown node type `{}`", spec.uses),
      })?;

    if let Some(allowed) = registry.known_params(&spec.uses) {
      for key in spec.with.keys() {
        if !allowed.contains(&key.as_str()) {
          return Err(ArtflowError::Validation {
            path: canon_path.clone(),
            node: node_id.clone(),
            socket: key.clone(),
            message: format!(
              "Unknown parameter `{key}` for `{}` (allowed: {})",
              spec.uses,
              allowed.join(", ")
            ),
          });
        }
      }
    }

    let mut resolved_file = None;
    let mut resolved_files = Vec::new();
    let mut display_file = None;
    let mut display_files = Vec::new();
    if desc.execution_class == ExecutionClass::Loader {
      let mut declared_rels: Vec<String> = Vec::new();
      if let Some(rel) = spec.with.get("file").and_then(serde_json::Value::as_str) {
        declared_rels.push(rel.to_string());
      }
      if let Some(list) = spec.with.get("files").and_then(serde_json::Value::as_array) {
        for item in list {
          let Some(s) = item.as_str() else {
            return Err(ArtflowError::Validation {
              path: canon_path.clone(),
              node: node_id.clone(),
              socket: "files".into(),
              message: "Loader `files` param must contain strings".into(),
            });
          };
          declared_rels.push(s.to_string());
        }
      }
      if declared_rels.is_empty() {
        return Err(ArtflowError::Validation {
          path: canon_path.clone(),
          node: node_id.clone(),
          socket: "file".into(),
          message: "Loader node requires string param `file` or string list `files`".into(),
        });
      }
      let allows_multi = registry
        .loader_node(&spec.uses)
        .is_some_and(|l| l.allow_multiple_files());
      if !allows_multi && declared_rels.len() > 1 {
        return Err(ArtflowError::Validation {
          path: canon_path.clone(),
          node: node_id.clone(),
          socket: "files".into(),
          message: format!(
            "Loader `{}` accepts only a single input file (got {})",
            spec.uses,
            declared_rels.len()
          ),
        });
      }
      for rel in &declared_rels {
        let canon_file = resolve_within_roots(pipe_dir, rel, source_roots)?;
        let bytes = std::fs::read(&canon_file).map_err(|e| ArtflowError::io(&canon_file, e))?;
        check_not_lfs_pointer(&canon_file, &bytes)?;
        let disp = canon_file
          .strip_prefix(repo_root)
          .unwrap_or(&canon_file)
          .to_string_lossy()
          .replace('\\', "/");
        resolved_files.push(canon_file);
        display_files.push(disp);
      }
      resolved_file = resolved_files.first().cloned();
      display_file = display_files.first().cloned();
    }

    let live_preview = registry
      .local_node(&spec.uses)
      .is_some_and(|n| n.live_preview());
    let secret_name = registry
      .provider_node(&spec.uses)
      .and_then(|p| p.secret_name().map(str::to_string));

    nodes.insert(
      node_id.clone(),
      ResolvedNode {
        id: node_id.clone(),
        title: spec.title.clone().unwrap_or_else(|| desc.title.clone()),
        uses: spec.uses.clone(),
        category: desc.category.clone(),
        execution_class: desc.execution_class,
        inputs: desc.inputs.clone(),
        outputs: desc.outputs.clone(),
        bindings: BTreeMap::new(),
        params: spec.with.clone(),
        resolved_file,
        resolved_files,
        display_file,
        display_files,
        group: spec.group.clone(),
        hidden: spec.hidden,
        preview_only: spec.preview_only,
        ui: spec.ui.clone(),
        secret_name,
        live_preview,
      },
    );
  }

  // Second pass: validate input bindings, socket existence, and type compatibility.
  let mut edges = Vec::new();
  let mut deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
  let mut rev_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
  for node_id in file.nodes.keys() {
    deps.insert(node_id.clone(), BTreeSet::new());
    rev_deps.insert(node_id.clone(), Vec::new());
  }

  for (node_id, spec) in &file.nodes {
    let desc = registry
      .descriptor(&spec.uses)
      .ok_or_else(|| ArtflowError::Other(format!("Missing descriptor `{}`", spec.uses)))?;
    let mut inputs = desc.inputs.clone();
    for (name, binding) in &spec.inputs {
      if desc.inputs.iter().any(|s| &s.name == name) {
        continue;
      }
      if let Some(local) = registry.local_node(&spec.uses)
        && let InputBinding::Single(raw) = binding
      {
        let socket = parse_socket_ref(&canon_path, node_id, name, raw)?;
        let ty = resolve_output_type(&canon_path, node_id, name, &socket, &nodes)?;
        if local.accepts_named_input(name, &ty) {
          inputs.push(SocketSpec::required(name, ty));
          continue;
        }
      }
      return Err(ArtflowError::Validation {
        path: canon_path.clone(),
        node: node_id.clone(),
        socket: name.clone(),
        message: format!(
          "Unknown input socket or unsupported binding `{name}` on `{}`",
          spec.uses
        ),
      });
    }

    let mut resolved_bindings = BTreeMap::new();
    for sock_spec in &inputs {
      match spec.inputs.get(&sock_spec.name) {
        None => {
          if !sock_spec.optional {
            return Err(ArtflowError::Validation {
              path: canon_path.clone(),
              node: node_id.clone(),
              socket: sock_spec.name.clone(),
              message: format!(
                "Missing required input socket `{}` ({})",
                sock_spec.name, sock_spec.value_type
              ),
            });
          }
        }
        Some(binding) => {
          let refs = match (&sock_spec.value_type, binding) {
            (ValueType::List(inner_type), InputBinding::List(items)) => {
              let mut list_refs = Vec::with_capacity(items.len());
              for (idx, raw_ref) in items.iter().enumerate() {
                let sref = parse_socket_ref(&canon_path, node_id, &sock_spec.name, raw_ref)?;
                let out_type =
                  resolve_output_type(&canon_path, node_id, &sock_spec.name, &sref, &nodes)?;
                if &out_type != inner_type.as_ref() {
                  return Err(ArtflowError::Validation {
                    path: canon_path.clone(),
                    node: node_id.clone(),
                    socket: sock_spec.name.clone(),
                    message: format!(
                      "List item {idx} from `{}.{}` has type {}, expected {}",
                      sref.node, sref.socket, out_type, inner_type
                    ),
                  });
                }
                edges.push(ResolvedEdge {
                  from_node: sref.node.clone(),
                  from_socket: sref.socket.clone(),
                  to_node: node_id.clone(),
                  to_socket: sock_spec.name.clone(),
                  list_index: Some(idx),
                  value_type: out_type,
                });
                if let Some(d) = deps.get_mut(node_id) {
                  d.insert(sref.node.clone());
                }
                if let Some(r) = rev_deps.get_mut(&sref.node) {
                  r.push(node_id.clone());
                }
                list_refs.push(sref);
              }
              list_refs
            }
            (ValueType::List(_), InputBinding::Single(raw_ref)) => {
              let sref = parse_socket_ref(&canon_path, node_id, &sock_spec.name, raw_ref)?;
              let out_type =
                resolve_output_type(&canon_path, node_id, &sock_spec.name, &sref, &nodes)?;
              if out_type != sock_spec.value_type {
                return Err(ArtflowError::Validation {
                  path: canon_path.clone(),
                  node: node_id.clone(),
                  socket: sock_spec.name.clone(),
                  message: format!(
                    "Input `{}.{}` has type {}, expected {}",
                    sref.node, sref.socket, out_type, sock_spec.value_type
                  ),
                });
              }
              edges.push(ResolvedEdge {
                from_node: sref.node.clone(),
                from_socket: sref.socket.clone(),
                to_node: node_id.clone(),
                to_socket: sock_spec.name.clone(),
                list_index: None,
                value_type: out_type,
              });
              if let Some(d) = deps.get_mut(node_id) {
                d.insert(sref.node.clone());
              }
              if let Some(r) = rev_deps.get_mut(&sref.node) {
                r.push(node_id.clone());
              }
              vec![sref]
            }
            (_, InputBinding::Single(raw_ref)) => {
              let sref = parse_socket_ref(&canon_path, node_id, &sock_spec.name, raw_ref)?;
              let out_type =
                resolve_output_type(&canon_path, node_id, &sock_spec.name, &sref, &nodes)?;
              if out_type != sock_spec.value_type {
                return Err(ArtflowError::Validation {
                  path: canon_path.clone(),
                  node: node_id.clone(),
                  socket: sock_spec.name.clone(),
                  message: format!(
                    "Input `{}.{}` has type {}, expected {}",
                    sref.node, sref.socket, out_type, sock_spec.value_type
                  ),
                });
              }
              edges.push(ResolvedEdge {
                from_node: sref.node.clone(),
                from_socket: sref.socket.clone(),
                to_node: node_id.clone(),
                to_socket: sock_spec.name.clone(),
                list_index: None,
                value_type: out_type,
              });
              if let Some(d) = deps.get_mut(node_id) {
                d.insert(sref.node.clone());
              }
              if let Some(r) = rev_deps.get_mut(&sref.node) {
                r.push(node_id.clone());
              }
              vec![sref]
            }
            (expected, InputBinding::List(_)) => {
              return Err(ArtflowError::Validation {
                path: canon_path.clone(),
                node: node_id.clone(),
                socket: sock_spec.name.clone(),
                message: format!("Socket expects {expected}, cannot bind a list"),
              });
            }
          };
          resolved_bindings.insert(sock_spec.name.clone(), refs);
        }
      }
    }
    if let Some(node) = nodes.get_mut(node_id) {
      node.inputs = inputs;
      node.bindings = resolved_bindings;
    }
  }

  for node in nodes.values().filter(|n| n.preview_only) {
    if node.execution_class != ExecutionClass::Local || !rev_deps[&node.id].is_empty() {
      return Err(ArtflowError::Validation {
        path: canon_path.clone(),
        node: node.id.clone(),
        socket: "preview_only".into(),
        message: "Only terminal local nodes can be preview-only".into(),
      });
    }
  }

  // Kahn's topological sort with deterministic lexicographical tie-breaking.
  let mut in_degree: BTreeMap<String, usize> =
    deps.iter().map(|(k, v)| (k.clone(), v.len())).collect();
  let mut ready: BTreeSet<String> = in_degree
    .iter()
    .filter(|(_, d)| **d == 0)
    .map(|(k, _)| k.clone())
    .collect();
  let mut topo_order = Vec::with_capacity(nodes.len());

  while let Some(next) = ready.pop_first() {
    topo_order.push(next.clone());
    if let Some(children) = rev_deps.get(&next) {
      let unique_children: BTreeSet<&String> = children.iter().collect();
      for child in unique_children {
        if let Some(deg) = in_degree.get_mut(child) {
          *deg -= 1;
          if *deg == 0 {
            ready.insert(child.clone());
          }
        }
      }
    }
  }

  if topo_order.len() != nodes.len() {
    let remaining: Vec<String> = in_degree
      .into_iter()
      .filter(|(_, d)| *d > 0)
      .map(|(k, _)| k)
      .collect();
    return Err(ArtflowError::Cycle {
      pipeline: file.id,
      nodes: remaining.join(", "),
    });
  }

  let mut targets = BTreeMap::new();
  for (target_name, raw_ref) in &file.targets {
    let sref = parse_socket_ref(&canon_path, "<targets>", target_name, raw_ref)?;
    let _ = resolve_output_type(&canon_path, "<targets>", target_name, &sref, &nodes)?;
    targets.insert(target_name.clone(), sref);
  }

  Ok(ResolvedPipeline {
    id: file.id,
    path: canon_path,
    groups: file.groups,
    nodes,
    edges,
    topo_order,
    targets,
  })
}

fn resolve_output_type(
  path: &Path,
  consumer_node: &str,
  consumer_socket: &str,
  sref: &SocketRef,
  nodes: &BTreeMap<String, ResolvedNode>,
) -> Result<ValueType> {
  let src = nodes
    .get(&sref.node)
    .ok_or_else(|| ArtflowError::Validation {
      path: path.to_path_buf(),
      node: consumer_node.to_string(),
      socket: consumer_socket.to_string(),
      message: format!("Referenced upstream node `{}` does not exist", sref.node),
    })?;
  let out_sock = src
    .outputs
    .iter()
    .find(|o| o.name == sref.socket)
    .ok_or_else(|| ArtflowError::Validation {
      path: path.to_path_buf(),
      node: consumer_node.to_string(),
      socket: consumer_socket.to_string(),
      message: format!(
        "Node `{}` ({}) has no output socket `{}`",
        sref.node, src.uses, sref.socket
      ),
    })?;
  Ok(out_sock.value_type.clone())
}

impl ResolvedPipeline {
  /// Returns ancestors of any node ID (inclusive) in deterministic topological order.
  pub fn ancestors_for_node(&self, node_id: &str) -> Result<Vec<String>> {
    if !self.nodes.contains_key(node_id) {
      return Err(ArtflowError::Other(format!(
        "Node `{node_id}` not found in pipeline `{}`",
        self.id
      )));
    }
    let mut needed = BTreeSet::new();
    let mut queue = VecDeque::new();
    needed.insert(node_id.to_string());
    queue.push_back(node_id.to_string());

    while let Some(cur) = queue.pop_front() {
      let node = &self.nodes[&cur];
      for refs in node.bindings.values() {
        for sref in refs {
          if needed.insert(sref.node.clone()) {
            queue.push_back(sref.node.clone());
          }
        }
      }
    }

    Ok(
      self
        .topo_order
        .iter()
        .filter(|id| needed.contains(*id))
        .cloned()
        .collect(),
    )
  }

  /// Returns ancestors of the requested target socket in deterministic topological order.
  pub fn ancestors_for_target(&self, target_name: &str) -> Result<(SocketRef, Vec<String>)> {
    let target = self
      .targets
      .get(target_name)
      .ok_or_else(|| {
        ArtflowError::Other(format!(
          "Target `{target_name}` not found in pipeline `{}` (available: {})",
          self.id,
          self.targets.keys().cloned().collect::<Vec<_>>().join(", ")
        ))
      })?
      .clone();

    let ordered = self.ancestors_for_node(&target.node)?;
    Ok((target, ordered))
  }
}

/// Parses a `pipeline:target` selector string.
pub fn parse_target_selector(selector: &str) -> Result<(&str, &str)> {
  let Some((pipeline, target)) = selector.split_once(':') else {
    return Err(ArtflowError::Other(format!(
      "Target must use `<pipeline>:<target>` format, got `{selector}`"
    )));
  };
  if pipeline.is_empty() || target.is_empty() {
    return Err(ArtflowError::Other(format!(
      "Target must use `<pipeline>:<target>` format, got `{selector}`"
    )));
  }
  Ok((pipeline, target))
}
