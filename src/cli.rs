use crate::engine::{
  BuildOptions, build_target, default_hourly_limit, diff_runs, export_target,
  generate_paid_target, pin_attempt, plan_target, prepare_paid_target, verify_locked_offline,
};
use crate::error::{ArtflowError, Result};
use crate::graph::{NodeRegistry, find_manifest, load_project};
use crate::lockfile::all_pinned_digests;
use crate::provider::GenerateOptions;
use crate::provider::google::GoogleProvider;
use crate::store::Store;
use crate::viewer::serve_viewer;
use clap::{Parser, Subcommand};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser)]
#[command(
  name = "artflow",
  about = "Declarative art pipeline runner and viewer"
)]
struct Cli {
  /// Path to `artflow.yml` (defaults to auto-discovery from current directory).
  #[arg(long, global = true)]
  manifest: Option<PathBuf>,

  /// Viewer port used in printed deep-links (default: 8192).
  #[arg(long, global = true, default_value_t = 8192)]
  viewer_port: u16,

  #[command(subcommand)]
  command: Command,
}

#[derive(Subcommand)]
enum Command {
  /// List pipelines and targets.
  List {
    #[arg(long)]
    json: bool,
  },
  /// Validate all pipelines, sockets, types, paths, and Git LFS pointers.
  Check,
  /// Show a dry-run execution plan with cache and invalidation reasons.
  Plan {
    target: Option<String>,
    #[arg(long)]
    json: bool,
  },
  /// Build offline using local nodes, pins and exact archived inputs for preview-only studies.
  Build {
    target: Option<String>,
    #[arg(long)]
    no_cache: bool,
    #[arg(long)]
    json: bool,
  },
  /// Compare two runs (changed nodes, image metrics, and optional side-by-side PNG sheet).
  Diff {
    run_a: String,
    run_b: String,
    #[arg(long)]
    sheet: bool,
    #[arg(long)]
    json: bool,
  },
  /// List recorded runs and paid attempts.
  History {
    pipeline: Option<String>,
    #[arg(long)]
    json: bool,
  },
  /// Inspect one run or paid attempt in detail.
  Inspect {
    id: String,
    #[arg(long)]
    json: bool,
  },
  /// Start the Artflow web viewer on 127.0.0.1.
  View {
    #[arg(long, default_value_t = 8192)]
    port: u16,
    /// Optional path to a temporary secret file containing the Gemini API key for UI-triggered paid runs.
    #[arg(long)]
    gemini_key_file: Option<PathBuf>,
  },
  /// Freeze local inputs for a paid provider target (agent-safe, zero network calls).
  Prepare {
    target: String,
    #[arg(long)]
    json: bool,
  },
  /// Execute ONE prepared paid generation (requires interactive human terminal + credentials).
  Generate {
    target: String,
    #[arg(long)]
    allow_paid_generation: bool,
    #[arg(long)]
    prep: String,
    #[arg(long)]
    request: String,
    #[arg(long, default_value_t = 1)]
    max_requests: u32,
  },
  /// Pin a succeeded paid attempt into the pipeline's artflow.lock and copy its original PNG.
  Pin {
    target: String,
    #[arg(long)]
    attempt: String,
  },
  /// Publish a declared export target into its owned asset destination.
  Export {
    target: String,
    #[arg(long)]
    locked: bool,
  },
  /// Rebuild all declared exports offline and verify byte-exact matches in owned directories.
  Verify {
    #[arg(long)]
    locked: bool,
    #[arg(long)]
    offline: bool,
  },
  /// Prune disposable local cache entries while preserving all runs, attempts, and pinned blobs.
  Prune,
}

pub fn run_cli(registry: NodeRegistry) -> Result<()> {
  let cli = Cli::parse();
  let registry = Arc::new(registry);
  let cwd = std::env::current_dir().map_err(|e| ArtflowError::io(".", e))?;
  let manifest_path = match cli.manifest {
    Some(p) => p,
    None => find_manifest(&cwd)?,
  };
  let project = load_project(&manifest_path, &registry)?;
  let store = Store::open(&project.manifest.project_id)?;

  let resolve_target = |opt: Option<String>| -> Result<String> {
    opt
      .or_else(|| project.manifest.default_target.clone())
      .ok_or_else(|| {
        ArtflowError::Other(
          "No target specified and no `default_target` declared in artflow.yml".into(),
        )
      })
  };

  match cli.command {
    Command::List { json: as_json } => {
      if as_json {
        let map: serde_json::Map<String, serde_json::Value> = project
          .pipelines
          .iter()
          .map(|(k, p)| (k.clone(), json!(p.targets.keys().collect::<Vec<_>>())))
          .collect();
        println!(
          "{}",
          serde_json::to_string_pretty(&json!({
            "project_id": project.manifest.project_id,
            "default_target": project.manifest.default_target,
            "pipelines": map,
          }))
          .unwrap()
        );
      } else {
        println!("Project: {}", project.manifest.project_id);
        for (id, pipe) in &project.pipelines {
          println!("  {id}:");
          for target in pipe.targets.keys() {
            println!("    {id}:{target}");
          }
        }
      }
    }
    Command::Check => {
      println!(
        "OK: {} pipeline(s) validated cleanly in {}",
        project.pipelines.len(),
        project.manifest_path.display()
      );
    }
    Command::Plan {
      target,
      json: as_json,
    } => {
      let selector = resolve_target(target)?;
      let report = plan_target(&project, &store, &selector)?;
      if as_json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
      } else {
        println!(
          "Plan for {selector} (branch={}, commit={}, dirty={}, code_changed={})",
          report.provenance.branch,
          report.provenance.commit,
          report.provenance.dirty,
          report.provenance.node_code_changed
        );
        for item in &report.nodes {
          println!(
            "  [{:<22}] {:<24} ({}) -> {}",
            item.action,
            item.node_id,
            item.uses,
            item.reasons.join(", ")
          );
        }
      }
    }
    Command::Build {
      target,
      no_cache,
      json: as_json,
    } => {
      let selector = resolve_target(target)?;
      let (run, _) = build_target(
        &project,
        &registry,
        &store,
        &selector,
        &BuildOptions {
          no_cache,
          materialize: true,
        },
      )?;
      let viewer_url = format!("http://127.0.0.1:{}/runs/{}", cli.viewer_port, run.run_id);
      if as_json {
        println!(
          "{}",
          serde_json::to_string_pretty(&json!({
            "run_id": run.run_id,
            "status": run.status,
            "viewer_url": viewer_url,
            "provenance": run.provenance,
            "materialized_outputs": run.materialized_outputs,
            "target_output": run.target_output,
            "nodes": run.nodes,
          }))
          .unwrap()
        );
      } else {
        println!(
          "Run {} [{}] target={selector} (dirty={}, code_changed={})",
          run.run_id, run.status, run.provenance.dirty, run.provenance.node_code_changed
        );
        for node in run.nodes.values() {
          println!(
            "  {:<13} {:<24} {:>4}ms  {}",
            format!("{:?}", node.status),
            node.node_id,
            node.elapsed_ms,
            node.change_reasons.join(", ")
          );
          for diag in &node.diagnostics {
            println!("      [{}] {}: {}", diag.severity, diag.code, diag.message);
          }
          if let Some(err) = &node.error {
            println!("      ERROR: {err}");
          }
        }
        for (k, p) in &run.materialized_outputs {
          println!("Output {k}: {p}");
        }
        println!("Viewer: {viewer_url}");
      }
      if run.status != "succeeded" {
        return Err(ArtflowError::Other(format!(
          "Build finished with status `{}`",
          run.status
        )));
      }
    }
    Command::Diff {
      run_a,
      run_b,
      sheet,
      json: as_json,
    } => {
      let (report, _) = diff_runs(&project, &store, &run_a, &run_b, sheet)?;
      if as_json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
      } else {
        println!("Diff {} vs {}", report.run_a, report.run_b);
        println!("  Changed nodes: {}", report.changed_nodes.join(", "));
        if let Some(m) = &report.image_diff_metrics {
          println!("  Image metrics: {m}");
        }
        if let Some(p) = &report.diff_sheet_path {
          println!("  Diff sheet: {p}");
        }
      }
    }
    Command::History {
      pipeline,
      json: as_json,
    } => {
      let runs = store.list_runs(pipeline.as_deref())?;
      let attempts = store.list_attempts(pipeline.as_deref())?;
      if as_json {
        println!(
          "{}",
          serde_json::to_string_pretty(&json!({
            "runs": runs,
            "attempts": attempts,
          }))
          .unwrap()
        );
      } else {
        println!("Runs ({}):", runs.len());
        for r in runs.iter().take(20) {
          println!(
            "  {}  {:<10}  {}:{}  branch={} dirty={} code_changed={}",
            r.run_id,
            r.status,
            r.pipeline_id,
            r.target,
            r.provenance.branch,
            r.provenance.dirty,
            r.provenance.node_code_changed
          );
        }
        println!("Paid attempts ({}):", attempts.len());
        for a in attempts.iter().take(20) {
          println!(
            "  {}  {:<10}  {}:{}  model={} req={}",
            a.attempt_id,
            format!("{:?}", a.outcome),
            a.pipeline_id,
            a.target,
            a.model,
            &a.request_digest[..12]
          );
        }
      }
    }
    Command::Inspect { id, json: as_json } => {
      if let Some(run) = store.find_run(&id)? {
        if as_json {
          println!("{}", serde_json::to_string_pretty(&run).unwrap());
        } else {
          println!("Run {} ({}:{}) status={}", run.run_id, run.pipeline_id, run.target, run.status);
          println!("  Worktree: {} ({} @ {})", run.provenance.worktree, run.provenance.branch, run.provenance.commit);
          println!("  Dirty: {} | Node code changed: {}", run.provenance.dirty, run.provenance.node_code_changed);
          for n in run.nodes.values() {
            println!("  Node {} [{:?}] metrics={}", n.node_id, n.status, json!(n.metrics));
          }
        }
      } else if let Some(att) = store.find_attempt(&id)? {
        println!("{}", serde_json::to_string_pretty(&att).unwrap());
      } else {
        return Err(ArtflowError::Other(format!("No run or attempt found for `{id}`")));
      }
    }
    Command::View {
      port,
      gemini_key_file,
    } => {
      let api_key = match gemini_key_file {
        Some(path) => {
          let raw = std::fs::read_to_string(&path).map_err(|e| ArtflowError::io(&path, e))?;
          let trimmed = raw.trim().to_string();
          if trimmed.is_empty() {
            return Err(ArtflowError::PaidBlocked(format!(
              "Gemini key file `{}` is empty",
              path.display()
            )));
          }
          Some(trimmed)
        }
        None => None,
      };
      serve_viewer(&project, registry, store, port, api_key)?;
    }
    Command::Prepare {
      target,
      json: as_json,
    } => {
      let (prep, _) = prepare_paid_target(&project, &registry, &store, &target)?;
      let cmd = format!(
        "artflow generate {target} --allow-paid-generation --prep {} --request {} --max-requests 1",
        prep.prep_id, prep.request_digest
      );
      let viewer_url = format!("http://127.0.0.1:{}/runs/{}", cli.viewer_port, prep.run_id);
      if as_json {
        println!(
          "{}",
          serde_json::to_string_pretty(&json!({
            "prep": prep,
            "human_command": cmd,
            "viewer_url": viewer_url,
          }))
          .unwrap()
        );
      } else {
        println!("Prepared paid request `{}` (no network request sent):", prep.prep_id);
        println!("  Target:          {target}");
        println!("  Provider/Model:  {} / {}", prep.provider, prep.model);
        println!("  Request digest:  {}", prep.request_digest);
        println!("  Input images:    {}", prep.input_image_sha256s.len());
        println!("  Confirm code:    {}", prep.confirm_code);
        println!("  Viewer:          {viewer_url}");
        if !prep.matching_attempts.is_empty() {
          println!(
            "  Matching prior attempts: {}",
            prep.matching_attempts.join(", ")
          );
        }
        println!("\nRun in YOUR interactive terminal to dispatch 1 paid request:\n  {cmd}");
      }
    }
    Command::Generate {
      target,
      allow_paid_generation,
      prep,
      request,
      max_requests,
    } => {
      let opts = GenerateOptions {
        allow_paid_generation,
        prep_id: prep,
        expected_request_digest: request,
        max_requests,
        require_tty: true,
        hourly_limit: default_hourly_limit(),
      };
      let adapter = GoogleProvider::new();
      let attempt = generate_paid_target(&project, &registry, &store, &target, &opts, &adapter)?;
      println!(
        "Attempt {} finalized with outcome `{:?}`",
        attempt.attempt_id, attempt.outcome
      );
      if let Some(h) = &attempt.output_png_sha256 {
        println!("  Archived output blob: {h}");
      }
      if let Some(err) = &attempt.error {
        println!("  Error: {err}");
      }
      println!(
        "  Viewer: http://127.0.0.1:{}/attempts/{}",
        cli.viewer_port, attempt.attempt_id
      );
    }
    Command::Pin { target, attempt } => {
      let lock_path = pin_attempt(&project, &registry, &store, &target, &attempt, true)?;
      println!("Pinned `{attempt}` for `{target}` in {}", lock_path.display());
    }
    Command::Export { target, locked } => {
      let written = export_target(&project, &registry, &store, &target, locked)?;
      for path in written {
        println!("Exported {}", path.display());
      }
    }
    Command::Verify {
      locked: _,
      offline: _,
    } => {
      let verified = verify_locked_offline(&project, &registry, &store)?;
      println!("Verified {} declared export(s) offline:", verified.len());
      for line in verified {
        println!("  OK: {line}");
      }
    }
    Command::Prune => {
      let pinned = all_pinned_digests(&project)?;
      let removed = store.prune_local_cache(&pinned)?;
      println!("Pruned {removed} disposable local cache file(s). Paid history preserved.");
    }
  }
  Ok(())
}
