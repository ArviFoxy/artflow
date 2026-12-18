use crate::engine::{
  NodeRunMode, collect_git_provenance, diff_runs, execute_loader_node,
  run_node_from_ui_with_secrets,
};
use crate::error::{ArtflowError, Result};
use crate::graph::{
  ExecutionClass, LoadedProject, NodeContext, NodeRegistry, ResolvedPipeline, load_project,
};
use crate::lockfile::load_lockfile;
use crate::provider::{SecretStore, estimate_preflight_cost, summarize_spend};
use crate::store::Store;
use crate::value::{Value, ValueType, sha256_hex};
use crate::watch::ProjectWatch;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_core::Stream;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_stream::wrappers::ReceiverStream;
use uuid::Uuid;

struct ViewerState {
  manifest_path: PathBuf,
  registry: Arc<NodeRegistry>,
  store: Store,
  web_dist_dir: PathBuf,
  watch: ProjectWatch,
  run_lock: Arc<tokio::sync::Mutex<()>>,
  session_token: String,
  secrets: SecretStore,
}

impl ViewerState {
  fn reload_project(&self) -> Result<LoadedProject> {
    load_project(&self.manifest_path, &self.registry)
  }
}

#[derive(Deserialize)]
struct PipelineQuery {
  pipeline: Option<String>,
}

#[derive(Deserialize)]
struct DiffQuery {
  a: String,
  b: String,
}

#[derive(Deserialize)]
struct EventsQuery {
  after: Option<u64>,
}

#[derive(Deserialize)]
struct BlobQuery {
  mime: Option<String>,
}

#[derive(Deserialize)]
struct RunNodeRequest {
  pipeline_id: String,
  node_id: String,
  mode: NodeRunMode,
  prep_id: Option<String>,
  request_digest: Option<String>,
}

/// Security guard: rejects non-loopback hosts, DNS rebinding, and cross-origin requests.
async fn viewer_security_guard(req: Request<Body>, next: Next) -> Response {
  let path = req.uri().path();
  let is_allowed_post = req.method() == Method::POST
    && (path == "/api/v1/run"
      || (path.starts_with("/api/v1/pipelines/") && path.ends_with("/source")));
  if !matches!(*req.method(), Method::GET | Method::HEAD) && !is_allowed_post {
    return (
      StatusCode::METHOD_NOT_ALLOWED,
      "Only GET/HEAD, POST /api/v1/run, and node source saves are allowed",
    )
      .into_response();
  }
  let host = req
    .headers()
    .get(header::HOST)
    .and_then(|h| h.to_str().ok())
    .unwrap_or("");
  let local = host
    .parse::<axum::http::uri::Authority>()
    .is_ok_and(|a| matches!(a.host(), "127.0.0.1" | "localhost") && a.port_u16().is_some());
  let origin = req.headers().get(header::ORIGIN);
  if !local
    || (is_allowed_post && origin.is_none())
    || origin.is_some_and(|o| o != format!("http://{host}").as_str())
  {
    return (StatusCode::FORBIDDEN, "Foreign origin rejected").into_response();
  }
  let mut resp = next.run(req).await;
  if !resp.headers().contains_key(header::CONTENT_SECURITY_POLICY) {
    resp.headers_mut().insert(
      header::CONTENT_SECURITY_POLICY,
      HeaderValue::from_static(
        "frame-ancestors 'none'; default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self'; connect-src 'self'",
      ),
    );
  }
  resp
}

fn value_to_preview(value: &Value) -> Option<serde_json::Value> {
  match value {
    Value::Text(text) => Some(json!({"kind": "text", "text": text})),
    Value::Scalar(v) => Some(json!({"kind": "scalar", "value": v})),
    Value::Params(val) => Some(params_to_preview(val)),
    Value::Struct {
      type_name, json, ..
    } if type_name == "yaml" => Some(params_to_preview(json)),
    Value::Asset(asset) => Some(json!({
      "kind": "asset",
      "media_type": asset.media_type,
      "extension": asset.extension,
      "bytes": asset.bytes.len(),
    })),
    _ => None,
  }
}

fn params_to_preview(val: &serde_json::Value) -> serde_json::Value {
  if let Some(hex) = val.as_str()
    && hex.len() == 7
    && hex.starts_with('#')
    && hex[1..].bytes().all(|b| b.is_ascii_hexdigit())
  {
    json!({"kind": "color", "hex": hex})
  } else {
    let yaml = serde_yaml_ng::to_string(val).unwrap_or_else(|_| val.to_string());
    json!({"kind": "yaml", "text": yaml.trim()})
  }
}

/// Evaluates cheap pure nodes (`live_preview() == true`) and loaders through `registry`.
/// For saved runs, reads only outputs stored in the immutable run record (supporting both
/// `Params` and legacy `Struct("yaml")` records so historical previews stay intact).
fn collect_pipeline_node_previews(
  pipe: &ResolvedPipeline,
  registry: &NodeRegistry,
  snapshot: Option<(&Store, &crate::store::RunRecord)>,
) -> BTreeMap<String, serde_json::Value> {
  let mut previews = BTreeMap::new();
  let mut values = BTreeMap::<(String, String), Value>::new();

  for id in &pipe.topo_order {
    let node = &pipe.nodes[id];
    if let Some((store, run)) = snapshot {
      let Some(record) = run.nodes.get(id) else {
        continue;
      };
      for (sock, meta) in &record.outputs {
        if let Ok(val) = store.load_value(meta) {
          if let Some(preview) = value_to_preview(&val) {
            previews.insert(id.clone(), preview);
            values.insert((id.clone(), sock.clone()), val);
            break;
          }
          values.insert((id.clone(), sock.clone()), val);
        }
      }
      continue;
    }

    let out = match node.execution_class {
      ExecutionClass::Loader => {
        // Avoid decoding large PNGs on every `/api/v1/project` load; image loaders serve via `/source-png`.
        if node
          .outputs
          .iter()
          .all(|s| s.value_type == ValueType::Image)
        {
          continue;
        }
        execute_loader_node(node, registry).ok().map(|(o, _)| o)
      }
      ExecutionClass::Local if node.live_preview => {
        let Some(op) = registry.local_node(&node.uses) else {
          continue;
        };
        let mut resolved_inputs = BTreeMap::new();
        let mut ready = true;
        for sock in &node.inputs {
          let Some(refs) = node.bindings.get(&sock.name) else {
            if !sock.optional {
              ready = false;
              break;
            }
            continue;
          };
          let mut vals = Vec::with_capacity(refs.len());
          for r in refs {
            let Some(v) = values.get(&(r.node.clone(), r.socket.clone())) else {
              ready = false;
              break;
            };
            vals.push(v.clone());
          }
          if !ready {
            break;
          }
          let val = if matches!(sock.value_type, ValueType::List(_))
            && (refs.len() != 1 || !matches!(vals.first(), Some(Value::List(_))))
          {
            Value::List(vals)
          } else if let Some(first) = vals.into_iter().next() {
            first
          } else {
            ready = false;
            break;
          };
          resolved_inputs.insert(sock.name.clone(), val);
        }
        if !ready {
          continue;
        }
        match op.execute(&NodeContext {
          node_id: id,
          inputs: &resolved_inputs,
          params: &node.params,
        }) {
          Ok(o) => Some(o),
          Err(e) => {
            previews.insert(id.clone(), json!({"kind": "error", "text": e.to_string()}));
            None
          }
        }
      }
      _ => continue,
    };

    if let Some(out) = out {
      let mut preview_saved = false;
      for (sock, val) in out.values {
        if !preview_saved && let Some(preview) = value_to_preview(&val) {
          previews.insert(id.clone(), preview);
          preview_saved = true;
        }
        values.insert((id.clone(), sock), val);
      }
    }
  }
  previews
}

async fn api_project(State(state): State<Arc<ViewerState>>) -> Response {
  match state.reload_project() {
    Ok(proj) => {
      let prov = collect_git_provenance(&proj);
      let mut locks = serde_json::Map::new();
      let mut previews = serde_json::Map::new();
      let mut sources = serde_json::Map::new();
      let mut cost_estimates = serde_json::Map::new();
      for (id, pipe) in &proj.pipelines {
        let keys: BTreeMap<_, _> = pipe
          .nodes
          .iter()
          .filter_map(|(name, node)| {
            if node.execution_class != ExecutionClass::Loader {
              return None;
            }
            let (_, digest) = execute_loader_node(node, &state.registry).ok()?;
            let key =
              crate::engine::compute_local_work_key(node, &BTreeMap::new(), Some(&digest)).ok()?;
            Some((name, key))
          })
          .collect();
        sources.insert(id.clone(), json!(keys));
        if let Ok(lock) = load_lockfile(pipe) {
          locks.insert(id.clone(), json!(lock));
        }
        let pipe_previews = collect_pipeline_node_previews(pipe, &state.registry, None);
        let pipe_costs: BTreeMap<_, _> = pipe
          .nodes
          .iter()
          .filter_map(|(name, node)| {
            if node.execution_class != ExecutionClass::Provider {
              return None;
            }
            let model = node.params.get("model").and_then(serde_json::Value::as_str)?;
            let prompt_bytes = node
              .bindings
              .get("prompt")
              .and_then(|refs| refs.first())
              .and_then(|r| pipe_previews.get(&r.node))
              .and_then(|v| v.get("text"))
              .and_then(serde_json::Value::as_str)
              .map_or(0, str::len);
            let image_count = node
              .bindings
              .get("images")
              .map_or(0, Vec::len);
            let est = estimate_preflight_cost(model, prompt_bytes, image_count, &node.params)?;
            Some((name, est))
          })
          .collect();
        cost_estimates.insert(id.clone(), json!(pipe_costs));
        previews.insert(id.clone(), json!(pipe_previews));
      }
      let available_secrets = state.secrets.available_names();
      let payload = json!({
        "project_id": proj.manifest.project_id,
        "default_target": proj.manifest.default_target,
        "owned_dirs": proj.manifest.owned_dirs,
        "exports": proj.manifest.exports,
        "available_secrets": available_secrets,
        "paid_enabled": !state.secrets.is_empty(),
        "provenance": prov,
        "pipelines": proj.pipelines,
        "lockfiles": locks,
        "node_previews": previews,
        "node_cost_estimates": cost_estimates,
        "source_keys": sources,
      });
      axum::Json(payload).into_response()
    }
    Err(e) => (
      StatusCode::INTERNAL_SERVER_ERROR,
      axum::Json(json!({ "error": e.to_string() })),
    )
      .into_response(),
  }
}

async fn api_nodes_ui_manifest(State(state): State<Arc<ViewerState>>) -> Response {
  let mut items = Vec::new();
  for bundle in state.registry.ui_bundles() {
    let js_hash = bundle
      .entry_js
      .read()
      .map(|s| sha256_hex(s.as_bytes())[..12].to_string())
      .unwrap_or_else(|_| "err".into());
    let css_url = bundle.styles_css.as_ref().map(|css| {
      let css_hash = css
        .read()
        .map(|s| sha256_hex(s.as_bytes())[..12].to_string())
        .unwrap_or_else(|_| "err".into());
      format!("/api/v1/nodes/ui/{}/styles.css?v={css_hash}", bundle.id)
    });
    items.push(json!({
      "id": bundle.id,
      "entry_url": format!("/api/v1/nodes/ui/{}/index.js?v={js_hash}", bundle.id),
      "css_url": css_url,
    }));
  }
  (
    [(header::CACHE_CONTROL, "no-store")],
    axum::Json(json!({ "bundles": items })),
  )
    .into_response()
}

async fn api_nodes_ui_js(
  State(state): State<Arc<ViewerState>>,
  AxumPath(id): AxumPath<String>,
) -> Response {
  let Some(bundle) = state.registry.ui_bundle(&id) else {
    return (StatusCode::NOT_FOUND, "Node UI bundle not found").into_response();
  };
  match bundle.entry_js.read() {
    Ok(code) => (
      [
        (header::CONTENT_TYPE, "application/javascript; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
      ],
      code,
    )
      .into_response(),
    Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
  }
}

async fn api_nodes_ui_css(
  State(state): State<Arc<ViewerState>>,
  AxumPath(id): AxumPath<String>,
) -> Response {
  let Some(bundle) = state.registry.ui_bundle(&id) else {
    return (StatusCode::NOT_FOUND, "Node UI bundle not found").into_response();
  };
  let Some(css) = &bundle.styles_css else {
    return (StatusCode::NOT_FOUND, "No stylesheet for this bundle").into_response();
  };
  match css.read() {
    Ok(styles) => (
      [
        (header::CONTENT_TYPE, "text/css; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
      ],
      styles,
    )
      .into_response(),
    Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
  }
}

async fn api_source(
  State(state): State<Arc<ViewerState>>,
  AxumPath((pipeline, node)): AxumPath<(String, String)>,
) -> Response {
  match state
    .reload_project()
    .and_then(|p| crate::editor::source(&p, &pipeline, &node))
  {
    Ok(source) => ([(header::CACHE_CONTROL, "no-store")], axum::Json(source)).into_response(),
    Err(e) => (
      StatusCode::BAD_REQUEST,
      axum::Json(json!({"error": e.to_string()})),
    )
      .into_response(),
  }
}

async fn api_save_source(
  State(state): State<Arc<ViewerState>>,
  AxumPath((pipeline, node)): AxumPath<(String, String)>,
  headers: HeaderMap,
  axum::Json(edit): axum::Json<crate::editor::Edit>,
) -> Response {
  if !authorized(&state, &headers) {
    return (
      StatusCode::FORBIDDEN,
      "Refresh the viewer to renew this session",
    )
      .into_response();
  }
  let Ok(guard) = state.run_lock.clone().try_lock_owned() else {
    return (
      StatusCode::CONFLICT,
      "Wait for the current operation to finish",
    )
      .into_response();
  };
  match tokio::task::spawn_blocking(move || -> Result<()> {
    let _guard = guard;
    let project = state.reload_project()?;
    crate::editor::save(&project, &pipeline, &node, edit)?;
    let _ = state
      .store
      .append_event("source_saved", &pipeline, None, Some(&node), json!({}));
    Ok(())
  })
  .await
  {
    Ok(Ok(())) => axum::Json(json!({"committed": true})).into_response(),
    Ok(Err(e)) => (
      StatusCode::CONFLICT,
      axum::Json(json!({"error": e.to_string()})),
    )
      .into_response(),
    Err(_) => (
      StatusCode::INTERNAL_SERVER_ERROR,
      "Save interrupted. Check the source file.",
    )
      .into_response(),
  }
}

fn authorized(state: &ViewerState, headers: &HeaderMap) -> bool {
  headers
    .get("x-artflow-session")
    .and_then(|h| h.to_str().ok())
    == Some(state.session_token.as_str())
}

async fn api_run_node(
  State(state): State<Arc<ViewerState>>,
  headers: HeaderMap,
  axum::Json(req): axum::Json<RunNodeRequest>,
) -> Response {
  if !authorized(&state, &headers) {
    return (
      StatusCode::FORBIDDEN,
      axum::Json(json!({ "error": "Invalid or missing X-Artflow-Session token" })),
    )
      .into_response();
  }

  if req.prep_id.is_some() != req.request_digest.is_some() {
    return (StatusCode::BAD_REQUEST, "Incomplete confirmation").into_response();
  }
  let Ok(guard) = state.run_lock.clone().try_lock_owned() else {
    return (StatusCode::CONFLICT, "A run is already in progress").into_response();
  };
  let state_clone = state.clone();
  let res = tokio::task::spawn_blocking(move || {
    let _guard = guard;
    let proj = state_clone.reload_project()?;
    let result = run_node_from_ui_with_secrets(
      &proj,
      &state_clone.registry,
      &state_clone.store,
      &req.pipeline_id,
      &req.node_id,
      req.mode,
      req.prep_id.as_deref().zip(req.request_digest.as_deref()),
      &state_clone.secrets,
    );
    if result.is_err() {
      let _ = state_clone.store.append_event(
        "run_failed",
        &req.pipeline_id,
        None,
        Some(&req.node_id),
        json!({}),
      );
    }
    result
  })
  .await;

  match res {
    Ok(Ok((run, preparation, attempt))) => axum::Json(json!({
      "run": run,
      "attempt": attempt,
      "preparation": preparation,
    }))
    .into_response(),
    Ok(Err(e)) => (
      StatusCode::BAD_REQUEST,
      axum::Json(json!({ "error": e.to_string() })),
    )
      .into_response(),
    Err(e) => (
      StatusCode::INTERNAL_SERVER_ERROR,
      axum::Json(json!({ "error": format!("Worker panic: {e}") })),
    )
      .into_response(),
  }
}

async fn api_runs(
  State(state): State<Arc<ViewerState>>,
  Query(q): Query<PipelineQuery>,
) -> Response {
  match state.store.list_runs(q.pipeline.as_deref()) {
    Ok(runs) => axum::Json(json!({ "runs": runs })).into_response(),
    Err(e) => (
      StatusCode::INTERNAL_SERVER_ERROR,
      axum::Json(json!({ "error": e.to_string() })),
    )
      .into_response(),
  }
}

async fn api_run_detail(
  State(state): State<Arc<ViewerState>>,
  AxumPath(run_id): AxumPath<String>,
) -> Response {
  match state.store.find_run(&run_id) {
    Ok(Some(run)) => {
      let mut detail = json!(run);
      detail["node_previews"] = json!(collect_pipeline_node_previews(
        &run.graph,
        &state.registry,
        Some((&state.store, &run))
      ));
      axum::Json(detail).into_response()
    }
    Ok(None) => (StatusCode::NOT_FOUND, "Run not found").into_response(),
    Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
  }
}

async fn api_attempts(
  State(state): State<Arc<ViewerState>>,
  Query(q): Query<PipelineQuery>,
) -> Response {
  match state.store.list_attempts_enriched(q.pipeline.as_deref()) {
    Ok(attempts) => {
      let spend_summary = summarize_spend(&attempts);
      axum::Json(json!({
        "attempts": attempts,
        "spend_summary": spend_summary,
      }))
      .into_response()
    }
    Err(e) => (
      StatusCode::INTERNAL_SERVER_ERROR,
      axum::Json(json!({ "error": e.to_string() })),
    )
      .into_response(),
  }
}

async fn api_preps(
  State(state): State<Arc<ViewerState>>,
  Query(q): Query<PipelineQuery>,
) -> Response {
  match state.store.list_open_preps(q.pipeline.as_deref()) {
    Ok(preps) => axum::Json(json!({ "preps": preps })).into_response(),
    Err(e) => (
      StatusCode::INTERNAL_SERVER_ERROR,
      axum::Json(json!({ "error": e.to_string() })),
    )
      .into_response(),
  }
}

async fn api_diff(State(state): State<Arc<ViewerState>>, Query(q): Query<DiffQuery>) -> Response {
  let proj = match state.reload_project() {
    Ok(p) => p,
    Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
  };
  match diff_runs(&proj, &state.store, &q.a, &q.b, false) {
    Ok((report, img_res)) => {
      let diff_png_sha = img_res
        .and_then(|r| r.sheet.encode_png().ok())
        .and_then(|bytes| state.store.put_blob(&bytes).ok());
      axum::Json(json!({
        "report": report,
        "diff_sheet_sha256": diff_png_sha,
      }))
      .into_response()
    }
    Err(e) => (
      StatusCode::BAD_REQUEST,
      axum::Json(json!({ "error": e.to_string() })),
    )
      .into_response(),
  }
}

async fn api_source_png(
  State(state): State<Arc<ViewerState>>,
  AxumPath((pipeline_id, node_id)): AxumPath<(String, String)>,
) -> Response {
  let proj = match state.reload_project() {
    Ok(p) => p,
    Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
  };
  let Some(pipe) = proj.pipelines.get(&pipeline_id) else {
    return (StatusCode::NOT_FOUND, "Pipeline not found").into_response();
  };
  let Some(node) = pipe.nodes.get(&node_id) else {
    return (StatusCode::NOT_FOUND, "Node not found").into_response();
  };
  let is_image_loader = node.execution_class == ExecutionClass::Loader
    && node.outputs.iter().any(|o| o.value_type == ValueType::Image);
  if !is_image_loader {
    return (StatusCode::BAD_REQUEST, "Node is not an image loader").into_response();
  }
  let Some(path) = &node.resolved_file else {
    return (StatusCode::NOT_FOUND, "Loader file missing").into_response();
  };
  match std::fs::read(path) {
    Ok(bytes) => {
      let mut headers = HeaderMap::new();
      headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
      headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
      headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
      );
      (headers, bytes).into_response()
    }
    Err(_) => (StatusCode::NOT_FOUND, "Source image not readable").into_response(),
  }
}

fn safe_blob_mime(requested: Option<&str>) -> &'static str {
  match requested.map(str::trim) {
    Some("image/png") => "image/png",
    Some("image/jpeg") => "image/jpeg",
    Some("image/webp") => "image/webp",
    Some("audio/wav" | "audio/x-wav") => "audio/wav",
    Some("audio/mpeg") => "audio/mpeg",
    Some("audio/ogg") => "audio/ogg",
    Some("model/gltf-binary") => "model/gltf-binary",
    Some("application/json") => "application/json",
    Some("text/plain") => "text/plain; charset=utf-8",
    _ => "application/octet-stream",
  }
}

async fn api_blob_raw(
  State(state): State<Arc<ViewerState>>,
  AxumPath(digest): AxumPath<String>,
  Query(q): Query<BlobQuery>,
) -> Response {
  if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
    return (StatusCode::BAD_REQUEST, "Invalid SHA-256 digest").into_response();
  }
  match state.store.get_blob(&digest) {
    Ok(bytes) => {
      let mime = safe_blob_mime(q.mime.as_deref());
      let mut headers = HeaderMap::new();
      headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
      headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
      );
      headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
      );
      headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
      );
      (headers, bytes).into_response()
    }
    Err(_) => (StatusCode::NOT_FOUND, "Blob not found").into_response(),
  }
}

async fn api_blob_png(
  State(state): State<Arc<ViewerState>>,
  AxumPath(digest): AxumPath<String>,
) -> Response {
  if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
    return (StatusCode::BAD_REQUEST, "Invalid SHA-256 digest").into_response();
  }
  match state.store.get_blob(&digest) {
    Ok(bytes) => {
      let mut headers = HeaderMap::new();
      headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
      headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
      );
      headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
      );
      (headers, bytes).into_response()
    }
    Err(_) => (StatusCode::NOT_FOUND, "Blob not found").into_response(),
  }
}

async fn api_blob_text(
  State(state): State<Arc<ViewerState>>,
  AxumPath(digest): AxumPath<String>,
) -> Response {
  if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
    return (StatusCode::BAD_REQUEST, "Invalid SHA-256 digest").into_response();
  }
  match state.store.get_blob(&digest) {
    Ok(bytes) => {
      let text = String::from_utf8_lossy(&bytes).to_string();
      axum::Json(json!({ "sha256": digest, "text": text })).into_response()
    }
    Err(_) => (StatusCode::NOT_FOUND, "Blob not found").into_response(),
  }
}

async fn api_events_sse(
  State(state): State<Arc<ViewerState>>,
  Query(q): Query<EventsQuery>,
) -> Sse<impl Stream<Item = std::result::Result<Event, Infallible>>> {
  let (tx, rx) = tokio::sync::mpsc::channel::<std::result::Result<Event, Infallible>>(64);
  let store = state.store.clone();
  let mut revisions = state.watch.revisions.clone();
  let mut revision = *revisions.borrow_and_update();
  let mut cursor = q.after.unwrap_or_else(|| {
    store
      .read_events_after(0)
      .ok()
      .and_then(|v| v.last().map(|e| e.seq))
      .unwrap_or(0)
  });

  tokio::spawn(async move {
    let _ = tx
      .send(Ok(
        Event::default()
          .event("hello")
          .data(json!({ "cursor": cursor }).to_string()),
      ))
      .await;
    loop {
      tokio::select! {
        _ = tx.closed() => return,
        changed = revisions.changed() => {
          if changed.is_err() {
            let _ = tx.send(Ok(Event::default().event("watch-error").data("File watcher stopped"))).await;
            return;
          }
        }
      }
      let next = *revisions.borrow_and_update();
      if revision != next {
        revision = next;
        if tx
          .send(Ok(
            Event::default()
              .event("project-changed")
              .data(next.to_string()),
          ))
          .await
          .is_err()
        {
          return;
        }
      }
      if let Ok(events) = store.read_events_after(cursor) {
        for ev in events {
          cursor = ev.seq;
          let Ok(data) = serde_json::to_string(&ev) else {
            continue;
          };
          if tx
            .send(Ok(
              Event::default()
                .id(ev.seq.to_string())
                .event("artflow")
                .data(data),
            ))
            .await
            .is_err()
          {
            return;
          }
        }
      }
      if tx.is_closed() {
        return;
      }
    }
  });

  Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::default())
}

fn serve_static_asset(state: &ViewerState, rel: &str) -> Response {
  let clean = rel.trim_start_matches('/');
  let target = if clean.is_empty() { "index.html" } else { clean };
  if target.contains('\\')
    || target.contains(':')
    || std::path::Path::new(target)
      .components()
      .any(|c| !matches!(c, std::path::Component::Normal(_)))
  {
    return (StatusCode::BAD_REQUEST, "Invalid asset path").into_response();
  }

  let canon_dist = std::fs::canonicalize(&state.web_dist_dir).ok();
  let safe_read = |path: &std::path::Path| -> Option<Vec<u8>> {
    let dist = canon_dist.as_ref()?;
    let canon = std::fs::canonicalize(path).ok()?;
    if !canon.starts_with(dist) {
      return None;
    }
    std::fs::read(&canon).ok()
  };

  let disk_path = state.web_dist_dir.join(target);
  let is_html_route = target == "index.html" || !target.contains('.');
  let bytes = safe_read(&disk_path).or_else(|| {
    if !target.contains('.') {
      safe_read(&state.web_dist_dir.join("index.html"))
    } else {
      None
    }
  });

  let Some(bytes) = bytes else {
    if is_html_route {
      let web_dir = state
        .web_dist_dir
        .parent()
        .map(crate::engine::clean_display_path)
        .unwrap_or_else(|| "web".into());
      let html_body = format!(
        "<!doctype html><html><body style='background:#0f1720;color:#e6f1f8;font-family:sans-serif;padding:32px'>\
         <h2>Artflow UI assets not built yet</h2>\
         <p>Run <code>npm --prefix {web_dir} install &amp;&amp; npm --prefix {web_dir} run build</code>, then refresh.</p>\
         </body></html>"
      );
      return (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html_body,
      )
        .into_response();
    }
    return (StatusCode::NOT_FOUND, "Asset not found").into_response();
  };

  if is_html_route {
    let html_str = String::from_utf8_lossy(&bytes);
    let meta_tag = format!(
      "<meta name=\"artflow-session\" content=\"{}\" />",
      state.session_token
    );
    let injected = if html_str.contains("</head>") {
      html_str.replacen("</head>", &format!("  {meta_tag}\n  </head>"), 1)
    } else {
      format!("{meta_tag}{html_str}")
    };
    return (
      [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
      ],
      injected,
    )
      .into_response();
  }

  let mime = if target.ends_with(".js") {
    "application/javascript; charset=utf-8"
  } else if target.ends_with(".css") {
    "text/css; charset=utf-8"
  } else if target.ends_with(".svg") {
    "image/svg+xml"
  } else if target.ends_with(".png") {
    "image/png"
  } else {
    "application/octet-stream"
  };

  (
    [
      (header::CONTENT_TYPE, mime),
      (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ],
    bytes,
  )
    .into_response()
}

async fn static_root(State(state): State<Arc<ViewerState>>) -> Response {
  serve_static_asset(&state, "index.html")
}

async fn static_any(
  State(state): State<Arc<ViewerState>>,
  AxumPath(path): AxumPath<String>,
) -> Response {
  serve_static_asset(&state, &path)
}

pub fn build_router(
  manifest_path: PathBuf,
  registry: Arc<NodeRegistry>,
  store: Store,
  web_dist_dir: PathBuf,
) -> Router {
  build_router_with_secrets(manifest_path, registry, store, web_dist_dir, SecretStore::new())
}

pub fn build_router_with_secrets(
  manifest_path: PathBuf,
  registry: Arc<NodeRegistry>,
  store: Store,
  web_dist_dir: PathBuf,
  secrets: SecretStore,
) -> Router {
  let state = Arc::new(ViewerState {
    watch: ProjectWatch::start(manifest_path.clone(), registry.clone(), store.root()),
    manifest_path,
    registry,
    store,
    web_dist_dir,
    run_lock: Arc::new(tokio::sync::Mutex::new(())),
    session_token: Uuid::new_v4().simple().to_string(),
    secrets,
  });

  Router::new()
    .route("/api/v1/project", get(api_project))
    .route("/api/v1/nodes/ui", get(api_nodes_ui_manifest))
    .route("/api/v1/nodes/ui/{id}/index.js", get(api_nodes_ui_js))
    .route("/api/v1/nodes/ui/{id}/styles.css", get(api_nodes_ui_css))
    .route("/api/v1/run", post(api_run_node))
    .route(
      "/api/v1/pipelines/{pipeline_id}/nodes/{node_id}/source",
      get(api_source).post(api_save_source),
    )
    .route("/api/v1/runs", get(api_runs))
    .route("/api/v1/runs/{run_id}", get(api_run_detail))
    .route("/api/v1/attempts", get(api_attempts))
    .route("/api/v1/preps", get(api_preps))
    .route("/api/v1/diff", get(api_diff))
    .route(
      "/api/v1/pipelines/{pipeline_id}/nodes/{node_id}/source-png",
      get(api_source_png),
    )
    .route("/api/v1/blobs/{digest}", get(api_blob_raw))
    .route("/api/v1/blobs/{digest}/png", get(api_blob_png))
    .route("/api/v1/blobs/{digest}/text", get(api_blob_text))
    .route("/api/v1/events", get(api_events_sse))
    .route("/", get(static_root))
    .route("/{*path}", get(static_any))
    .layer(middleware::from_fn(viewer_security_guard))
    .with_state(state)
}

pub fn default_web_dist_dir(explicit: Option<PathBuf>) -> PathBuf {
  if let Some(dir) = explicit {
    return dir;
  }
  if let Ok(env_dir) = std::env::var("ARTFLOW_WEB_DIST")
    && !env_dir.trim().is_empty()
  {
    return PathBuf::from(env_dir);
  }
  PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    .join("web")
    .join("dist")
}

pub fn serve_viewer(
  project: &LoadedProject,
  registry: Arc<NodeRegistry>,
  store: Store,
  preferred_port: u16,
  web_dist_override: Option<PathBuf>,
  secrets: SecretStore,
) -> Result<()> {
  let armed = secrets.available_names();
  let web_dist = default_web_dist_dir(web_dist_override);
  let router = build_router_with_secrets(
    project.manifest_path.clone(),
    registry,
    store,
    web_dist,
    secrets,
  );
  let rt = tokio::runtime::Builder::new_multi_thread()
    .enable_all()
    .build()
    .map_err(|e| ArtflowError::Other(format!("Tokio runtime error: {e}")))?;

  rt.block_on(async move {
    let preferred = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), preferred_port);
    let listener = match TcpListener::bind(preferred).await {
      Ok(l) => l,
      Err(_) => TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .await
        .map_err(|e| ArtflowError::Other(format!("Failed to bind loopback viewer: {e}")))?,
    };
    let bound = listener
      .local_addr()
      .map_err(|e| ArtflowError::Other(format!("local_addr: {e}")))?;
    println!("Artflow viewer running at http://{bound}");
    println!("Worktree: {}", project.repo_root.display());
    println!(
      "Armed provider secrets: {}",
      if armed.is_empty() {
        "none (paid execution disabled)".into()
      } else {
        armed.join(", ")
      }
    );
    println!("Press Ctrl+C to stop.");
    axum::serve(listener, router)
      .await
      .map_err(|e| ArtflowError::Other(format!("Viewer server error: {e}")))
  })
}
