use crate::engine::{collect_git_provenance, diff_runs};
use crate::error::{ArtflowError, Result};
use crate::graph::{LoadedProject, NodeRegistry, load_project};
use crate::lockfile::load_lockfile;
use crate::store::Store;
use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_core::Stream;
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_stream::wrappers::ReceiverStream;

struct ViewerState {
  manifest_path: PathBuf,
  registry: Arc<NodeRegistry>,
  store: Store,
  web_dist_dir: PathBuf,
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

/// Strictly enforces read-only GET/HEAD and loopback-only Origin checks.
async fn read_only_guard(req: axum::extract::Request, next: Next) -> Response {
  if req.method() != Method::GET && req.method() != Method::HEAD {
    return (
      StatusCode::METHOD_NOT_ALLOWED,
      "Artflow viewer is strictly read-only",
    )
      .into_response();
  }
  if let Some(origin) = req.headers().get(header::ORIGIN) {
    let ok = origin
      .to_str()
      .ok()
      .is_some_and(|o| o.starts_with("http://127.0.0.1:") || o.starts_with("http://localhost:"));
    if !ok {
      return (StatusCode::FORBIDDEN, "Foreign origin rejected").into_response();
    }
  }
  let mut resp = next.run(req).await;
  resp.headers_mut().insert(
    header::CONTENT_SECURITY_POLICY,
    HeaderValue::from_static(
      "default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self'; connect-src 'self'",
    ),
  );
  resp
}

async fn api_project(State(state): State<Arc<ViewerState>>) -> Response {
  match state.reload_project() {
    Ok(proj) => {
      let prov = collect_git_provenance(&proj.repo_root);
      let mut locks = serde_json::Map::new();
      for (id, pipe) in &proj.pipelines {
        if let Ok(lock) = load_lockfile(pipe) {
          locks.insert(id.clone(), json!(lock));
        }
      }
      let payload = json!({
        "project_id": proj.manifest.project_id,
        "default_target": proj.manifest.default_target,
        "owned_dirs": proj.manifest.owned_dirs,
        "exports": proj.manifest.exports,
        "provenance": prov,
        "pipelines": proj.pipelines,
        "lockfiles": locks,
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
    Ok(Some(run)) => axum::Json(run).into_response(),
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

async fn api_diff(
  State(state): State<Arc<ViewerState>>,
  Query(q): Query<DiffQuery>,
) -> Response {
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
    let mut interval = tokio::time::interval(Duration::from_millis(250));
    loop {
      interval.tick().await;
      if let Ok(events) = store.read_events_after(cursor) {
        for ev in events {
          cursor = ev.seq;
          let Ok(data) = serde_json::to_string(&ev) else {
            continue;
          };
          if tx
            .send(Ok(Event::default().id(ev.seq.to_string()).event("artflow").data(data)))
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
  // Reject path traversal.
  if target.contains("..") || target.contains('\\') {
    return (StatusCode::BAD_REQUEST, "Invalid asset path").into_response();
  }

  let disk_path = state.web_dist_dir.join(target);
  let bytes = std::fs::read(&disk_path)
    .ok()
    .or_else(|| {
      // SPA fallback to index.html for client-side routes like `/runs/<id>`.
      if !target.contains('.') {
        std::fs::read(state.web_dist_dir.join("index.html")).ok()
      } else {
        None
      }
    });

  let Some(bytes) = bytes else {
    if !target.contains('.') {
      return (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        "<!doctype html><html><body style='background:#0f1720;color:#e6f1f8;font-family:sans-serif;padding:32px'><h2>Artflow UI assets not built yet</h2><p>Run <code>npm --prefix artflow/web install &amp;&amp; npm --prefix artflow/web run build</code>, then refresh.</p></body></html>",
      )
        .into_response();
    }
    return (StatusCode::NOT_FOUND, "Asset not found").into_response();
  };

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
  let state = Arc::new(ViewerState {
    manifest_path,
    registry,
    store,
    web_dist_dir,
  });

  Router::new()
    .route("/api/v1/project", get(api_project))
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
    .layer(middleware::from_fn(read_only_guard))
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
) -> Result<()> {
  let web_dist = default_web_dist_dir(&project.repo_root);
  let router = build_router(
    project.manifest_path.clone(),
    registry,
    store,
    web_dist,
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
    println!("Artflow read-only viewer running at http://{bound}");
    println!("Worktree: {}", project.repo_root.display());
    println!("Press Ctrl+C to stop.");
    axum::serve(listener, router)
      .await
      .map_err(|e| ArtflowError::Other(format!("Viewer server error: {e}")))
  })
}
