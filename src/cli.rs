use crate::engine::{
  BuildOptions, build_target, default_hourly_limit, diff_runs, export_target,
  generate_paid_target_with_secrets, pin_attempt, plan_target, prepare_paid_target,
  verify_locked_offline_checked,
};
use crate::error::{ArtflowError, Result};
use crate::graph::{NodeRegistry, find_manifest, load_project};
use crate::lockfile::all_pinned_digests;
use crate::provider::{
  GenerateOptions, SecretStore, env_hourly_usd_limit, format_usd, summarize_spend,
};
use crate::store::{AttemptOutcome, Store};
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
    /// Optional path to the built `web/dist` directory (overrides `ARTFLOW_WEB_DIST`).
    #[arg(long)]
    web_dist: Option<PathBuf>,
    /// Repeatable named secret file (`--secret google=/path/to/key`, `--secret openai=/path/to/key`).
    #[arg(long = "secret", value_name = "NAME=PATH")]
    secrets: Vec<String>,
    /// Convenience alias for `--secret google=<path>`.
    #[arg(long)]
    gemini_key_file: Option<PathBuf>,
  },
  /// Freeze local inputs for a paid provider target (offline, zero network calls).
  Prepare {
    target: String,
    #[arg(long)]
    json: bool,
  },
  /// Execute ONE prepared paid generation (explicit opt-in, frozen prep, and credentials).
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
    /// Pre-flight-only USD cap for this request (blocks before dispatch; never discards a paid result).
    #[arg(long)]
    max_cost_usd: Option<f64>,
    /// Repeatable named secret file (`--secret google=/path/to/key`, `--secret openai=/path/to/key`).
    #[arg(long = "secret", value_name = "NAME=PATH")]
    secrets: Vec<String>,
    /// Convenience alias for `--secret google=<path>`.
    #[arg(long)]
    gemini_key_file: Option<PathBuf>,
    #[arg(long)]
    json: bool,
  },
  /// Pin a succeeded paid attempt into the pipeline's artflow.lock and copy its original artifact.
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

fn to_pretty_json<T: serde::Serialize>(val: &T) -> Result<String> {
  serde_json::to_string_pretty(val)
    .map_err(|e| ArtflowError::Other(format!("Failed to serialize JSON output: {e}")))
}

fn read_secret_file(name: &str, path: &PathBuf) -> Result<String> {
  let raw = std::fs::read_to_string(path).map_err(|e| ArtflowError::io(path, e))?;
  let trimmed = raw.trim().to_string();
  if trimmed.is_empty() {
    return Err(ArtflowError::PaidBlocked(format!(
      "Secret file for `{name}` (`{}`) is empty",
      path.display()
    )));
  }
  Ok(trimmed)
}

fn load_secrets(secret_specs: Vec<String>, gemini_key_file: Option<PathBuf>) -> Result<SecretStore> {
  let mut secrets = SecretStore::new();
  if let Some(path) = gemini_key_file {
    let key = read_secret_file("google", &path)?;
    secrets.insert("google", key);
  }
  for spec in secret_specs {
    let Some((name, path_str)) = spec.split_once('=') else {
      return Err(ArtflowError::PaidBlocked(format!(
        "Invalid `--secret` argument `{spec}` (expected `NAME=PATH`)"
      )));
    };
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() {
      return Err(ArtflowError::PaidBlocked(format!(
        "Invalid `--secret` argument `{spec}`: empty secret name"
      )));
    }
    let key = read_secret_file(trimmed_name, &PathBuf::from(path_str.trim()))?;
    secrets.insert(trimmed_name, key);
  }
  Ok(secrets)
}

fn format_attempt_cost_tag(att: &crate::store::AttemptRecord) -> String {
  match att.outcome {
    AttemptOutcome::Succeeded => match &att.cost_estimate {
      Some(cost) => format!("~{}", format_usd(cost.estimated_usd)),
      None => "cost=unknown".into(),
    },
    AttemptOutcome::Unknown | AttemptOutcome::Dispatched => match &att.preflight_cost_estimate {
      Some(est) => format!("maybe-billed(~{})", format_usd(est.estimated_usd)),
      None => "maybe-billed".into(),
    },
    AttemptOutcome::Rejected | AttemptOutcome::Failed => "$0.00".into(),
  }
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
          to_pretty_json(&json!({
            "project_id": project.manifest.project_id,
            "default_target": project.manifest.default_target,
            "pipelines": map,
          }))?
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
      let report = plan_target(&project, &registry, &store, &selector)?;
      if as_json {
        println!("{}", to_pretty_json(&report)?);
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
            "  [{:20}] {:24} ({}) -- {}",
            item.action,
            item.node_id,
            item.uses,
            item.reasons.join("; ")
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
        let mut node_summaries = serde_json::Map::new();
        for (id, rec) in &run.nodes {
          node_summaries.insert(
            id.clone(),
            json!({
              "status": rec.status,
              "uses": rec.uses,
              "elapsed_ms": rec.elapsed_ms,
              "work_key": rec.work_key,
              "change_reasons": rec.change_reasons,
              "preview_png_sha256": rec.preview_png_sha256,
              "metrics": rec.metrics,
              "diagnostics": rec.diagnostics,
              "error": rec.error,
            }),
          );
        }
        println!(
          "{}",
          to_pretty_json(&json!({
            "run_id": run.run_id,
            "status": run.status,
            "target": selector,
            "estimated_cost_usd": 0.0,
            "viewer_url": viewer_url,
            "provenance": run.provenance,
            "materialized_outputs": run.materialized_outputs,
            "nodes": node_summaries,
          }))?
        );
      } else {
        println!("Run {} [{}] -> {}", run.run_id, run.status, selector);
        println!("  Viewer: {viewer_url}");
        if run.provenance.node_code_changed {
          println!("  Warning: NODE CODE CHANGED (uncommitted Rust changes in worktree)");
        }
        for (sel, path) in &run.materialized_outputs {
          println!("  Output ({sel}): {path}");
        }
        for (id, rec) in &run.nodes {
          println!(
            "  - {:24} [{:?}] ({} ms) {}",
            id,
            rec.status,
            rec.elapsed_ms,
            rec.change_reasons.join(", ")
          );
          if let Some(err) = &rec.error {
            println!("      error: {err}");
          }
          for d in &rec.diagnostics {
            println!("      [{}] {}: {}", d.severity, d.code, d.message);
          }
        }
      }
      if run.status != "succeeded" {
        return Err(ArtflowError::Other(format!(
          "Build `{selector}` finished with status `{}`",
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
        println!("{}", to_pretty_json(&report)?);
      } else {
        println!("Diff {} -> {} ({}:{})", report.run_a, report.run_b, report.pipeline_id, report.target);
        println!("  Changed nodes: {}", if report.changed_nodes.is_empty() { "none".into() } else { report.changed_nodes.join(", ") });
        if let Some(m) = &report.image_diff_metrics {
          println!("  Image metrics: {m}");
        }
        if let Some(p) = &report.diff_sheet_path {
          println!("  Diff sheet:    {p}");
        }
      }
    }
    Command::History {
      pipeline,
      json: as_json,
    } => {
      let runs = store.list_runs(pipeline.as_deref())?;
      let attempts = store.list_attempts_enriched(pipeline.as_deref())?;
      let spend = summarize_spend(&attempts);
      if as_json {
        println!(
          "{}",
          to_pretty_json(&json!({
            "runs": runs.iter().map(|r| json!({
              "run_id": r.run_id,
              "pipeline_id": r.pipeline_id,
              "target": r.target,
              "status": r.status,
              "started_at": r.started_at,
              "commit": r.provenance.commit,
              "dirty": r.provenance.dirty,
            })).collect::<Vec<_>>(),
            "attempts": attempts,
            "spend_summary": spend,
          }))?
        );
      } else {
        println!("Runs ({}):", runs.len());
        for r in runs.iter().take(20) {
          println!(
            "  {}  {:10}  {}:{}  [{}]{}",
            r.run_id,
            r.status,
            r.pipeline_id,
            r.target,
            r.provenance.commit,
            if r.provenance.dirty { " (dirty)" } else { "" }
          );
        }
        println!(
          "Paid attempts ({}) — est. spend: {} (24h, {} calls) · {} total ({} calls{}{}):",
          attempts.len(),
          format_usd(spend.last_24h_usd),
          spend.last_24h_calls,
          format_usd(spend.total_usd),
          spend.total_calls,
          if spend.maybe_billed_calls > 0 {
            format!(", {} maybe-billed", spend.maybe_billed_calls)
          } else {
            String::new()
          },
          if spend.unknown_cost_calls > 0 {
            format!(", {} unpriced", spend.unknown_cost_calls)
          } else {
            String::new()
          },
        );
        for a in attempts.iter().take(20) {
          println!(
            "  {}  {:10}  {:14}  {}:{}  model={}  digest={}",
            a.attempt_id,
            format!("{:?}", a.outcome),
            format_attempt_cost_tag(a),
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
          println!("{}", to_pretty_json(&run)?);
        } else {
          println!(
            "Run {} ({}:{}) status={}",
            run.run_id, run.pipeline_id, run.target, run.status
          );
          for (nid, rec) in &run.nodes {
            println!("  {nid}: {:?} metrics={:?}", rec.status, rec.metrics);
          }
        }
      } else if let Some(att) = store.find_attempt(&id)? {
        if as_json {
          println!("{}", to_pretty_json(&att)?);
        } else {
          println!(
            "Attempt {} ({}:{}) outcome={:?} model={} digest={}",
            att.attempt_id, att.pipeline_id, att.target, att.outcome, att.model, att.request_digest
          );
          if let Some(usage) = &att.usage {
            let line = usage.summary_line();
            if !line.is_empty() {
              println!("  usage:     {line}");
            }
          }
          if let Some(cost) = &att.cost_estimate {
            println!(
              "  est. cost: {} (in text {} + in img {} + out text {} + out img {}; rates as of {})",
              format_usd(cost.estimated_usd),
              format_usd(cost.input_text_usd),
              format_usd(cost.input_image_usd),
              format_usd(cost.output_text_usd),
              format_usd(cost.output_image_usd),
              cost.rate_as_of,
            );
          } else {
            println!("  est. cost: {}", format_attempt_cost_tag(&att));
          }
          if let Some(err) = &att.error {
            println!("  error:     {err}");
          }
        }
      } else {
        return Err(ArtflowError::Other(format!(
          "No run or attempt found for `{id}`"
        )));
      }
    }
    Command::View {
      port,
      web_dist,
      secrets: secret_specs,
      gemini_key_file,
    } => {
      let secrets = load_secrets(secret_specs, gemini_key_file)?;
      serve_viewer(&project, registry, store, port, web_dist, secrets)?;
    }
    Command::Prepare {
      target,
      json: as_json,
    } => {
      let (prep, _) = prepare_paid_target(&project, &registry, &store, &target)?;
      let spend = summarize_spend(&store.list_attempts_enriched(None)?);
      let cmd = format!(
        "artflow generate {target} --allow-paid-generation --prep {} --request {} --max-requests 1 --secret {}=<path>",
        prep.prep_id, prep.request_digest, prep.provider
      );
      let viewer_url = format!("http://127.0.0.1:{}/runs/{}", cli.viewer_port, prep.run_id);
      if as_json {
        println!(
          "{}",
          to_pretty_json(&json!({
            "prep": prep,
            "estimated_cost_usd": prep.estimated_cost.as_ref().map(|c| c.estimated_usd),
            "spend_summary": spend,
            "command": cmd,
            "viewer_url": viewer_url,
          }))?
        );
      } else {
        println!(
          "Prepared paid request `{}` (offline, no network request sent):",
          prep.prep_id
        );
        println!("  Target:          {target}");
        println!("  Provider/Model:  {} / {}", prep.provider, prep.model);
        println!(
          "  Est. cost:       {} (24h spend: {} / {} calls)",
          prep.price_note,
          format_usd(spend.last_24h_usd),
          spend.last_24h_calls,
        );
        println!("  Request digest:  {}", prep.request_digest);
        println!("  Input images:    {}", prep.input_image_sha256s.len());
        println!("  Viewer:          {viewer_url}");
        if !prep.matching_attempts.is_empty() {
          println!(
            "  Matching prior attempts: {}",
            prep.matching_attempts.join(", ")
          );
        }
        println!("\nRun to dispatch 1 paid request:\n  {cmd}");
      }
    }
    Command::Generate {
      target,
      allow_paid_generation,
      prep,
      request,
      max_requests,
      max_cost_usd,
      secrets: secret_specs,
      gemini_key_file,
      json: as_json,
    } => {
      let secrets = load_secrets(secret_specs, gemini_key_file)?;
      let opts = GenerateOptions {
        allow_paid_generation,
        prep_id: prep,
        expected_request_digest: request,
        max_requests,
        hourly_limit: default_hourly_limit(),
        max_cost_usd,
        hourly_usd_limit: env_hourly_usd_limit(),
      };
      let attempt = generate_paid_target_with_secrets(
        &project,
        &registry,
        &store,
        &target,
        &opts,
        &secrets,
        true,
      )?;
      let spend = summarize_spend(&store.list_attempts_enriched(None)?);
      let exceeded_max_cost_usd = max_cost_usd.is_some_and(|cap| {
        attempt
          .cost_estimate
          .as_ref()
          .is_some_and(|c| c.estimated_usd > cap)
      });
      let viewer_url = format!(
        "http://127.0.0.1:{}/attempts/{}",
        cli.viewer_port, attempt.attempt_id
      );
      if as_json {
        println!(
          "{}",
          to_pretty_json(&json!({
            "attempt": attempt,
            "estimated_cost_usd": attempt.cost_estimate.as_ref().map(|c| c.estimated_usd),
            "exceeded_max_cost_usd": exceeded_max_cost_usd,
            "spend_summary": spend,
            "viewer_url": viewer_url,
          }))?
        );
      } else {
        println!(
          "Attempt {} finalized with outcome `{:?}` ({})",
          attempt.attempt_id, attempt.outcome, attempt.model
        );
        if let Some(usage) = &attempt.usage {
          let summary = usage.summary_line();
          if !summary.is_empty() {
            println!("  Usage:     {summary}");
          }
        }
        match (&attempt.outcome, &attempt.cost_estimate) {
          (AttemptOutcome::Succeeded, Some(cost)) => {
            println!(
              "  Est. cost: {} (24h: {} / {} calls · total: {})",
              format_usd(cost.estimated_usd),
              format_usd(spend.last_24h_usd),
              spend.last_24h_calls,
              format_usd(spend.total_usd),
            );
            if exceeded_max_cost_usd && let Some(cap) = max_cost_usd {
              println!(
                "  Warning:   actual est. cost {} exceeded pre-flight --max-cost-usd {} (artifact preserved)",
                format_usd(cost.estimated_usd),
                format_usd(cap),
              );
            }
          }
          (AttemptOutcome::Succeeded, None) => {
            println!(
              "  Est. cost: unknown (model `{}` not in built-in pricing table)",
              attempt.model
            );
          }
          (AttemptOutcome::Unknown | AttemptOutcome::Dispatched, _) => {
            let suffix = attempt
              .preflight_cost_estimate
              .as_ref()
              .map(|e| format!(" (~{} est. if completed)", format_usd(e.estimated_usd)))
              .unwrap_or_default();
            println!(
              "  Est. cost: unknown — request was dispatched and may have been billed{suffix}"
            );
          }
          _ => {}
        }
        if let Some(h) = &attempt.output_png_sha256 {
          println!("  Output:    {h}");
        }
        if let Some(err) = &attempt.error {
          println!("  Error:     {err}");
        }
        println!("  Viewer:    {viewer_url}");
      }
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
      locked,
      offline: _,
    } => {
      let verified = verify_locked_offline_checked(&project, &registry, &store, locked)?;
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
