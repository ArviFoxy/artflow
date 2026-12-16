use crate::engine::{NodeRunMode, collect_git_provenance, diff_runs, run_node_from_ui};
use crate::error::{ArtflowError, Result};
use crate::graph::{
  LoadedProject, LocalNode, NodeContext, NodeRegistry, ResolvedPipeline, load_project,
};
use crate::lockfile::load_lockfile;
use crate::nodes::loaders::execute_loader;
use crate::provider::google::GoogleProvider;
use crate::store::Store;
use crate::value::Value;
use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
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
use crate::watch::ProjectWatch;
use tokio::net::TcpListener;
use tokio_stream::wrappers::ReceiverStream;
use uuid::Uuid;

struct ViewerState {
  watch: ProjectWatch,
  manifest_path: PathBuf,
  registry: Arc<NodeRegistry>,
  store: Store,
  web_dist_dir: PathBuf,
  session_token: String,
  run_lock: Arc<tokio::sync::Mutex<()>>,
  /// In-memory Gemini API key supplied at viewer launch (never logged or returned over HTTP).
  gemini_api_key: Option<String>,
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
struct EventsQuery {
  after: Option<u64>,
}

#[derive(Deserialize)]
struct DiffQuery {
  a: String,
  b: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunNodeRequest {
  pipeline_id: String,
  node_id: String,
  mode: NodeRunMode,
  prep_id: Option<String>,
  request_digest: Option<String>,
}

/// Reject foreign browser requests before extracting any command payload.
async fn viewer_security_guard(req: axum::extract::Request, next: Next) -> Response {
  let method = req.method().clone();
  let path = req.uri().path().to_string();
  let is_allowed_post = method == Method::POST
    && (path == "/api/v1/run"
      || (path.starts_with("/api/v1/pipelines/") && path.ends_with("/source")));
  if method != Method::GET && method != Method::HEAD && !is_allowed_post {
    return (
      StatusCode::METHOD_NOT_ALLOWED,
      "Artflow viewer does not allow mutating pipeline definitions",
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
  resp.headers_mut().insert(
    header::CONTENT_SECURITY_POLICY,
    HeaderValue::from_static(
      "frame-ancestors 'none'; default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self'; connect-src 'self'",
    ),
  );
  resp
}

/// Evaluate live text with the same pure nodes as the runner.
/// For a saved run only read outputs that belong to its immutable record.
fn collect_pipeline_node_previews(
  pipe: &ResolvedPipeline,
  snapshot: Option<(&Store, &crate::store::RunRecord)>,
) -> BTreeMap<String, serde_json::Value> {
  let mut previews = BTreeMap::new();
  let mut values = BTreeMap::<(String, String), Value>::new();
  for id in &pipe.topo_order {
    let node = &pipe.nodes[id];
    let socket = match node.uses.as_str() {
      "core.load_text@1" | "text.concat@1" | "text.format@1" => "text",
      "core.load_yaml@1" => "data",
      _ => continue,
    };
    let value = if let Some((store, run)) = snapshot {
      run
        .nodes
        .get(id)
        .and_then(|record| record.outputs.get(socket))
        .and_then(|meta| store.load_value(meta).ok())
    } else if matches!(node.uses.as_str(), "text.concat@1" | "text.format@1") {
      let op: &dyn LocalNode = match node.uses.as_str() {
        "text.concat@1" => &crate::nodes::loaders::TextConcatNode,
        _ => &crate::nodes::format::FormatString,
      };
      let inputs = node
        .inputs
        .iter()
        .map(|socket| {
          let refs = node.bindings.get(&socket.name)?;
          let mut resolved = refs
            .iter()
            .map(|r| values.get(&(r.node.clone(), r.socket.clone())).cloned());
          let value = if matches!(socket.value_type, crate::ValueType::List(_)) {
            Value::List(resolved.collect::<Option<Vec<_>>>()?)
          } else {
            resolved.next()??
          };
          Some((socket.name.clone(), value))
        })
        .collect::<Option<BTreeMap<_, _>>>();
      let Some(inputs) = inputs else { continue };
      match op.execute(&NodeContext {
        node_id: id,
        inputs: &inputs,
        params: &node.params,
      }) {
        Ok(mut out) => out.values.remove(socket),
        Err(e) => {
          previews.insert(id.clone(), json!({"kind":"error","text":e.to_string()}));
          continue;
        }
      }
    } else {
      execute_loader(node)
        .ok()
        .and_then(|(mut out, _)| out.values.remove(socket))
    };
    if let Some(v) = &value {
      values.insert((id.clone(), socket.into()), v.clone());
    }
    let preview = match value {
      Some(Value::Text(text)) => json!({"kind":"text","text":text}),
      Some(Value::Struct { json: val, .. }) => {
        if let Some(hex) = val.as_str()
          && hex.len() == 7
          && hex.starts_with('#')
          && hex[1..].bytes().all(|b| b.is_ascii_hexdigit())
        {
          json!({"kind":"color","hex":hex})
        } else {
          let yaml = serde_yaml_ng::to_string(&val).unwrap_or_else(|_| val.to_string());
          json!({"kind":"yaml","text":yaml.trim()})
        }
      }
      _ => continue,
    };
    previews.insert(id.clone(), preview);
  }
  previews
}

async fn api_project(State(state): State<Arc<ViewerState>>) -> Response {
  match state.reload_project() {
    Ok(proj) => {
      let prov = collect_git_provenance(&proj.repo_root);
      let mut locks = serde_json::Map::new();
      let mut previews = serde_json::Map::new();
      let mut sources = serde_json::Map::new();
      for (id, pipe) in &proj.pipelines {
        let keys: BTreeMap<_, _> = pipe
          .nodes
          .iter()
          .filter_map(|(name, node)| {
            node.resolved_file.as_ref()?;
            let (_, digest) = execute_loader(node).ok()?;
            let key =
              crate::engine::compute_local_work_key(node, &BTreeMap::new(), Some(&digest)).ok()?;
            Some((name, key))
          })
          .collect();
        sources.insert(id.clone(), json!(keys));
        if let Ok(lock) = load_lockfile(pipe) {
          locks.insert(id.clone(), json!(lock));
        }
        previews.insert(
          id.clone(),
          json!(collect_pipeline_node_previews(pipe, None)),
        );
      }
      let payload = json!({
        "project_id": proj.manifest.project_id,
        "default_target": proj.manifest.default_target,
        "owned_dirs": proj.manifest.owned_dirs,
        "exports": proj.manifest.exports,
        "paid_enabled": state.gemini_api_key.is_some(),
        "provenance": prov,
        "pipelines": proj.pipelines,
        "lockfiles": locks,
        "node_previews": previews,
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
      axum::Json(json!({"error":e.to_string()})),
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
    Ok(Ok(())) => axum::Json(json!({"committed":true})).into_response(),
    Ok(Err(e)) => (
      StatusCode::CONFLICT,
      axum::Json(json!({"error":e.to_string()})),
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
    let provider = state_clone
      .gemini_api_key
      .clone()
      .map(GoogleProvider::with_api_key);
    let adapter_ref: Option<&dyn crate::provider::ProviderAdapter> = provider
      .as_ref()
      .map(|p| p as &dyn crate::provider::ProviderAdapter);
    let result = run_node_from_ui(
      &proj,
      &state_clone.registry,
      &state_clone.store,
      &req.pipeline_id,
      &req.node_id,
      req.mode,
      req.prep_id.as_deref().zip(req.request_digest.as_deref()),
      adapter_ref,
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
  match state.store.list_attempts(q.pipeline.as_deref()) {
    Ok(attempts) => axum::Json(json!({ "attempts": attempts })).into_response(),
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
  if node.uses != "core.load_png@1" {
    return (StatusCode::BAD_REQUEST, "Node is not a PNG loader").into_response();
  }
  let Some(path) = &node.resolved_file else {
    return (StatusCode::NOT_FOUND, "Loader file missing").into_response();
  };
  match std::fs::read(path) {
    Ok(bytes) => {
      let mut headers = HeaderMap::new();
      headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
      headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
      (headers, bytes).into_response()
    }
    Err(_) => (StatusCode::NOT_FOUND, "Source PNG not readable").into_response(),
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
        if tx.send(Ok(Event::default().event("project-changed").data(next.to_string()))).await.is_err() {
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
  let target = if clean.is_empty() {
    "index.html"
  } else {
    clean
  };
  if target.contains("..") || target.contains('\\') {
    return (StatusCode::BAD_REQUEST, "Invalid asset path").into_response();
  }

  let disk_path = state.web_dist_dir.join(target);
  let is_html_route = target == "index.html" || !target.contains('.');
  let bytes = std::fs::read(&disk_path).ok().or_else(|| {
    if !target.contains('.') {
      std::fs::read(state.web_dist_dir.join("index.html")).ok()
    } else {
      None
    }
  });

  let Some(bytes) = bytes else {
    if is_html_route {
      return (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        "<!doctype html><html><body style='background:#0f1720;color:#e6f1f8;font-family:sans-serif;padding:32px'><h2>Artflow UI assets not built yet</h2><p>Run <code>npm --prefix artflow/web install &amp;&amp; npm --prefix artflow/web run build</code>, then refresh.</p></body></html>",
      )
        .into_response();
    }
    return (StatusCode::NOT_FOUND, "Asset not found").into_response();
  };

  if is_html_route {
    // Inject the per-launch session token into index.html so only the same-origin browser page
    // can invoke POST /api/v1/run.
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
      [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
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
    "text/html; charset=utf-8"
  };

  ([(header::CONTENT_TYPE, mime)], bytes).into_response()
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
  build_router_with_secret(manifest_path, registry, store, web_dist_dir, None)
}

pub fn build_router_with_secret(
  manifest_path: PathBuf,
  registry: Arc<NodeRegistry>,
  store: Store,
  web_dist_dir: PathBuf,
  gemini_api_key: Option<String>,
) -> Router {
  let state = Arc::new(ViewerState {
    watch: ProjectWatch::start(manifest_path.clone(), registry.clone(), store.root()),
    manifest_path,
    registry,
    store,
    web_dist_dir,
    run_lock: Arc::new(tokio::sync::Mutex::new(())),
    session_token: Uuid::new_v4().simple().to_string(),
    gemini_api_key,
  });

  Router::new()
    .route("/api/v1/project", get(api_project))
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
    .route("/api/v1/blobs/{digest}/png", get(api_blob_png))
    .route("/api/v1/blobs/{digest}/text", get(api_blob_text))
    .route("/api/v1/events", get(api_events_sse))
    .route("/", get(static_root))
    .route("/{*path}", get(static_any))
    .layer(middleware::from_fn(viewer_security_guard))
    .with_state(state)
}

pub fn default_web_dist_dir(repo_root: &std::path::Path) -> PathBuf {
  if let Ok(env_dir) = std::env::var("ARTFLOW_WEB_DIST") {
    return PathBuf::from(env_dir);
  }
  let repo_dist = repo_root.join("artflow").join("web").join("dist");
  if repo_dist.is_dir() {
    return repo_dist;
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
  gemini_api_key: Option<String>,
) -> Result<()> {
  let paid_armed = gemini_api_key.is_some();
  let web_dist = default_web_dist_dir(&project.repo_root);
  let router = build_router_with_secret(
    project.manifest_path.clone(),
    registry,
    store,
    web_dist,
    gemini_api_key,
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
      "Paid Google Gemini execution from UI: {}",
      if paid_armed {
        "ARMED (in-memory secret)"
      } else {
        "disabled (no key supplied)"
      }
    );
    println!("Press Ctrl+C to stop.");
    axum::serve(listener, router)
      .await
      .map_err(|e| ArtflowError::Other(format!("Viewer server error: {e}")))
  })
}
