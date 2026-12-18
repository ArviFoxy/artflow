use artflow::graph::{NodeRegistry, load_project};
use artflow::provider::SecretStore;
use artflow::provider::google::GoogleImageNode;
use artflow::provider::openai::OpenAiImageNode;
use artflow::store::Store;
use artflow::value::{AlphaMode, ColorSpace, ImageData};
use artflow::viewer::{build_router_with_secrets, default_web_dist_dir};
use base64::Engine as _;
use clap::Parser;
use serde_json::json;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::net::TcpListener;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

#[derive(Parser)]
struct Args {
  #[arg(long)]
  manifest: PathBuf,
  #[arg(long, default_value_t = 0)]
  port: u16,
  #[arg(long)]
  web_dist: Option<PathBuf>,
  /// Repeatable named secret file (`--secret google=/path/to/key`).
  #[arg(long = "secret", value_name = "NAME=PATH")]
  secrets: Vec<String>,
  /// Arm deterministic test secrets (`google`, `openai`) in memory without temp key files.
  #[arg(long)]
  arm_mock_secrets: bool,
}

fn solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
  let mut buf = Vec::with_capacity((width * height * 4) as usize);
  for y in 0..height {
    for x in 0..width {
      let border = x < 4 || y < 4 || x + 4 >= width || y + 4 >= height;
      if border {
        buf.extend_from_slice(&[240, 245, 250, 255]);
      } else {
        buf.extend_from_slice(&rgba);
      }
    }
  }
  ImageData::new(width, height, ColorSpace::Srgb, AlphaMode::Straight, buf)
    .unwrap()
    .encode_png()
    .unwrap()
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
  !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

struct GoogleOkResponder {
  counter: AtomicUsize,
}

impl Respond for GoogleOkResponder {
  fn respond(&self, _request: &Request) -> ResponseTemplate {
    let n = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
    let palette = [
      [56, 189, 248, 255],
      [251, 191, 36, 255],
      [167, 139, 250, 255],
      [52, 211, 153, 255],
    ];
    let png = solid_png(48, 48, palette[(n - 1) % palette.len()]);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    ResponseTemplate::new(200).set_body_json(json!({
      "modelVersion": "gemini-3-pro-image-preview",
      "responseId": format!("goog-mock-{n}"),
      "usageMetadata": {
        "promptTokenCount": 610,
        "candidatesTokenCount": 1120,
        "totalTokenCount": 1730,
        "promptTokensDetails": [
          { "modality": "TEXT", "tokenCount": 50 },
          { "modality": "IMAGE", "tokenCount": 560 }
        ],
        "candidatesTokensDetails": [
          { "modality": "IMAGE", "tokenCount": 1120 }
        ]
      },
      "candidates": [{
        "content": {
          "parts": [{
            "inlineData": {
              "mimeType": "image/png",
              "data": b64
            }
          }]
        }
      }]
    }))
  }
}

struct GoogleErrorEchoResponder;

impl Respond for GoogleErrorEchoResponder {
  fn respond(&self, request: &Request) -> ResponseTemplate {
    let key = request
      .headers
      .get("x-goog-api-key")
      .and_then(|v| v.to_str().ok())
      .unwrap_or("missing-key");
    ResponseTemplate::new(429).set_body_json(json!({
      "error": {
        "code": 429,
        "message": format!("Rate limit exceeded for credential {key}")
      }
    }))
  }
}

struct OpenAiResponder {
  counter: AtomicUsize,
}

impl Respond for OpenAiResponder {
  fn respond(&self, request: &Request) -> ResponseTemplate {
    if contains_bytes(&request.body, b"mock-500") {
      let auth = request
        .headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
      let token = auth.strip_prefix("Bearer ").unwrap_or(auth);
      return ResponseTemplate::new(500).set_body_json(json!({
        "error": {
          "message": format!("Upstream error for bearer {token}")
        }
      }));
    }
    let n = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
    let color = if contains_bytes(&request.body, b"input_0.png") {
      [45, 212, 191, 255]
    } else {
      [244, 114, 182, 255]
    };
    let png = solid_png(48, 48, color);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    ResponseTemplate::new(200)
      .insert_header("x-request-id", format!("oai-mock-{n}"))
      .set_body_json(json!({
        "created": 1700000000 + n as i64,
        "data": [{ "b64_json": b64 }],
        "usage": {
          "input_tokens": 40,
          "input_tokens_details": { "text_tokens": 40, "image_tokens": 0 },
          "output_tokens": 1056,
          "output_tokens_details": { "text_tokens": 0, "image_tokens": 1056 },
          "total_tokens": 1096
        }
      }))
  }
}

#[tokio::main]
async fn main() {
  let args = Args::parse();
  let mock_server = MockServer::start().await;

  Mock::given(method("POST"))
    .and(path("/v1beta/models/mock-ok:generateContent"))
    .respond_with(GoogleOkResponder {
      counter: AtomicUsize::new(0),
    })
    .mount(&mock_server)
    .await;

  Mock::given(method("POST"))
    .and(path("/v1beta/models/mock-429:generateContent"))
    .respond_with(GoogleErrorEchoResponder)
    .mount(&mock_server)
    .await;

  let bad_png_b64 = base64::engine::general_purpose::STANDARD.encode(b"not-a-valid-png");
  Mock::given(method("POST"))
    .and(path("/v1beta/models/mock-bad-png:generateContent"))
    .respond_with(ResponseTemplate::new(200).set_body_json(json!({
      "modelVersion": "mock-bad-png-v1",
      "responseId": "goog-bad-png",
      "candidates": [{
        "content": {
          "parts": [{
            "inlineData": {
              "mimeType": "image/png",
              "data": bad_png_b64
            }
          }]
        }
      }]
    })))
    .mount(&mock_server)
    .await;

  Mock::given(method("POST"))
    .and(path("/v1beta/models/mock-drop:generateContent"))
    .respond_with_err(|_: &Request| {
      std::io::Error::new(std::io::ErrorKind::ConnectionReset, "mock dropped connection")
    })
    .mount(&mock_server)
    .await;

  Mock::given(method("POST"))
    .and(path("/v1/images/generations"))
    .respond_with(OpenAiResponder {
      counter: AtomicUsize::new(0),
    })
    .mount(&mock_server)
    .await;

  Mock::given(method("POST"))
    .and(path("/v1/images/edits"))
    .respond_with(OpenAiResponder {
      counter: AtomicUsize::new(100),
    })
    .mount(&mock_server)
    .await;

  let mut registry: NodeRegistry = artflow::default_registry();
  registry.register_provider(GoogleImageNode::with_transport_base(mock_server.uri()));
  registry.register_provider(OpenAiImageNode::with_transport_base(mock_server.uri()));
  let registry = Arc::new(registry);

  let mut secrets = SecretStore::new();
  if args.arm_mock_secrets {
    secrets.insert("google", "test-google-secret-key");
    secrets.insert("openai", "test-openai-secret-key");
  }
  for spec in args.secrets {
    let (name, path_str) = spec
      .split_once('=')
      .expect("Invalid --secret argument (expected NAME=PATH)");
    let val = std::fs::read_to_string(path_str.trim()).expect("Failed to read secret file");
    secrets.insert(name.trim(), val.trim());
  }

  let project = load_project(&args.manifest, &registry).expect("Failed to load manifest");
  let store = Store::open(&project.manifest.project_id).expect("Failed to open store");
  let web_dist = default_web_dist_dir(args.web_dist);
  let router =
    build_router_with_secrets(project.manifest_path, registry, store, web_dist, secrets);

  let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), args.port);
  let listener = TcpListener::bind(addr)
    .await
    .expect("Failed to bind test viewer");
  let bound = listener.local_addr().expect("local_addr");
  println!("Artflow viewer running at http://{bound}");
  println!("Mock provider server at {}", mock_server.uri());
  let _ = std::io::stdout().flush();

  axum::serve(listener, router)
    .await
    .expect("Test viewer server error");
}
