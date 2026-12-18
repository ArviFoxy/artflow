use crate::error::{ArtflowError, Result};
use crate::graph::{
  ExecutionClass, LoadedFile, LoadedProject, LoaderContext, NodeContext, NodeRegistry,
  ResolvedNode, parse_target_selector,
};
use crate::lockfile::{
  PinnedEntry, load_lockfile, read_verified_original, save_lockfile,
};
use crate::nodes::image_ops::{ImageDiffResult, compute_image_diff};
use crate::provider::{
  DEFAULT_HOURLY_CALL_LIMIT, FrozenProviderRequest, GenerateOptions, ProviderAdapter,
  ProviderContext, ProviderNode, SecretStore, dispatch_prepared_with, env_hourly_usd_limit,
  estimate_preflight_cost, format_preflight_price_note,
};
use crate::store::{
  AttemptOutcome, AttemptRecord, CachedWorkEntry, DirtyFileDiff, GitProvenance, NodeRunRecord,
  NodeStatus, PrepRecord, RunRecord, Store,
};
use crate::value::{ImageData, StoredValueMeta, Value, canonical_json_bytes, sha256_hex};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Instant;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanNodeItem {
  pub node_id: String,
  pub uses: String,
  pub execution_class: ExecutionClass,
  pub action: String,
  pub work_key: Option<String>,
  pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanReport {
  pub project_id: String,
  pub pipeline_id: String,
  pub target: String,
  pub provenance: GitProvenance,
  pub nodes: Vec<PlanNodeItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunDiffReport {
  pub run_a: String,
  pub run_b: String,
  pub pipeline_id: String,
  pub target: String,
  pub changed_nodes: Vec<String>,
  pub image_diff_metrics: Option<serde_json::Value>,
  pub diff_sheet_path: Option<String>,
}

/// Strips Windows `\\?\` verbatim prefix and normalizes slashes for readable provenance/output paths.
pub fn clean_display_path(path: &Path) -> String {
  let s = path.to_string_lossy();
  let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
  stripped.replace('\\', "/")
}

fn matches_code_path(rel_path: &str, code_paths: &[String], manifest_rel: &str) -> bool {
  if !code_paths.is_empty() {
    return code_paths.iter().any(|cp| {
      rel_path == cp || rel_path.starts_with(&format!("{cp}/"))
    });
  }
  let in_manifest_dir = manifest_rel.is_empty()
    || rel_path == manifest_rel
    || rel_path.starts_with(&format!("{manifest_rel}/"));
  in_manifest_dir
    && (rel_path.ends_with(".rs")
      || rel_path.ends_with("Cargo.toml")
      || rel_path.ends_with("Cargo.lock"))
}

/// Captures git branch, commit, dirty files, and whether declared code paths have uncommitted edits.
pub fn collect_git_provenance(project: &LoadedProject) -> GitProvenance {
  let repo_root = &project.repo_root;
  let run_git_raw = |args: &[&str]| -> Option<String> {
    let out = Command::new("git")
      .current_dir(repo_root)
      .args(args)
      .output()
      .ok()?;
    if out.status.success() {
      Some(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
      None
    }
  };
  let run_git = |args: &[&str]| -> Option<String> {
    run_git_raw(args).map(|s| s.trim().to_string())
  };

  let branch = run_git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_else(|| "detached".into());
  let commit = run_git(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_else(|| "uncommitted".into());
  let porcelain = run_git_raw(&["status", "--porcelain=v1", "-z", "-uall"]).unwrap_or_default();

  let manifest_rel = project
    .manifest_dir
    .strip_prefix(repo_root)
    .ok()
    .map(|p| p.to_string_lossy().replace('\\', "/"))
    .unwrap_or_default();

  let mut dirty_files = Vec::new();
  let mut node_code_changed = false;

  let mut entries = porcelain.split('\0').peekable();
  while let Some(entry) = entries.next() {
    if entry.len() < 4 {
      continue;
    }
    let xy = &entry[..2];
    let status = xy.trim().to_string();
    let rel_path = entry[3..]
      .replace('\\', "/")
      .trim_end_matches('/')
      .to_string();
    // Renames/copies in `-z` format follow with a second NUL-terminated source path.
    let orig_path = if xy.starts_with('R')
      || xy.starts_with('C')
      || xy.ends_with('R')
      || xy.ends_with('C')
    {
      entries
        .next()
        .map(|s| s.replace('\\', "/").trim_end_matches('/').to_string())
    } else {
      None
    };
    if rel_path.starts_with(".artflow/") || rel_path == ".artflow" {
      continue;
    }
    if matches_code_path(&rel_path, &project.code_paths, &manifest_rel)
      || orig_path
        .as_deref()
        .is_some_and(|p| matches_code_path(p, &project.code_paths, &manifest_rel))
    {
      node_code_changed = true;
    }
    let diff_excerpt = if rel_path.ends_with(".yml")
      || rel_path.ends_with(".yaml")
      || rel_path.ends_with(".txt")
      || rel_path.ends_with(".md")
    {
      run_git(&["diff", "--unified=1", "--", &rel_path])
        .unwrap_or_default()
        .lines()
        .take(24)
        .collect::<Vec<_>>()
        .join("\n")
    } else {
      String::new()
    };
    dirty_files.push(DirtyFileDiff {
      path: rel_path,
      status,
      diff_excerpt,
    });
  }

  GitProvenance {
    worktree: clean_display_path(repo_root),
    branch,
    commit,
    dirty: !dirty_files.is_empty(),
    node_code_changed,
    dirty_files,
  }
}

/// Stable SHA-256 of the running executable, used ONLY for local disposable work keys
/// so recompiling Rust node code invalidates stale local caches automatically while repeated
/// builds with the same binary hit cache cleanly.
/// Never included in paid provider request digests or `artflow.lock`.
fn current_exe_fingerprint() -> &'static str {
  static FP: OnceLock<String> = OnceLock::new();
  FP.get_or_init(|| {
    std::env::current_exe()
      .ok()
      .and_then(|p| fs::read(p).ok())
      .map(|bytes| sha256_hex(&bytes))
      .unwrap_or_else(|| "unknown-exe".into())
  })
}

pub(crate) fn compute_local_work_key(
  node: &ResolvedNode,
  input_digests: &BTreeMap<String, Vec<String>>,
  loader_digest: Option<&str>,
) -> Result<String> {
  let code_fp = if node.execution_class == ExecutionClass::Local {
    Some(current_exe_fingerprint())
  } else {
    None
  };
  let obj = json!({
    "uses": node.uses,
    "code_fp": code_fp,
    "params": node.params,
    "inputs": input_digests,
    "loader_digest": loader_digest,
  });
  Ok(sha256_hex(&canonical_json_bytes(&obj)?))
}

/// Executes a registered `LoaderNode` by reading all statically declared files
/// (`resolved_files` / `resolved_file`), verifying none are unresolved LFS pointers,
/// and invoking `LoaderNode::load` with no raw filesystem handles.
pub(crate) fn execute_loader_node(
  node: &ResolvedNode,
  registry: &NodeRegistry,
) -> Result<(crate::graph::NodeOutput, String)> {
  let loader = registry.loader_node(&node.uses).ok_or_else(|| {
    ArtflowError::Other(format!("Missing loader node implementation `{}`", node.uses))
  })?;

  let paths: Vec<&PathBuf> = if !node.resolved_files.is_empty() {
    node.resolved_files.iter().collect()
  } else if let Some(path) = &node.resolved_file {
    vec![path]
  } else {
    return Err(ArtflowError::Other(format!(
      "Loader node `{}` has no resolved files",
      node.id
    )));
  };

  let mut files = Vec::with_capacity(paths.len());
  for (idx, path) in paths.iter().enumerate() {
    let bytes = fs::read(path).map_err(|e| ArtflowError::io(path, e))?;
    crate::graph::check_not_lfs_pointer(path, &bytes)?;
    let sha256 = sha256_hex(&bytes);
    let rel = node
      .display_files
      .get(idx)
      .cloned()
      .or_else(|| node.display_file.clone())
      .unwrap_or_else(|| clean_display_path(path));
    files.push(LoadedFile { rel, bytes, sha256 });
  }

  let ctx = LoaderContext {
    node_id: &node.id,
    files: &files,
    params: &node.params,
  };
  loader.load(&ctx)
}

fn primary_preview_png(outputs: &BTreeMap<String, StoredValueMeta>) -> Option<String> {
  for preferred in ["rgba", "sheet", "sprite", "image"] {
    if let Some(StoredValueMeta::Image { png_sha256, .. }) = outputs.get(preferred) {
      return Some(png_sha256.clone());
    }
  }
  for meta in outputs.values() {
    if let StoredValueMeta::Image { png_sha256, .. } = meta {
      return Some(png_sha256.clone());
    }
  }
  None
}

fn diff_reasons_against_previous(
  node: &ResolvedNode,
  work_key: &str,
  prev_run: Option<&RunRecord>,
  changed_upstream: &[String],
  node_code_changed: bool,
) -> Vec<String> {
  let mut reasons = Vec::new();
  if node_code_changed && node.execution_class == ExecutionClass::Local {
    reasons.push("NODE CODE CHANGED".into());
  }
  let Some(prev) = prev_run.and_then(|r| r.nodes.get(&node.id)) else {
    reasons.push("new".into());
    return reasons;
  };
  if prev.work_key == work_key {
    if reasons.is_empty() {
      reasons.push("unchanged".into());
    }
    return reasons;
  }
  if let Some(disp) = &node.display_file {
    reasons.push(format!("changed: {disp}"));
  }
  if let Some(prev_node) = prev_run.and_then(|r| r.graph.nodes.get(&node.id)) {
    for (k, v) in &node.params {
      if prev_node.params.get(k) != Some(v) {
        reasons.push(format!("changed param: {k}"));
      }
    }
  }
  for up in changed_upstream {
    reasons.push(format!("upstream changed: {up}"));
  }
  if reasons.is_empty() {
    reasons.push("changed".into());
  }
  reasons
}

/// Computes a pure offline dry-run plan for `<pipeline>:<target>` without running heavy nodes or network calls.
pub fn plan_target(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  selector: &str,
) -> Result<PlanReport> {
  let (pipeline_id, target_name) = parse_target_selector(selector)?;
  let pipeline = project
    .pipelines
    .get(pipeline_id)
    .ok_or_else(|| ArtflowError::Other(format!("Pipeline `{pipeline_id}` not found")))?;
  let (target, ordered) = pipeline.ancestors_for_target(target_name)?;
  let preview = pipeline.nodes[&target.node].preview_only;
  let provenance = collect_git_provenance(project);
  let prev_run = store.latest_run(pipeline_id, Some(target_name))?;
  let lock = load_lockfile(pipeline)?;

  let mut items = Vec::with_capacity(ordered.len());
  let mut known_digests: BTreeMap<(String, String), String> = BTreeMap::new();
  let mut dirty_nodes: BTreeSet<String> = BTreeSet::new();

  for node_id in &ordered {
    let node = &pipeline.nodes[node_id];
    let changed_up: Vec<String> = node
      .bindings
      .values()
      .flatten()
      .filter(|r| dirty_nodes.contains(&r.node))
      .map(|r| r.node.clone())
      .collect::<BTreeSet<_>>()
      .into_iter()
      .collect();

    match node.execution_class {
      ExecutionClass::Loader => {
        let (out, loader_digest) = execute_loader_node(node, registry)?;
        let wk = compute_local_work_key(node, &BTreeMap::new(), Some(&loader_digest))?;
        let cached = store.get_work(&wk)?.is_some();
        let reasons = diff_reasons_against_previous(
          node,
          &wk,
          prev_run.as_ref(),
          &changed_up,
          false,
        );
        if !cached
          || prev_run
            .as_ref()
            .and_then(|r| r.nodes.get(node_id))
            .is_some_and(|p| p.work_key != wk)
        {
          dirty_nodes.insert(node_id.clone());
        }
        for (sock, val) in out.values {
          let meta = StoredValueMeta::from_value_dry(&val)?;
          known_digests.insert((node_id.clone(), sock), meta.content_digest()?);
        }
        items.push(PlanNodeItem {
          node_id: node_id.clone(),
          uses: node.uses.clone(),
          execution_class: node.execution_class,
          action: if cached { "cached" } else { "load" }.into(),
          work_key: Some(wk),
          reasons,
        });
      }
      ExecutionClass::Local => {
        let mut input_digests = BTreeMap::new();
        let mut all_known = true;
        for (sock, refs) in &node.bindings {
          let mut digs = Vec::with_capacity(refs.len());
          for r in refs {
            if let Some(d) = known_digests.get(&(r.node.clone(), r.socket.clone())) {
              digs.push(d.clone());
            } else {
              all_known = false;
            }
          }
          input_digests.insert(sock.clone(), digs);
        }
        if all_known {
          let wk = compute_local_work_key(node, &input_digests, None)?;
          if let Some(entry) = store.get_work(&wk)? {
            for (sock, meta) in &entry.outputs {
              known_digests.insert((node_id.clone(), sock.clone()), meta.content_digest()?);
            }
            if prev_run
              .as_ref()
              .and_then(|r| r.nodes.get(node_id))
              .is_some_and(|p| p.work_key != wk)
            {
              dirty_nodes.insert(node_id.clone());
            }
            let reasons = diff_reasons_against_previous(
              node,
              &wk,
              prev_run.as_ref(),
              &changed_up,
              provenance.node_code_changed,
            );
            items.push(PlanNodeItem {
              node_id: node_id.clone(),
              uses: node.uses.clone(),
              execution_class: node.execution_class,
              action: "cached".into(),
              work_key: Some(wk),
              reasons,
            });
          } else {
            dirty_nodes.insert(node_id.clone());
            let reasons = diff_reasons_against_previous(
              node,
              &wk,
              prev_run.as_ref(),
              &changed_up,
              provenance.node_code_changed,
            );
            items.push(PlanNodeItem {
              node_id: node_id.clone(),
              uses: node.uses.clone(),
              execution_class: node.execution_class,
              action: "build".into(),
              work_key: Some(wk),
              reasons,
            });
          }
        } else {
          dirty_nodes.insert(node_id.clone());
          let mut reasons: Vec<String> = changed_up
            .iter()
            .map(|u| format!("upstream pending: {u}"))
            .collect();
          if provenance.node_code_changed {
            reasons.push("NODE CODE CHANGED".into());
          }
          items.push(PlanNodeItem {
            node_id: node_id.clone(),
            uses: node.uses.clone(),
            execution_class: node.execution_class,
            action: "build".into(),
            work_key: None,
            reasons,
          });
        }
      }
      ExecutionClass::Provider => {
        let pinned = lock.pins.values().any(|p| p.node == *node_id);
        let action = if preview {
          "check_archived_preview"
        } else if pinned {
          "pinned_replay_or_check"
        } else {
          "blocked_paid_required"
        };
        dirty_nodes.insert(node_id.clone());
        items.push(PlanNodeItem {
          node_id: node_id.clone(),
          uses: node.uses.clone(),
          execution_class: node.execution_class,
          action: action.into(),
          work_key: None,
          reasons: vec![if preview {
            "Check for an exact archived generation or matching pin".into()
          } else if pinned {
            "pinned in artflow.lock (replayed offline if upstream matches)".into()
          } else {
            "unpinned paid node (use `artflow prepare` to inspect request)".into()
          }],
        });
      }
    }
  }

  Ok(PlanReport {
    project_id: project.manifest.project_id.clone(),
    pipeline_id: pipeline_id.to_string(),
    target: target_name.to_string(),
    provenance,
    nodes: items,
  })
}

pub struct BuildOptions {
  pub no_cache: bool,
  pub materialize: bool,
}

impl Default for BuildOptions {
  fn default() -> Self {
    Self {
      no_cache: false,
      materialize: true,
    }
  }
}

/// Runs local nodes for `<pipeline>:<target>` offline (never sends any paid network request).
/// Regular builds require exact pins. Terminal studies can also use an exact archived result.
pub fn build_target(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  selector: &str,
  opts: &BuildOptions,
) -> Result<(RunRecord, BTreeMap<(String, String), Value>)> {
  let (run, values, _) = execute_graph(project, registry, store, selector, opts, None, None)?;
  Ok((run, values))
}

enum Replay<'a> {
  Archived { attempt: &'a str, sha: &'a str },
  Pinned(&'a PinnedEntry),
}

enum DispatchBackend<'a> {
  Secrets(&'a SecretStore, bool),
  Adapter(&'a dyn ProviderAdapter),
}

fn latest_preview<'a>(
  archive: &'a [AttemptRecord],
  project: &str,
  worktree: &str,
  node: &str,
  digest: &str,
) -> Option<Replay<'a>> {
  archive
    .iter()
    .filter(|a| {
      a.project_id == project
        && a.provenance.worktree == worktree
        && a.node_id == node
        && a.request_digest == digest
        && a.outcome == AttemptOutcome::Succeeded
    })
    .filter_map(|a| Some((a, a.output_png_sha256.as_deref()?)))
    .max_by_key(|(a, _)| (a.dispatched_at, &a.attempt_id))
    .map(|(a, sha)| Replay::Archived {
      attempt: &a.attempt_id,
      sha,
    })
}

fn gather_node_inputs(
  node: &ResolvedNode,
  live_values: &BTreeMap<(String, String), Value>,
) -> Result<BTreeMap<String, Value>> {
  let mut resolved_inputs = BTreeMap::new();
  for (sock, refs) in &node.bindings {
    let sock_spec = node
      .inputs
      .iter()
      .find(|s| &s.name == sock)
      .ok_or_else(|| ArtflowError::Other(format!("Missing validated socket `{sock}`")))?;
    let mut vals = Vec::with_capacity(refs.len());
    for r in refs {
      let val = live_values
        .get(&(r.node.clone(), r.socket.clone()))
        .ok_or_else(|| {
          ArtflowError::Other(format!(
            "Missing evaluated input `{}.{}` for node `{}`",
            r.node, r.socket, node.id
          ))
        })?;
      vals.push(val.clone());
    }
    let val = if matches!(sock_spec.value_type, crate::value::ValueType::List(_))
      && (refs.len() != 1 || !matches!(vals.first(), Some(Value::List(_))))
    {
      Value::List(vals)
    } else {
      vals
        .into_iter()
        .next()
        .ok_or_else(|| ArtflowError::Other(format!("Empty binding for socket `{sock}`")))?
    };
    resolved_inputs.insert(sock.clone(), val);
  }
  Ok(resolved_inputs)
}

fn freeze_provider_from_live<'a>(
  node: &ResolvedNode,
  registry: &'a NodeRegistry,
  live_values: &BTreeMap<(String, String), Value>,
) -> Result<(FrozenProviderRequest, &'a dyn ProviderNode)> {
  let provider = registry.provider_node(&node.uses).ok_or_else(|| {
    ArtflowError::PaidBlocked(format!("Unsupported provider node `{}`", node.uses))
  })?;
  let resolved_inputs = gather_node_inputs(node, live_values)?;
  let ctx = ProviderContext {
    node,
    inputs: &resolved_inputs,
    params: &node.params,
  };
  let frozen = provider.freeze_request(&ctx)?;
  Ok((frozen, provider.as_ref()))
}

fn execute_graph(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  selector: &str,
  opts: &BuildOptions,
  selected: Option<&str>,
  dispatch: Option<(&GenerateOptions, DispatchBackend<'_>)>,
) -> Result<(
  RunRecord,
  BTreeMap<(String, String), Value>,
  Option<AttemptRecord>,
)> {
  let mut paid_attempt = None;
  let (pipeline_id, target_name) = parse_target_selector(selector)?;
  let pipeline = project
    .pipelines
    .get(pipeline_id)
    .ok_or_else(|| ArtflowError::Other(format!("Pipeline `{pipeline_id}` not found")))?;
  let (target_ref, ordered) =
    if let Some(id) = selected.filter(|_| !pipeline.targets.contains_key(target_name)) {
      let ordered = pipeline.ancestors_for_node(id)?;
      let output = pipeline.nodes[id]
        .outputs
        .first()
        .ok_or_else(|| ArtflowError::Other(format!("Node {id} has no output")))?;
      (
        crate::graph::SocketRef {
          node: id.into(),
          socket: output.name.clone(),
        },
        ordered,
      )
    } else {
      pipeline.ancestors_for_target(target_name)?
    };
  let provenance = collect_git_provenance(project);
  let prev_run = store.latest_run(pipeline_id, Some(target_name))?;
  let lock = load_lockfile(pipeline)?;

  let preview = pipeline.nodes[&target_ref.node].preview_only;
  let archive = if preview {
    store.list_attempts(Some(pipeline_id))?
  } else {
    Vec::new()
  };

  let run_id = format!("run-{}", &Uuid::new_v4().simple().to_string()[..12]);
  let started_at = Utc::now();

  let _ = store.append_event(
    "run_started",
    pipeline_id,
    Some(&run_id),
    None,
    json!({
      "target": target_name,
      "branch": provenance.branch,
      "commit": provenance.commit,
      "dirty": provenance.dirty,
      "node_code_changed": provenance.node_code_changed,
    }),
  );

  struct RunFinishGuard<'a> {
    store: &'a Store,
    pipeline_id: &'a str,
    run_id: String,
    target_name: &'a str,
    active_node: Option<String>,
    armed: bool,
  }
  impl Drop for RunFinishGuard<'_> {
    fn drop(&mut self) {
      if !self.armed {
        return;
      }
      if let Some(node_id) = &self.active_node {
        let _ = self.store.append_event(
          "node_finished",
          self.pipeline_id,
          Some(&self.run_id),
          Some(node_id),
          json!({ "status": "failed" }),
        );
      }
      let _ = self.store.append_event(
        "run_finished",
        self.pipeline_id,
        Some(&self.run_id),
        None,
        json!({ "status": "failed", "target": self.target_name }),
      );
    }
  }
  let mut run_guard = RunFinishGuard {
    store,
    pipeline_id,
    run_id: run_id.clone(),
    target_name,
    active_node: None,
    armed: true,
  };

  let mut live_values: BTreeMap<(String, String), Value> = BTreeMap::new();
  let mut live_metas: BTreeMap<(String, String), StoredValueMeta> = BTreeMap::new();
  let mut node_records: BTreeMap<String, NodeRunRecord> = BTreeMap::new();
  let mut changed_nodes: BTreeSet<String> = BTreeSet::new();
  let mut failed_or_blocked = false;
  let mut overall_status = "succeeded".to_string();

  for node_id in &ordered {
    let node = &pipeline.nodes[node_id];
    let force_run = opts.no_cache || selected == Some(node_id.as_str());
    let t0 = Instant::now();

    let blocked_by: Vec<String> = node
      .bindings
      .values()
      .flatten()
      .filter(|r| {
        node_records
          .get(&r.node)
          .is_some_and(|rec| matches!(rec.status, NodeStatus::Failed | NodeStatus::Blocked))
      })
      .map(|r| r.node.clone())
      .collect();

    if !blocked_by.is_empty() {
      failed_or_blocked = true;
      overall_status = "blocked".into();
      let rec = NodeRunRecord {
        node_id: node_id.clone(),
        uses: node.uses.clone(),
        status: NodeStatus::Blocked,
        work_key: String::new(),
        request_digest: None,
        change_reasons: vec![format!("blocked by upstream: {}", blocked_by.join(", "))],
        elapsed_ms: 0,
        outputs: BTreeMap::new(),
        preview_png_sha256: None,
        metrics: BTreeMap::new(),
        diagnostics: blocked_by
          .iter()
          .flat_map(|id| &node_records[id].diagnostics)
          .filter(|d| d.code == "PREVIEW_UNAVAILABLE")
          .cloned()
          .collect(),
        error: None,
      };
      let _ = store.append_event(
        "node_finished",
        pipeline_id,
        Some(&run_id),
        Some(node_id),
        json!({ "status": rec.status }),
      );
      node_records.insert(node_id.clone(), rec);
      continue;
    }

    run_guard.active_node = Some(node_id.clone());
    let _ = store.append_event(
      "node_started",
      pipeline_id,
      Some(&run_id),
      Some(node_id),
      json!({ "uses": node.uses }),
    );

    let changed_up: Vec<String> = node
      .bindings
      .values()
      .flatten()
      .filter(|r| changed_nodes.contains(&r.node))
      .map(|r| r.node.clone())
      .collect::<BTreeSet<_>>()
      .into_iter()
      .collect();

    match node.execution_class {
      ExecutionClass::Loader => match execute_loader_node(node, registry).and_then(|(out, digest)| {
        for sock in &node.outputs {
          if !sock.optional && !out.values.contains_key(&sock.name) {
            return Err(ArtflowError::NodeExecution {
              node: node.id.clone(),
              node_type: node.uses.clone(),
              message: format!("Loader omitted declared output socket `{}`", sock.name),
            });
          }
        }
        Ok((out, digest))
      }) {
        Ok((out, loader_digest)) => {
          let wk = compute_local_work_key(node, &BTreeMap::new(), Some(&loader_digest))?;
          let reasons =
            diff_reasons_against_previous(node, &wk, prev_run.as_ref(), &changed_up, false);
          let cached = !force_run && store.get_work(&wk)?.is_some();
          let mut stored_outputs = BTreeMap::new();
          for (sock, val) in out.values {
            let meta = store.store_value(&val)?;
            live_metas.insert((node_id.clone(), sock.clone()), meta.clone());
            live_values.insert((node_id.clone(), sock.clone()), val);
            stored_outputs.insert(sock, meta);
          }
          let preview = primary_preview_png(&stored_outputs);
          let entry = CachedWorkEntry {
            work_key: wk.clone(),
            uses: node.uses.clone(),
            created_at: Utc::now(),
            outputs: stored_outputs.clone(),
            preview_png_sha256: preview.clone(),
            metrics: out.metrics.clone(),
            diagnostics: out.diagnostics.clone(),
          };
          store.put_work(&entry)?;
          if prev_run
            .as_ref()
            .and_then(|r| r.nodes.get(node_id))
            .is_some_and(|p| p.work_key != wk)
          {
            changed_nodes.insert(node_id.clone());
          }
          let rec = NodeRunRecord {
            node_id: node_id.clone(),
            uses: node.uses.clone(),
            status: if cached {
              NodeStatus::Cached
            } else {
              NodeStatus::Succeeded
            },
            work_key: wk,
            request_digest: None,
            change_reasons: reasons,
            elapsed_ms: t0.elapsed().as_millis() as u64,
            outputs: stored_outputs,
            preview_png_sha256: preview.clone(),
            metrics: out.metrics,
            diagnostics: out.diagnostics,
            error: None,
          };
          let _ = store.append_event(
            "node_finished",
            pipeline_id,
            Some(&run_id),
            Some(node_id),
            json!({
              "status": rec.status,
              "elapsed_ms": rec.elapsed_ms,
              "preview_png_sha256": preview,
            }),
          );
          node_records.insert(node_id.clone(), rec);
        }
        Err(err) => {
          failed_or_blocked = true;
          overall_status = "failed".into();
          let rec = NodeRunRecord {
            node_id: node_id.clone(),
            uses: node.uses.clone(),
            status: NodeStatus::Failed,
            work_key: String::new(),
            request_digest: None,
            change_reasons: vec!["loader error".into()],
            elapsed_ms: t0.elapsed().as_millis() as u64,
            outputs: BTreeMap::new(),
            preview_png_sha256: None,
            metrics: BTreeMap::new(),
            diagnostics: vec![],
            error: Some(err.to_string()),
          };
          let _ = store.append_event(
            "node_finished",
            pipeline_id,
            Some(&run_id),
            Some(node_id),
            json!({ "status": rec.status, "error": rec.error }),
          );
          node_records.insert(node_id.clone(), rec);
        }
      },
      ExecutionClass::Local => {
        let mut input_digests = BTreeMap::new();
        let mut missing_upstream: Option<String> = None;
        for (sock, refs) in &node.bindings {
          let mut digs = Vec::with_capacity(refs.len());
          for r in refs {
            let Some(meta) = live_metas.get(&(r.node.clone(), r.socket.clone())) else {
              missing_upstream = Some(format!(
                "Upstream node `{}` did not produce output socket `{}`",
                r.node, r.socket
              ));
              break;
            };
            digs.push(meta.content_digest()?);
          }
          if missing_upstream.is_some() {
            break;
          }
          input_digests.insert(sock.clone(), digs);
        }
        if let Some(err_msg) = missing_upstream {
          failed_or_blocked = true;
          overall_status = "failed".into();
          let rec = NodeRunRecord {
            node_id: node_id.clone(),
            uses: node.uses.clone(),
            status: NodeStatus::Failed,
            work_key: String::new(),
            request_digest: None,
            change_reasons: vec!["missing upstream output".into()],
            elapsed_ms: t0.elapsed().as_millis() as u64,
            outputs: BTreeMap::new(),
            preview_png_sha256: None,
            metrics: BTreeMap::new(),
            diagnostics: vec![],
            error: Some(err_msg),
          };
          let _ = store.append_event(
            "node_finished",
            pipeline_id,
            Some(&run_id),
            Some(node_id),
            json!({ "status": rec.status, "error": rec.error }),
          );
          run_guard.active_node = None;
          node_records.insert(node_id.clone(), rec);
          continue;
        }
        let resolved_inputs = gather_node_inputs(node, &live_values)?;

        let wk = compute_local_work_key(node, &input_digests, None)?;
        let reasons = diff_reasons_against_previous(
          node,
          &wk,
          prev_run.as_ref(),
          &changed_up,
          provenance.node_code_changed,
        );

        let cached_entry = if !force_run {
          store.get_work(&wk)?
        } else {
          None
        };

        if let Some(entry) = cached_entry {
          for (sock, meta) in &entry.outputs {
            let val = store.load_value(meta)?;
            live_metas.insert((node_id.clone(), sock.clone()), meta.clone());
            live_values.insert((node_id.clone(), sock.clone()), val);
          }
          let rec = NodeRunRecord {
            node_id: node_id.clone(),
            uses: node.uses.clone(),
            status: NodeStatus::Cached,
            work_key: wk,
            request_digest: None,
            change_reasons: reasons,
            elapsed_ms: t0.elapsed().as_millis() as u64,
            outputs: entry.outputs,
            preview_png_sha256: entry.preview_png_sha256.clone(),
            metrics: entry.metrics,
            diagnostics: entry.diagnostics,
            error: None,
          };
          let _ = store.append_event(
            "node_finished",
            pipeline_id,
            Some(&run_id),
            Some(node_id),
            json!({
              "status": rec.status,
              "elapsed_ms": rec.elapsed_ms,
              "preview_png_sha256": rec.preview_png_sha256,
            }),
          );
          node_records.insert(node_id.clone(), rec);
        } else {
          let local_impl = registry.local_node(&node.uses).ok_or_else(|| {
            ArtflowError::Other(format!("Missing local node implementation `{}`", node.uses))
          })?;
          let ctx = NodeContext {
            node_id,
            inputs: &resolved_inputs,
            params: &node.params,
          };
          match local_impl.execute(&ctx).and_then(|out| {
            for sock in &node.outputs {
              if !sock.optional && !out.values.contains_key(&sock.name) {
                return Err(ArtflowError::NodeExecution {
                  node: node.id.clone(),
                  node_type: node.uses.clone(),
                  message: format!("Node omitted declared output socket `{}`", sock.name),
                });
              }
            }
            Ok(out)
          }) {
            Ok(out) => {
              let mut stored_outputs = BTreeMap::new();
              for (sock, val) in out.values {
                let meta = store.store_value(&val)?;
                live_metas.insert((node_id.clone(), sock.clone()), meta.clone());
                live_values.insert((node_id.clone(), sock.clone()), val);
                stored_outputs.insert(sock, meta);
              }
              let preview = primary_preview_png(&stored_outputs);
              let entry = CachedWorkEntry {
                work_key: wk.clone(),
                uses: node.uses.clone(),
                created_at: Utc::now(),
                outputs: stored_outputs.clone(),
                preview_png_sha256: preview.clone(),
                metrics: out.metrics.clone(),
                diagnostics: out.diagnostics.clone(),
              };
              store.put_work(&entry)?;
              changed_nodes.insert(node_id.clone());
              let rec = NodeRunRecord {
                node_id: node_id.clone(),
                uses: node.uses.clone(),
                status: NodeStatus::Succeeded,
                work_key: wk,
                request_digest: None,
                change_reasons: reasons,
                elapsed_ms: t0.elapsed().as_millis() as u64,
                outputs: stored_outputs,
                preview_png_sha256: preview.clone(),
                metrics: out.metrics,
                diagnostics: out.diagnostics,
                error: None,
              };
              let _ = store.append_event(
                "node_finished",
                pipeline_id,
                Some(&run_id),
                Some(node_id),
                json!({
                  "status": rec.status,
                  "elapsed_ms": rec.elapsed_ms,
                  "preview_png_sha256": preview,
                }),
              );
              node_records.insert(node_id.clone(), rec);
            }
            Err(err) => {
              failed_or_blocked = true;
              overall_status = "failed".into();
              let rec = NodeRunRecord {
                node_id: node_id.clone(),
                uses: node.uses.clone(),
                status: NodeStatus::Failed,
                work_key: wk,
                request_digest: None,
                change_reasons: reasons,
                elapsed_ms: t0.elapsed().as_millis() as u64,
                outputs: BTreeMap::new(),
                preview_png_sha256: None,
                metrics: BTreeMap::new(),
                diagnostics: vec![],
                error: Some(err.to_string()),
              };
              let _ = store.append_event(
                "node_finished",
                pipeline_id,
                Some(&run_id),
                Some(node_id),
                json!({ "status": rec.status, "error": rec.error }),
              );
              node_records.insert(node_id.clone(), rec);
            }
          }
        }
      }
      ExecutionClass::Provider => {
        let (frozen, provider_impl) = freeze_provider_from_live(node, registry, &live_values)?;
        let replay = latest_preview(
          &archive,
          &project.manifest.project_id,
          &provenance.worktree,
          node_id,
          &frozen.request_digest,
        )
        .or_else(|| {
          lock
            .pins
            .values()
            .find(|p| p.node == *node_id && p.request_digest == frozen.request_digest)
            .map(Replay::Pinned)
        });

        if let Some((options, backend)) = dispatch
          .as_ref()
          .filter(|_| selected == Some(node_id.as_str()))
        {
          if frozen.request_digest != options.expected_request_digest {
            return Err(ArtflowError::PaidBlocked(
              "The inputs changed. Review the updated request before confirming.".into(),
            ));
          }
          let att = match backend {
            DispatchBackend::Secrets(secrets, allow_env) => {
              let secret = provider_impl
                .secret_name()
                .and_then(|name| secrets.resolve_with_env(name, *allow_env));
              dispatch_prepared_with(
                project,
                store,
                &frozen,
                provenance.clone(),
                &run_id,
                options,
                secret.as_deref(),
                |req| provider_impl.dispatch(req, secret.as_deref()),
              )?
            }
            DispatchBackend::Adapter(adapter) => dispatch_prepared_with(
              project,
              store,
              &frozen,
              provenance.clone(),
              &run_id,
              options,
              None,
              |req| adapter.dispatch(req),
            )?,
          };
          let mut outputs = BTreeMap::new();
          let mut preview = None;
          let mut attempt_error = att.error.clone();
          let status = if att.outcome == AttemptOutcome::Succeeded {
            if let Some(h) = &att.output_png_sha256 {
              let bytes = store.get_blob(h)?;
              let (out_sock, val) = provider_impl.decode_output(&bytes)?;
              let meta = store.store_value(&val)?;
              live_values.insert((node_id.clone(), out_sock.clone()), val);
              live_metas.insert((node_id.clone(), out_sock.clone()), meta.clone());
              outputs.insert(out_sock, meta);
              preview = primary_preview_png(&outputs).or_else(|| Some(h.clone()));
              NodeStatus::Succeeded
            } else {
              failed_or_blocked = true;
              overall_status = "failed".into();
              attempt_error = Some("Provider reported success without output artifact".into());
              NodeStatus::Failed
            }
          } else {
            failed_or_blocked = true;
            overall_status = "failed".into();
            NodeStatus::Failed
          };
          let mut metrics = BTreeMap::new();
          metrics.insert("attempt_id".into(), json!(att.attempt_id));
          metrics.insert("model".into(), json!(att.model));
          let rec = NodeRunRecord {
            node_id: node_id.clone(),
            uses: node.uses.clone(),
            status,
            work_key: frozen.request_digest.clone(),
            request_digest: Some(frozen.request_digest),
            change_reasons: vec![format!("paid attempt {}", att.attempt_id)],
            elapsed_ms: t0.elapsed().as_millis() as u64,
            outputs,
            preview_png_sha256: preview.clone(),
            metrics,
            diagnostics: vec![],
            error: attempt_error,
          };
          let _ = store.append_event(
            "node_finished",
            pipeline_id,
            Some(&run_id),
            Some(node_id),
            json!({ "status": rec.status, "preview_png_sha256": preview }),
          );
          paid_attempt = Some(att);
          node_records.insert(node_id.clone(), rec);
        } else if selected == Some(node_id.as_str()) {
          overall_status = "prepared".into();
          node_records.insert(
            node_id.clone(),
            NodeRunRecord {
              node_id: node_id.clone(),
              uses: node.uses.clone(),
              status: NodeStatus::Prepared,
              work_key: frozen.request_digest.clone(),
              request_digest: Some(frozen.request_digest),
              elapsed_ms: t0.elapsed().as_millis() as u64,
              change_reasons: vec![],
              outputs: BTreeMap::new(),
              preview_png_sha256: None,
              metrics: BTreeMap::new(),
              diagnostics: vec![],
              error: None,
            },
          );
          let _ = store.append_event(
            "node_finished",
            pipeline_id,
            Some(&run_id),
            Some(node_id),
            json!({"status":"prepared"}),
          );
        } else if let Some(replay) = replay {
          let mut metrics = BTreeMap::new();
          let (raw_bytes, status, reason) = match replay {
            Replay::Archived { attempt, sha } => {
              metrics.insert("preview_attempt".into(), json!(attempt));
              (
                store.get_blob(sha)?,
                NodeStatus::Cached,
                format!("preview from archived attempt {attempt}"),
              )
            }
            Replay::Pinned(pin) => {
              metrics.insert("pinned_attempt".into(), json!(pin.attempt_id));
              metrics.insert("original_file".into(), json!(pin.original_file));
              (
                read_verified_original(pipeline, pin)?,
                NodeStatus::PinnedReplay,
                format!("replayed pin {}", pin.attempt_id),
              )
            }
          };
          let (out_sock, val) = provider_impl.decode_output(&raw_bytes)?;
          let meta = store.store_value(&val)?;
          live_values.insert((node_id.clone(), out_sock.clone()), val);
          live_metas.insert((node_id.clone(), out_sock.clone()), meta.clone());
          let mut outputs = BTreeMap::new();
          outputs.insert(out_sock, meta);
          let preview_sha = primary_preview_png(&outputs);
          let rec = NodeRunRecord {
            node_id: node_id.clone(),
            uses: node.uses.clone(),
            status,
            work_key: frozen.request_digest.clone(),
            request_digest: Some(frozen.request_digest),
            change_reasons: vec![reason],
            elapsed_ms: t0.elapsed().as_millis() as u64,
            outputs,
            preview_png_sha256: preview_sha.clone(),
            metrics,
            diagnostics: vec![],
            error: None,
          };
          let _ = store.append_event(
            "node_finished",
            pipeline_id,
            Some(&run_id),
            Some(node_id),
            json!({ "status": rec.status, "preview_png_sha256": preview_sha }),
          );
          node_records.insert(node_id.clone(), rec);
        } else {
          failed_or_blocked = true;
          overall_status = "blocked".into();
          let existing = store.attempts_matching_request(&frozen.request_digest)?;
          let hint = if preview {
            format!("{} has no saved image matching its current inputs.", node.title)
          } else if existing.is_empty() {
            format!(
              "No pinned result for request `{}`. Run `artflow prepare {}:{}` to review inputs.",
              &frozen.request_digest[..12],
              pipeline_id,
              target_name
            )
          } else {
            format!(
              "Unpinned paid node, but {} matching archived attempt(s) exist (latest: `{}`). Inspect or run `artflow pin {}:{} --attempt {}`.",
              existing.len(),
              existing[0].attempt_id,
              pipeline_id,
              target_name,
              existing[0].attempt_id
            )
          };
          let mut metrics = BTreeMap::new();
          metrics.insert("matching_archived_attempts".into(), json!(existing.len()));
          metrics.insert(
            "input_image_count".into(),
            json!(frozen.input_image_sha256s.len()),
          );
          let rec = NodeRunRecord {
            node_id: node_id.clone(),
            uses: node.uses.clone(),
            status: NodeStatus::Blocked,
            work_key: frozen.request_digest.clone(),
            request_digest: Some(frozen.request_digest),
            change_reasons: vec![if preview {
              "awaiting a matching image"
            } else {
              "awaiting pinned paid output"
            }
            .into()],
            elapsed_ms: t0.elapsed().as_millis() as u64,
            outputs: BTreeMap::new(),
            preview_png_sha256: None,
            metrics,
            diagnostics: vec![crate::graph::Diagnostic {
              severity: "warning".into(),
              code: if preview {
                "PREVIEW_UNAVAILABLE"
              } else {
                "PAID_UNPINNED"
              }
              .into(),
              message: hint,
            }],
            error: None,
          };
          let _ = store.append_event(
            "node_finished",
            pipeline_id,
            Some(&run_id),
            Some(node_id),
            json!({ "status": rec.status }),
          );
          node_records.insert(node_id.clone(), rec);
        }
      }
    }
    run_guard.active_node = None;
  }

  let target_output = live_metas
    .get(&(target_ref.node.clone(), target_ref.socket.clone()))
    .cloned();

  // Materialize preview artifact into gitignored `<worktree>/.artflow/out/`.
  let mut materialized_outputs = BTreeMap::new();
  if opts.materialize && !failed_or_blocked {
    if let Some(meta) = &target_output {
      let safe_target = target_name.replace([':', '/', '\\', '.'], "_");
      let out_dir = project.repo_root.join(".artflow").join("out");
      if let Some((ext, bytes)) = materialize_output_bytes(store, meta)? {
        fs::create_dir_all(&out_dir).map_err(|e| ArtflowError::io(&out_dir, e))?;
        let out_path = out_dir.join(format!("{pipeline_id}_{safe_target}.{ext}"));
        Store::write_atomic(&out_path, &bytes, false)?;
        materialized_outputs.insert(selector.to_string(), clean_display_path(&out_path));
      }
    }
  }

  let run = RunRecord {
    run_id: run_id.clone(),
    project_id: project.manifest.project_id.clone(),
    pipeline_id: pipeline_id.to_string(),
    target: target_name.to_string(),
    started_at,
    finished_at: Utc::now(),
    status: overall_status,
    provenance,
    graph: pipeline.clone(),
    nodes: node_records,
    target_output,
    materialized_outputs,
  };
  store.save_run(&run)?;
  run_guard.armed = false;
  let _ = store.append_event(
    "run_finished",
    pipeline_id,
    Some(&run_id),
    None,
    json!({
      "status": run.status,
      "target": target_name,
      "materialized_outputs": run.materialized_outputs,
    }),
  );

  Ok((run, live_values, paid_attempt))
}

fn materialize_output_bytes(
  store: &Store,
  meta: &StoredValueMeta,
) -> Result<Option<(String, Vec<u8>)>> {
  match meta {
    StoredValueMeta::Image { png_sha256, .. } => Ok(Some(("png".into(), store.get_blob(png_sha256)?))),
    StoredValueMeta::Asset {
      blob_sha256,
      extension,
      ..
    } => {
      let ext = if extension.is_empty() {
        "bin".into()
      } else {
        extension.trim_start_matches('.').to_string()
      };
      Ok(Some((ext, store.get_blob(blob_sha256)?)))
    }
    _ => Ok(None),
  }
}

fn exportable_output_bytes(store: &Store, meta: &StoredValueMeta) -> Result<(String, Vec<u8>)> {
  match meta {
    StoredValueMeta::Image { png_sha256, .. } => {
      Ok((png_sha256.clone(), store.get_blob(png_sha256)?))
    }
    StoredValueMeta::Asset { blob_sha256, .. } => {
      Ok((blob_sha256.clone(), store.get_blob(blob_sha256)?))
    }
    StoredValueMeta::Text { blob_sha256, .. } => {
      Ok((blob_sha256.clone(), store.get_blob(blob_sha256)?))
    }
    StoredValueMeta::Params { json_sha256 } => {
      Ok((json_sha256.clone(), store.get_blob(json_sha256)?))
    }
    _ => Err(ArtflowError::Verification(
      "Export target did not produce an exportable artifact (image, asset, text, or params)".into(),
    )),
  }
}

/// Runs local dependencies of a provider target, freezes the exact payload, saves a preparation,
/// and emits a `prep_created` event. Zero network calls.
pub fn prepare_paid_target(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  selector: &str,
) -> Result<(PrepRecord, FrozenProviderRequest)> {
  let (pipeline_id, target_name) = parse_target_selector(selector)?;
  let pipeline = project
    .pipelines
    .get(pipeline_id)
    .ok_or_else(|| ArtflowError::Other(format!("Pipeline `{pipeline_id}` not found")))?;
  let (target_ref, _) = pipeline.ancestors_for_target(target_name)?;
  let target_node = &pipeline.nodes[&target_ref.node];
  if target_node.execution_class != ExecutionClass::Provider {
    return Err(ArtflowError::PaidBlocked(format!(
      "Target `{selector}` resolves to local node `{}` ({}), not a paid provider node",
      target_node.id, target_node.uses
    )));
  }

  let (run, live_values) = build_target(
    project,
    registry,
    store,
    selector,
    &BuildOptions {
      no_cache: false,
      materialize: false,
    },
  )?;

  for (id, rec) in &run.nodes {
    if id != &target_node.id && rec.status == NodeStatus::Failed {
      return Err(ArtflowError::Other(format!(
        "Cannot prepare `{selector}`: upstream node `{id}` failed ({})",
        rec.error.as_deref().unwrap_or("unknown error")
      )));
    }
  }

  let (frozen, provider_impl) = freeze_provider_from_live(target_node, registry, &live_values)?;
  let prep = record_preparation(store, &run, target_node, &frozen, &provider_impl.price_note())?;
  Ok((prep, frozen))
}

fn record_preparation(
  store: &Store,
  run: &RunRecord,
  target_node: &ResolvedNode,
  frozen: &FrozenProviderRequest,
  price_note: &str,
) -> Result<PrepRecord> {
  let pipeline_id = &run.pipeline_id;
  let target_name = &run.target;
  let _ = store.put_blob(frozen.prompt_text.as_bytes())?;
  for png in &frozen.input_pngs {
    let _ = store.put_blob(png)?;
  }

  let matching_attempts: Vec<String> = store
    .attempts_matching_request(&frozen.request_digest)?
    .into_iter()
    .map(|a| a.attempt_id)
    .collect();

  let raw_id = Uuid::new_v4().simple().to_string();
  let prep_id = format!("prep-{}", &raw_id[..10]);
  let confirm_code = raw_id[10..14].to_ascii_uppercase();
  let prompt_preview: String = frozen.prompt_text.chars().take(240).collect();
  let estimated_cost = estimate_preflight_cost(
    &frozen.model,
    frozen.prompt_text.len(),
    frozen.input_pngs.len(),
    &frozen.params,
  );
  let resolved_price_note = if estimated_cost.is_some() {
    format_preflight_price_note(
      &frozen.model,
      frozen.prompt_text.len(),
      frozen.input_pngs.len(),
      &frozen.params,
    )
  } else {
    price_note.to_string()
  };

  let prep = PrepRecord {
    prep_id: prep_id.clone(),
    confirm_code,
    project_id: run.project_id.clone(),
    pipeline_id: pipeline_id.to_string(),
    target: target_name.to_string(),
    node_id: target_node.id.clone(),
    created_at: Utc::now(),
    worktree: run.provenance.worktree.clone(),
    branch: run.provenance.branch.clone(),
    commit: run.provenance.commit.clone(),
    dirty: run.provenance.dirty,
    provider: frozen.provider.clone(),
    endpoint: frozen.endpoint.clone(),
    model: frozen.model.clone(),
    request_digest: frozen.request_digest.clone(),
    prompt_sha256: frozen.prompt_sha256.clone(),
    prompt_preview,
    input_image_sha256s: frozen.input_image_sha256s.clone(),
    params: frozen.params.clone(),
    matching_attempts,
    price_note: resolved_price_note,
    estimated_cost,
    run_id: run.run_id.clone(),
  };

  store.save_prep(&prep)?;
  let _ = store.append_event(
    "prep_created",
    pipeline_id,
    Some(&run.run_id),
    Some(&target_node.id),
    json!({
      "prep_id": prep.prep_id,
      "request_digest": prep.request_digest,
      "input_image_sha256s": prep.input_image_sha256s,
    }),
  );

  Ok(prep)
}

/// Executes a single prepared paid generation with all guardrails enforced using the registered `ProviderNode`.
pub fn generate_paid_target_with_secrets(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  selector: &str,
  opts: &GenerateOptions,
  secrets: &SecretStore,
  allow_env_secrets: bool,
) -> Result<AttemptRecord> {
  let (pipeline_id, target_name) = parse_target_selector(selector)?;
  let pipeline = project
    .pipelines
    .get(pipeline_id)
    .ok_or_else(|| ArtflowError::Other(format!("Pipeline `{pipeline_id}` not found")))?;
  let (target_ref, _) = pipeline.ancestors_for_target(target_name)?;
  let target_node = &pipeline.nodes[&target_ref.node];
  if target_node.execution_class != ExecutionClass::Provider {
    return Err(ArtflowError::PaidBlocked(format!(
      "Target `{selector}` is not a paid provider node"
    )));
  }

  let (run, live_values) = build_target(
    project,
    registry,
    store,
    selector,
    &BuildOptions {
      no_cache: false,
      materialize: false,
    },
  )?;
  let (frozen, provider_impl) = freeze_provider_from_live(target_node, registry, &live_values)?;
  let secret = provider_impl
    .secret_name()
    .and_then(|name| secrets.resolve_with_env(name, allow_env_secrets));
  dispatch_prepared_with(
    project,
    store,
    &frozen,
    run.provenance,
    &run.run_id,
    opts,
    secret.as_deref(),
    |req| provider_impl.dispatch(req, secret.as_deref()),
  )
}

/// Executes a single prepared paid generation through an explicit `ProviderAdapter` (for tests).
pub fn generate_paid_target(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  selector: &str,
  opts: &GenerateOptions,
  adapter: &dyn ProviderAdapter,
) -> Result<AttemptRecord> {
  let (pipeline_id, target_name) = parse_target_selector(selector)?;
  let pipeline = project
    .pipelines
    .get(pipeline_id)
    .ok_or_else(|| ArtflowError::Other(format!("Pipeline `{pipeline_id}` not found")))?;
  let (target_ref, _) = pipeline.ancestors_for_target(target_name)?;
  let target_node = &pipeline.nodes[&target_ref.node];
  if target_node.execution_class != ExecutionClass::Provider {
    return Err(ArtflowError::PaidBlocked(format!(
      "Target `{selector}` is not a paid provider node"
    )));
  }

  let (run, live_values) = build_target(
    project,
    registry,
    store,
    selector,
    &BuildOptions {
      no_cache: false,
      materialize: false,
    },
  )?;
  let (frozen, _) = freeze_provider_from_live(target_node, registry, &live_values)?;
  dispatch_prepared_with(
    project,
    store,
    &frozen,
    run.provenance,
    &run.run_id,
    opts,
    None,
    |req| adapter.dispatch(req),
  )
}

/// Pins a succeeded archived attempt into `<pipeline-dir>/artflow.lock` and copies its
/// original artifact into `<pipeline-dir>/originals/<sha256>.png`.
/// Requires clean committed inputs whose current upstream request digest matches the attempt.
pub fn pin_attempt(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  selector: &str,
  attempt_id: &str,
  require_clean_git: bool,
) -> Result<PathBuf> {
  let (pipeline_id, target_name) = parse_target_selector(selector)?;
  let pipeline = project
    .pipelines
    .get(pipeline_id)
    .ok_or_else(|| ArtflowError::Other(format!("Pipeline `{pipeline_id}` not found")))?;
  let (target_ref, ordered) = pipeline.ancestors_for_target(target_name)?;
  let target_node = &pipeline.nodes[&target_ref.node];

  if require_clean_git {
    let prov = collect_git_provenance(project);
    let reachable_files: BTreeSet<String> = ordered
      .iter()
      .flat_map(|id| {
        let n = &pipeline.nodes[id];
        n.display_files
          .iter()
          .cloned()
          .chain(n.display_file.clone())
      })
      .collect();
    let pipe_rel = pipeline
      .path
      .strip_prefix(&project.repo_root)
      .unwrap_or(&pipeline.path)
      .to_string_lossy()
      .replace('\\', "/");
    for df in &prov.dirty_files {
      if df.path == pipe_rel || reachable_files.contains(&df.path) || prov.node_code_changed {
        return Err(ArtflowError::Verification(format!(
          "Cannot pin `{selector}` while reachable inputs or node code have uncommitted changes (`{}`). Commit your recipe changes first.",
          df.path
        )));
      }
    }
  }

  let attempt = store
    .find_attempt(attempt_id)?
    .ok_or_else(|| ArtflowError::Other(format!("Attempt `{attempt_id}` not found")))?;
  if attempt.outcome != AttemptOutcome::Succeeded {
    return Err(ArtflowError::Verification(format!(
      "Cannot pin attempt `{}` with outcome `{:?}` (must be succeeded)",
      attempt.attempt_id, attempt.outcome
    )));
  }
  let artifact_sha256 = attempt.output_png_sha256.clone().ok_or_else(|| {
    ArtflowError::Verification(format!(
      "Attempt `{}` has no archived output artifact",
      attempt.attempt_id
    ))
  })?;

  let (_, live_values) = build_target(
    project,
    registry,
    store,
    selector,
    &BuildOptions {
      no_cache: false,
      materialize: false,
    },
  )?;
  let (frozen, _) = freeze_provider_from_live(target_node, registry, &live_values)?;
  if frozen.request_digest != attempt.request_digest {
    return Err(ArtflowError::Verification(format!(
      "Attempt `{}` was built for request `{}` which does not match current graph request `{}`",
      attempt.attempt_id, attempt.request_digest, frozen.request_digest
    )));
  }

  let bytes = store.get_blob(&artifact_sha256)?;
  let pipe_dir = pipeline.path.parent().unwrap_or_else(|| Path::new("."));
  let orig_rel = format!("originals/{artifact_sha256}.png");
  let orig_path = pipe_dir.join(&orig_rel);
  Store::write_atomic(&orig_path, &bytes, true)?;

  let mut lock = load_lockfile(pipeline)?;
  lock.pins.insert(
    target_name.to_string(),
    PinnedEntry {
      node: target_node.id.clone(),
      request_digest: attempt.request_digest.clone(),
      attempt_id: attempt.attempt_id.clone(),
      artifact_sha256,
      original_file: orig_rel,
      provider: attempt.provider.clone(),
      model: attempt.model.clone(),
      provider_request_id: attempt.provider_request_id.clone(),
    },
  );
  let lock_path = save_lockfile(pipeline, &lock)?;
  let _ = store.append_event(
    "pin_updated",
    pipeline_id,
    None,
    Some(&target_node.id),
    json!({
      "target": target_name,
      "attempt_id": attempt.attempt_id,
    }),
  );
  Ok(lock_path)
}

/// Publishes a declared export destination from `artflow.yml` using offline deterministic execution.
pub fn export_target(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  selector: &str,
  require_locked: bool,
) -> Result<Vec<PathBuf>> {
  let matching: Vec<(&String, &crate::graph::ExportSpec)> = project
    .manifest
    .exports
    .iter()
    .filter(|(_, spec)| spec.target == selector)
    .collect();
  if matching.is_empty() {
    return Err(ArtflowError::Verification(format!(
      "No export destination declared for target `{selector}` in {}",
      project.manifest_path.display()
    )));
  }

  let (run, _) = build_target(
    project,
    registry,
    store,
    selector,
    &BuildOptions {
      no_cache: false,
      materialize: true,
    },
  )?;
  if run.status != "succeeded" {
    return Err(ArtflowError::Verification(format!(
      "Cannot export `{selector}`: build status is `{}`",
      run.status
    )));
  }
  if require_locked && run.provenance.dirty {
    return Err(ArtflowError::Verification(
      "Cannot run `--locked` export on a dirty checkout; commit your changes first".into(),
    ));
  }

  let target_meta = run.target_output.as_ref().ok_or_else(|| {
    ArtflowError::Verification(format!("Export target `{selector}` produced no output"))
  })?;
  let (_, out_bytes) = exportable_output_bytes(store, target_meta)?;

  let mut written = Vec::new();
  for (dest_rel, _) in matching {
    let dest = project.manifest_dir.join(dest_rel);
    Store::write_atomic(&dest, &out_bytes, false)?;
    written.push(dest);
  }
  Ok(written)
}

/// Mechanically verifies every declared export and every owned asset directory offline:
/// 1. Optionally rejects dirty checkouts when `require_locked` is true.
/// 2. Rebuilds every declared export target offline from YAML + pinned originals.
/// 3. Compares byte-exact SHA-256 against the file on disk.
/// 4. Fails if any Artflow-owned directory contains an unexpected/unmanaged file.
pub fn verify_locked_offline_checked(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  require_locked: bool,
) -> Result<Vec<String>> {
  if require_locked {
    let prov = collect_git_provenance(project);
    if prov.dirty {
      return Err(ArtflowError::Verification(
        "Cannot run `--locked` verify on a dirty checkout; commit your changes first".into(),
      ));
    }
  }

  let mut verified = Vec::new();
  let mut expected_owned_files: BTreeSet<PathBuf> = BTreeSet::new();

  for (dest_rel, spec) in &project.manifest.exports {
    let dest = crate::graph::normalize_lexical(&project.manifest_dir.join(dest_rel));
    if !dest.is_file() {
      return Err(ArtflowError::Verification(format!(
        "Declared export `{dest_rel}` (target `{}`) is missing on disk",
        spec.target
      )));
    }
    let canon_dest = fs::canonicalize(&dest).map_err(|e| ArtflowError::io(&dest, e))?;
    expected_owned_files.insert(canon_dest.clone());

    let (run, _) = build_target(
      project,
      registry,
      store,
      &spec.target,
      &BuildOptions {
        no_cache: true,
        materialize: false,
      },
    )?;
    if run.status != "succeeded" {
      return Err(ArtflowError::Verification(format!(
        "Export target `{}` failed offline rebuild (status: `{}`)",
        spec.target, run.status
      )));
    }
    let target_meta = run.target_output.as_ref().ok_or_else(|| {
      ArtflowError::Verification(format!(
        "Export target `{}` produced no output",
        spec.target
      ))
    })?;
    let (expected_sha, _) = exportable_output_bytes(store, target_meta)?;
    let disk_bytes = fs::read(&canon_dest).map_err(|e| ArtflowError::io(&canon_dest, e))?;
    let actual_sha = sha256_hex(&disk_bytes);
    if actual_sha != expected_sha {
      return Err(ArtflowError::Verification(format!(
        "Owned asset `{dest_rel}` does not match pipeline `{}` (disk: {}, pipeline: {}). Hand-edits or off-pipeline scripts are forbidden.",
        spec.target,
        &actual_sha[..12],
        &expected_sha[..12]
      )));
    }
    verified.push(format!("{dest_rel} == {} ({})", spec.target, &actual_sha[..12]));
  }

  // Enforce strict ownership: no unmanaged asset files inside declared owned_dirs.
  for dir_rel in &project.manifest.owned_dirs {
    let dir = project.manifest_dir.join(dir_rel);
    if !dir.is_dir() {
      continue;
    }
    for entry in fs::read_dir(&dir).map_err(|e| ArtflowError::io(&dir, e))? {
      let entry = entry.map_err(|e| ArtflowError::io(&dir, e))?;
      let path = entry.path();
      let is_hidden = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with('.'));
      if path.is_file() && !is_hidden {
        let canon = fs::canonicalize(&path).map_err(|e| ArtflowError::io(&path, e))?;
        if !expected_owned_files.contains(&canon) {
          return Err(ArtflowError::Verification(format!(
            "Unmanaged file `{}` found inside Artflow-owned directory `{dir_rel}`. All assets in owned directories must be declared exports.",
            path.display()
          )));
        }
      }
    }
  }

  Ok(verified)
}

pub fn verify_locked_offline(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
) -> Result<Vec<String>> {
  verify_locked_offline_checked(project, registry, store, false)
}

/// Compares two recorded runs (changed nodes, image metrics, and optional side-by-side diff sheet PNG).
pub fn diff_runs(
  project: &LoadedProject,
  store: &Store,
  run_a_id: &str,
  run_b_id: &str,
  write_sheet: bool,
) -> Result<(RunDiffReport, Option<ImageDiffResult>)> {
  let run_a = store
    .find_run(run_a_id)?
    .ok_or_else(|| ArtflowError::Other(format!("Run `{run_a_id}` not found")))?;
  let run_b = store
    .find_run(run_b_id)?
    .ok_or_else(|| ArtflowError::Other(format!("Run `{run_b_id}` not found")))?;

  let mut all_node_ids: BTreeSet<&String> = BTreeSet::new();
  all_node_ids.extend(run_a.nodes.keys());
  all_node_ids.extend(run_b.nodes.keys());

  let mut changed_nodes = Vec::new();
  for id in all_node_ids {
    let ka = run_a.nodes.get(id).map(|n| &n.work_key);
    let kb = run_b.nodes.get(id).map(|n| &n.work_key);
    if ka != kb {
      changed_nodes.push(id.clone());
    }
  }

  let mut img_diff_res = None;
  let mut image_diff_metrics = None;
  let mut diff_sheet_path = None;

  if let (
    Some(StoredValueMeta::Image { png_sha256: ha, .. }),
    Some(StoredValueMeta::Image { png_sha256: hb, .. }),
  ) = (&run_a.target_output, &run_b.target_output)
  {
    let img_a = ImageData::decode_png(&store.get_blob(ha)?)?;
    let img_b = ImageData::decode_png(&store.get_blob(hb)?)?;
    let res = compute_image_diff(&img_a, &img_b, &run_a.run_id, &run_b.run_id)?;
    image_diff_metrics = Some(json!({
      "identical": res.identical,
      "max_channel_delta": res.max_channel_delta,
      "mean_abs_delta": (res.mean_abs_delta * 10000.0).round() / 10000.0,
      "diff_pixel_pct": (res.diff_pixel_pct * 1000.0).round() / 1000.0,
    }));
    if write_sheet {
      let out_dir = project.repo_root.join(".artflow").join("out");
      fs::create_dir_all(&out_dir).map_err(|e| ArtflowError::io(&out_dir, e))?;
      let sheet_path = out_dir.join(format!("diff_{}_{}.png", run_a.run_id, run_b.run_id));
      let png_bytes = res.sheet.encode_png()?;
      Store::write_atomic(&sheet_path, &png_bytes, false)?;
      diff_sheet_path = Some(clean_display_path(&sheet_path));
    }
    img_diff_res = Some(res);
  }

  Ok((
    RunDiffReport {
      run_a: run_a.run_id,
      run_b: run_b.run_id,
      pipeline_id: run_b.pipeline_id,
      target: run_b.target,
      changed_nodes,
      image_diff_metrics,
      diff_sheet_path,
    },
    img_diff_res,
  ))
}

pub fn default_hourly_limit() -> usize {
  DEFAULT_HOURLY_CALL_LIMIT
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeRunMode {
  /// Reuses cached upstream dependencies (computing any missing ones) and forces fresh execution of the selected node.
  Single,
  /// Forces fresh execution of the selected node and all of its upstream ancestors.
  WithDependencies,
}

fn run_node_from_ui_inner(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  pipeline_id: &str,
  node_id: &str,
  mode: NodeRunMode,
  confirmation: Option<(&str, &str)>,
  backend: Option<DispatchBackend<'_>>,
) -> Result<(RunRecord, Option<PrepRecord>, Option<AttemptRecord>)> {
  let pipeline = project
    .pipelines
    .get(pipeline_id)
    .ok_or_else(|| ArtflowError::Other("Unknown pipeline".into()))?;
  let node = pipeline
    .nodes
    .get(node_id)
    .ok_or_else(|| ArtflowError::Other("Unknown node".into()))?;
  let paid = node.execution_class == ExecutionClass::Provider;
  if paid {
    let provider_impl = registry.provider_node(&node.uses).ok_or_else(|| {
      ArtflowError::PaidBlocked(format!("Unsupported provider node `{}`", node.uses))
    })?;
    let required_secret = provider_impl.secret_name();
    let armed = match (&backend, required_secret) {
      (Some(DispatchBackend::Adapter(_)), _) => true,
      (Some(DispatchBackend::Secrets(secrets, _)), Some(name)) => secrets.get(name).is_some(),
      (Some(DispatchBackend::Secrets(_, _)), None) => true,
      (None, Some(_)) => false,
      (None, None) => true,
    };
    if !armed {
      let secret_flag = required_secret
        .map(|s| format!("--secret {s}=<file>"))
        .unwrap_or_else(|| "--secret <name>=<file>".into());
      return Err(ArtflowError::PaidBlocked(format!(
        "Start the viewer with `{secret_flag}` to enable paid runs for `{}`",
        node.uses
      )));
    }
  }

  let options = if let Some((id, digest)) = confirmation {
    if !paid
      || !store.list_open_preps(Some(pipeline_id))?.iter().any(|p| {
        p.prep_id == id
          && p.node_id == node_id
          && p.project_id == project.manifest.project_id
          && p.request_digest == digest
          && p.worktree == clean_display_path(&project.repo_root)
      })
    {
      return Err(ArtflowError::PaidBlocked(
        "This request has changed or was already used. Prepare it again.".into(),
      ));
    }
    Some(GenerateOptions {
      allow_paid_generation: true,
      prep_id: id.into(),
      expected_request_digest: digest.into(),
      max_requests: 1,
      hourly_limit: DEFAULT_HOURLY_CALL_LIMIT,
      max_cost_usd: None,
      hourly_usd_limit: env_hourly_usd_limit(),
    })
  } else {
    None
  };

  let label = pipeline
    .targets
    .iter()
    .find(|(_, socket)| socket.node == node_id)
    .map(|(name, _)| name.clone())
    .unwrap_or_else(|| format!("node:{node_id}"));
  let dispatch = options.as_ref().zip(backend);
  let (run, values, attempt) = execute_graph(
    project,
    registry,
    store,
    &format!("{pipeline_id}:{label}"),
    &BuildOptions {
      no_cache: mode == NodeRunMode::WithDependencies,
      materialize: false,
    },
    Some(node_id),
    dispatch,
  )?;
  let prep = if paid && confirmation.is_none() {
    let (frozen, provider_impl) = freeze_provider_from_live(node, registry, &values)?;
    Some(record_preparation(
      store,
      &run,
      node,
      &frozen,
      &provider_impl.price_note(),
    )?)
  } else {
    None
  };
  Ok((run, prep, attempt))
}

/// Runs a selected node from the viewer using armed named secrets (no env-var fallback in viewer).
pub fn run_node_from_ui_with_secrets(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  pipeline_id: &str,
  node_id: &str,
  mode: NodeRunMode,
  confirmation: Option<(&str, &str)>,
  secrets: &SecretStore,
) -> Result<(RunRecord, Option<PrepRecord>, Option<AttemptRecord>)> {
  run_node_from_ui_inner(
    project,
    registry,
    store,
    pipeline_id,
    node_id,
    mode,
    confirmation,
    Some(DispatchBackend::Secrets(secrets, false)),
  )
}

/// Backwards-compatible UI runner accepting an explicit `ProviderAdapter` (for tests).
pub fn run_node_from_ui(
  project: &LoadedProject,
  registry: &NodeRegistry,
  store: &Store,
  pipeline_id: &str,
  node_id: &str,
  mode: NodeRunMode,
  confirmation: Option<(&str, &str)>,
  provider_adapter: Option<&dyn ProviderAdapter>,
) -> Result<(RunRecord, Option<PrepRecord>, Option<AttemptRecord>)> {
  run_node_from_ui_inner(
    project,
    registry,
    store,
    pipeline_id,
    node_id,
    mode,
    confirmation,
    provider_adapter.map(DispatchBackend::Adapter),
  )
}
