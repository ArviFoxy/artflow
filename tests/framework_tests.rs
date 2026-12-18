use artflow::engine::{
  BuildOptions, NodeRunMode, build_target, collect_git_provenance, diff_runs, export_target,
  generate_paid_target, pin_attempt, plan_target, prepare_paid_target, run_node_from_ui,
  run_node_from_ui_with_secrets, verify_locked_offline, verify_locked_offline_checked,
};
use artflow::graph::{
  ExecutionClass, LoaderContext, LoaderNode, NodeDescriptor, NodePack, NodeRegistry, NodeUiBundle,
  SocketSpec, UiAsset, load_project,
};
use artflow::lockfile::all_pinned_digests;
use artflow::provider::google::{build_request_payload, parse_response_payload};
use artflow::provider::openai;
use artflow::provider::{
  FrozenProviderRequest, GenerateOptions, ProviderAdapter, ProviderContext, ProviderDispatchError,
  ProviderNode, ProviderResponse, SecretStore,
};
use artflow::store::{AttemptOutcome, NodeStatus, Store};
use artflow::{AlphaMode, ColorSpace, ImageData, NodeOutput, Value, ValueType};
use base64::Engine as _;
use serde_json::json;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

fn make_solid_png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
  let mut buf = Vec::with_capacity((w * h * 4) as usize);
  for _ in 0..(w * h) {
    buf.extend_from_slice(&rgba);
  }
  ImageData::new(w, h, ColorSpace::Srgb, AlphaMode::Straight, buf)
    .unwrap()
    .encode_png()
    .unwrap()
}

fn write_fixture_project(root: &Path) -> std::path::PathBuf {
  fs::create_dir_all(root.join("emblem")).unwrap();
  fs::create_dir_all(root.join("out_owned")).unwrap();
  fs::write(
    root.join("emblem/crest.png"),
    make_solid_png(16, 16, [255, 196, 75, 255]),
  )
  .unwrap();
  fs::write(
    root.join("emblem/ref1.png"),
    make_solid_png(16, 16, [34, 155, 156, 255]),
  )
  .unwrap();
  fs::write(root.join("emblem/guide.txt"), "Crisp painted illustration.").unwrap();
  fs::write(root.join("emblem/finish.txt"), "Paint centered on transparency.").unwrap();
  fs::write(
    root.join("emblem/palette.yml"),
    "primary: '#ffc44b'\nsecondary: '#c4d6eb'\n",
  )
  .unwrap();

  fs::write(
    root.join("emblem/pipeline.yml"),
    r#"format: 1
id: emblem
nodes:
  source:
    uses: core.load_png@1
    with: { file: crest.png }
  ref1:
    uses: core.load_png@1
    with: { file: ref1.png }
  guide:
    uses: core.load_text@1
    with: { file: guide.txt }
  finish:
    uses: core.load_text@1
    with: { file: finish.txt }
  prompt:
    uses: text.concat@1
    in: { parts: [guide.text, finish.text] }
  thumb:
    uses: image.resize@1
    in: { image: source.rgba }
    with: { width: 8, height: 8, filter: lanczos3 }
  paint:
    uses: google.generate_image@1
    in:
      prompt: prompt.text
      images: [source.rgba, ref1.rgba]
    with:
      model: gemini-image-test
      size: 1K
      aspect_ratio: "1:1"
      seed: 42
  study:
    uses: image.grid@1
    preview_only: true
    in: { images: [paint.rgba] }
    with: { widths: [16, 8], filter: lanczos3 }
targets:
  preview: thumb.rgba
  candidate: paint.rgba
  study: study.rgba
"#,
  )
  .unwrap();

  let manifest_path = root.join("artflow.yml");
  fs::write(
    &manifest_path,
    r#"format: 1
project_id: test-fixture
default_target: emblem:preview
source_roots:
  - .
owned_dirs:
  - out_owned
pipelines:
  emblem: emblem/pipeline.yml
exports:
  out_owned/preview.png:
    target: emblem:preview
    locked: true
"#,
  )
  .unwrap();
  manifest_path
}

enum FakeBehavior {
  Success(Vec<u8>),
  InvalidPng,
  Rejected(String),
  Timeout,
}

struct FakeProvider {
  behavior: Mutex<Vec<FakeBehavior>>,
  calls: Mutex<usize>,
}

impl FakeProvider {
  fn new(behaviors: Vec<FakeBehavior>) -> Self {
    Self {
      behavior: Mutex::new(behaviors),
      calls: Mutex::new(0),
    }
  }

  fn call_count(&self) -> usize {
    *self.calls.lock().unwrap()
  }
}

impl ProviderAdapter for FakeProvider {
  fn name(&self) -> &str {
    "fake"
  }

  fn dispatch(
    &self,
    req: &FrozenProviderRequest,
  ) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
    *self.calls.lock().unwrap() += 1;
    let next = self.behavior.lock().unwrap().remove(0);
    match next {
      FakeBehavior::Success(png_bytes) => Ok(ProviderResponse {
        png_bytes,
        raw_response_bytes: format!("{{\"ok\":true,\"model\":\"{}\"}}", req.model).into_bytes(),
        provider_request_id: Some("fake-req-1".into()),
        returned_model: Some(req.model.clone()),
        usage: None,
      }),
      FakeBehavior::InvalidPng => Ok(ProviderResponse {
        png_bytes: b"not-a-valid-png".to_vec(),
        raw_response_bytes: b"{\"corrupt\":true}".to_vec(),
        provider_request_id: Some("fake-bad-png".into()),
        returned_model: Some(req.model.clone()),
        usage: None,
      }),
      FakeBehavior::Rejected(msg) => Err(ProviderDispatchError::Rejected {
        message: msg,
        raw_response: Some(b"{\"error\":\"rejected\"}".to_vec()),
      }),
      FakeBehavior::Timeout => Err(ProviderDispatchError::UnknownOutcome {
        message: "simulated socket timeout".into(),
      }),
    }
  }
}

#[test]
fn validation_rejects_duplicate_keys_unknown_fields_cycles_escapes_and_lfs() {
  let tmp = TempDir::new().unwrap();
  let reg = artflow::default_registry();

  let manifest = write_fixture_project(tmp.path());
  fs::write(
    tmp.path().join("emblem/pipeline.yml"),
    "format: 1\nid: emblem\nnodes:\n  a:\n    uses: core.load_text@1\n    with: { file: guide.txt }\n  a:\n    uses: core.load_text@1\n    with: { file: finish.txt }\ntargets:\n  t: a.text\n",
  )
  .unwrap();
  let err = load_project(&manifest, &reg).unwrap_err().to_string();
  assert!(err.contains("Duplicate YAML key"), "got: {err}");

  fs::write(
    tmp.path().join("emblem/pipeline.yml"),
    "format: 1\nid: emblem\nextra_bogus: 123\nnodes: {}\ntargets: {}\n",
  )
  .unwrap();
  assert!(load_project(&manifest, &reg).is_err());

  fs::write(
    tmp.path().join("emblem/pipeline.yml"),
    r#"format: 1
id: emblem
nodes:
  a:
    uses: text.concat@1
    in: { parts: [b.text] }
  b:
    uses: text.concat@1
    in: { parts: [a.text] }
targets:
  t: a.text
"#,
  )
  .unwrap();
  let err = load_project(&manifest, &reg).unwrap_err().to_string();
  assert!(err.contains("Cycle detected"), "got: {err}");

  let tmp2 = TempDir::new().unwrap();
  let manifest2 = write_fixture_project(tmp2.path());
  fs::write(
    tmp2.path().join("emblem/crest.png"),
    "version https://git-lfs.github.com/spec/v1\noid sha256:abc\nsize 123\n",
  )
  .unwrap();
  let err = load_project(&manifest2, &reg).unwrap_err().to_string();
  assert!(err.contains("Unresolved Git LFS pointer"), "got: {err}");
}

#[test]
fn offline_build_caching_diff_and_ownership_verification() {
  let tmp = TempDir::new().unwrap();
  let data_tmp = TempDir::new().unwrap();
  let manifest = write_fixture_project(tmp.path());
  let reg = artflow::default_registry();
  let project = load_project(&manifest, &reg).unwrap();
  let store = Store::open_at(data_tmp.path().to_path_buf()).unwrap();

  let (run1, _) =
    build_target(&project, &reg, &store, "emblem:preview", &BuildOptions::default()).unwrap();
  assert_eq!(run1.status, "succeeded");
  assert_eq!(run1.nodes["thumb"].status, NodeStatus::Succeeded);
  assert!(run1.materialized_outputs.contains_key("emblem:preview"));

  let (run2, _) =
    build_target(&project, &reg, &store, "emblem:preview", &BuildOptions::default()).unwrap();
  assert_eq!(run2.nodes["thumb"].status, NodeStatus::Cached);

  fs::write(
    tmp.path().join("emblem/crest.png"),
    make_solid_png(16, 16, [100, 200, 255, 255]),
  )
  .unwrap();
  let project2 = load_project(&manifest, &reg).unwrap();
  let plan = plan_target(&project2, &reg, &store, "emblem:preview").unwrap();
  assert_eq!(plan.nodes.last().unwrap().action, "build");
  let (run3, _) =
    build_target(&project2, &reg, &store, "emblem:preview", &BuildOptions::default()).unwrap();
  assert_eq!(run3.nodes["thumb"].status, NodeStatus::Succeeded);

  let (diff, img_res) = diff_runs(&project2, &store, &run1.run_id, &run3.run_id, true).unwrap();
  assert!(!img_res.unwrap().identical);
  assert!(diff.diff_sheet_path.as_ref().is_some_and(|p| Path::new(p).is_file()));

  let exported = export_target(&project2, &reg, &store, "emblem:preview", false).unwrap();
  assert_eq!(exported.len(), 1);
  let verified = verify_locked_offline(&project2, &reg, &store).unwrap();
  assert_eq!(verified.len(), 1);

  fs::write(
    tmp.path().join("out_owned/preview.png"),
    make_solid_png(8, 8, [0, 0, 0, 255]),
  )
  .unwrap();
  let err = verify_locked_offline(&project2, &reg, &store).unwrap_err().to_string();
  assert!(
    err.contains("Hand-edits or off-pipeline scripts are forbidden"),
    "got: {err}"
  );

  export_target(&project2, &reg, &store, "emblem:preview", false).unwrap();
  fs::write(
    tmp.path().join("out_owned/sneaky.png"),
    make_solid_png(4, 4, [255, 0, 0, 255]),
  )
  .unwrap();
  let err = verify_locked_offline(&project2, &reg, &store).unwrap_err().to_string();
  assert!(err.contains("Unmanaged file"), "got: {err}");
}

#[test]
fn paid_protocol_guardrails_history_pinning_and_cache_prune() {
  let tmp = TempDir::new().unwrap();
  let data_tmp = TempDir::new().unwrap();
  let manifest = write_fixture_project(tmp.path());
  let reg = artflow::default_registry();
  let project = load_project(&manifest, &reg).unwrap();
  let store = Store::open_at(data_tmp.path().to_path_buf()).unwrap();

  let (blocked_run, _) =
    build_target(&project, &reg, &store, "emblem:candidate", &BuildOptions::default()).unwrap();
  assert_eq!(blocked_run.status, "blocked");
  assert_eq!(blocked_run.nodes["paint"].status, NodeStatus::Blocked);

  let (prep1, _) = prepare_paid_target(&project, &reg, &store, "emblem:candidate").unwrap();
  assert_eq!(prep1.input_image_sha256s.len(), 2);

  let sample1_png = make_solid_png(16, 16, [250, 210, 90, 255]);
  let sample2_png = make_solid_png(16, 16, [230, 180, 60, 255]);
  let fake = FakeProvider::new(vec![
    FakeBehavior::Success(sample1_png.clone()),
    FakeBehavior::Success(sample2_png.clone()),
    FakeBehavior::InvalidPng,
    FakeBehavior::Rejected("rate limit".into()),
    FakeBehavior::Timeout,
  ]);

  let bad_opts = GenerateOptions {
    allow_paid_generation: false,
    prep_id: prep1.prep_id.clone(),
    expected_request_digest: prep1.request_digest.clone(),
    max_requests: 1,
    hourly_limit: artflow::engine::default_hourly_limit(),
    max_cost_usd: None,
    hourly_usd_limit: None,
  };
  assert!(generate_paid_target(&project, &reg, &store, "emblem:candidate", &bad_opts, &fake).is_err());
  assert_eq!(fake.call_count(), 0);

  // Unknown-pricing model refuses --max-cost-usd pre-flight without consuming prep.
  let capped_unknown_opts = GenerateOptions {
    allow_paid_generation: true,
    prep_id: prep1.prep_id.clone(),
    expected_request_digest: prep1.request_digest.clone(),
    max_requests: 1,
    hourly_limit: artflow::engine::default_hourly_limit(),
    max_cost_usd: Some(0.50),
    hourly_usd_limit: None,
  };
  let cap_err =
    generate_paid_target(&project, &reg, &store, "emblem:candidate", &capped_unknown_opts, &fake)
      .unwrap_err()
      .to_string();
  assert!(cap_err.contains("pricing is unknown"), "got: {cap_err}");
  assert_eq!(fake.call_count(), 0);

  let ok_opts = GenerateOptions {
    allow_paid_generation: true,
    prep_id: prep1.prep_id.clone(),
    expected_request_digest: prep1.request_digest.clone(),
    max_requests: 1,
    hourly_limit: artflow::engine::default_hourly_limit(),
    max_cost_usd: None,
    hourly_usd_limit: None,
  };
  let att1 = generate_paid_target(&project, &reg, &store, "emblem:candidate", &ok_opts, &fake).unwrap();
  assert_eq!(att1.outcome, AttemptOutcome::Succeeded);
  assert_eq!(fake.call_count(), 1);

  assert!(generate_paid_target(&project, &reg, &store, "emblem:candidate", &ok_opts, &fake).is_err());
  assert_eq!(fake.call_count(), 1);

  let (prep2, _) = prepare_paid_target(&project, &reg, &store, "emblem:candidate").unwrap();
  assert_eq!(prep2.matching_attempts.len(), 1);
  let att2 = generate_paid_target(
    &project,
    &reg,
    &store,
    "emblem:candidate",
    &GenerateOptions {
      prep_id: prep2.prep_id,
      expected_request_digest: prep2.request_digest,
      ..ok_opts
    },
    &fake,
  )
  .unwrap();
  assert_eq!(att2.outcome, AttemptOutcome::Succeeded);
  assert_ne!(att1.attempt_id, att2.attempt_id);

  let (prep3, _) = prepare_paid_target(&project, &reg, &store, "emblem:candidate").unwrap();
  let att3 = generate_paid_target(
    &project,
    &reg,
    &store,
    "emblem:candidate",
    &GenerateOptions {
      prep_id: prep3.prep_id,
      expected_request_digest: prep3.request_digest,
      ..ok_opts
    },
    &fake,
  )
  .unwrap();
  assert_eq!(att3.outcome, AttemptOutcome::Rejected);
  assert!(att3.output_png_sha256.is_some());

  let (prep4, _) = prepare_paid_target(&project, &reg, &store, "emblem:candidate").unwrap();
  let att4 = generate_paid_target(
    &project,
    &reg,
    &store,
    "emblem:candidate",
    &GenerateOptions {
      prep_id: prep4.prep_id,
      expected_request_digest: prep4.request_digest,
      ..ok_opts
    },
    &fake,
  )
  .unwrap();
  assert_eq!(att4.outcome, AttemptOutcome::Rejected);

  let (prep5, _) = prepare_paid_target(&project, &reg, &store, "emblem:candidate").unwrap();
  let att5 = generate_paid_target(
    &project,
    &reg,
    &store,
    "emblem:candidate",
    &GenerateOptions {
      prep_id: prep5.prep_id,
      expected_request_digest: prep5.request_digest,
      ..ok_opts
    },
    &fake,
  )
  .unwrap();
  assert_eq!(att5.outcome, AttemptOutcome::Unknown);

  let build = |selector| build_target(&project, &reg, &store, selector, &BuildOptions::default()).unwrap().0;
  let study = build("emblem:study");
  assert_eq!(study.status, "succeeded");
  assert_eq!(study.nodes["paint"].preview_png_sha256, att2.output_png_sha256);
  assert_eq!(study.nodes["paint"].metrics["preview_attempt"], att2.attempt_id);
  assert_eq!(build("emblem:candidate").status, "blocked");
  assert_eq!(fake.call_count(), 5);

  let lock_path = pin_attempt(&project, &reg, &store, "emblem:candidate", &att1.attempt_id, false).unwrap();
  assert!(lock_path.is_file());

  let pinned = all_pinned_digests(&project).unwrap();
  let _ = store.prune_local_cache(&pinned).unwrap();
  assert_eq!(store.list_attempts(None).unwrap().len(), 5);
  assert!(store.get_blob(att1.output_png_sha256.as_ref().unwrap()).is_ok());

  let (replayed, _) =
    build_target(&project, &reg, &store, "emblem:candidate", &BuildOptions::default()).unwrap();
  assert_eq!(replayed.status, "succeeded");
  assert_eq!(replayed.nodes["paint"].status, NodeStatus::PinnedReplay);

  fs::write(tmp.path().join("emblem/finish.txt"), "Different shading style.").unwrap();
  let project_changed = load_project(&manifest, &reg).unwrap();
  let (stale_run, _) = build_target(
    &project_changed,
    &reg,
    &store,
    "emblem:candidate",
    &BuildOptions::default(),
  )
  .unwrap();
  assert_eq!(stale_run.status, "blocked");
  assert_eq!(stale_run.nodes["paint"].status, NodeStatus::Blocked);
  let missing = build("emblem:study");
  assert_eq!(missing.status, "blocked");
  assert_eq!(missing.nodes["study"].diagnostics[0].code, "PREVIEW_UNAVAILABLE");
  assert_eq!(fake.call_count(), 5);
}

#[test]
fn preview_only_studies_cannot_feed_other_nodes_or_exports() {
  let tmp = TempDir::new().unwrap();
  let manifest = write_fixture_project(tmp.path());
  let reg = artflow::default_registry();
  let original = fs::read_to_string(&manifest).unwrap();
  fs::write(
    &manifest,
    original.replace("target: emblem:preview", "target: emblem:study"),
  )
  .unwrap();
  assert!(
    load_project(&manifest, &reg)
      .unwrap_err()
      .to_string()
      .contains("cannot be exported")
  );
  fs::write(&manifest, original).unwrap();
  let path = tmp.path().join("emblem/pipeline.yml");
  let recipe = fs::read_to_string(&path)
    .unwrap()
    .replace("image: source.rgba", "image: study.rgba");
  fs::write(path, recipe).unwrap();
  assert!(
    load_project(&manifest, &reg)
      .unwrap_err()
      .to_string()
      .contains("terminal local")
  );
}

#[test]
fn google_and_openai_payload_serialization_and_response_decoding() {
  let png = make_solid_png(4, 4, [10, 20, 30, 255]);
  let req = FrozenProviderRequest {
    provider: "google".into(),
    endpoint:
      "https://generativelanguage.googleapis.com/v1beta/models/gemini-image-test:generateContent"
        .into(),
    model: "gemini-image-test".into(),
    prompt_text: "Paint emblem".into(),
    prompt_sha256: "abc".into(),
    input_pngs: vec![png.clone()],
    input_image_sha256s: vec!["def".into()],
    params: [("seed".into(), json!(42)), ("size".into(), json!("1K"))]
      .into_iter()
      .collect(),
    request_digest: "req1".into(),
  };
  let body = build_request_payload(&req);
  assert_eq!(body["contents"][0]["parts"].as_array().unwrap().len(), 2);
  assert_eq!(body["generationConfig"]["seed"], json!(42));

  let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
  let resp_json = json!({
    "modelVersion": "gemini-image-test-001",
    "responseId": "resp-123",
    "candidates": [{
      "content": {
        "parts": [{
          "inlineData": { "mimeType": "image/png", "data": b64 }
        }]
      }
    }]
  });
  let parsed = parse_response_payload(resp_json.to_string().as_bytes()).unwrap();
  assert_eq!(parsed.png_bytes, png);
  assert_eq!(parsed.provider_request_id.as_deref(), Some("resp-123"));

  // OpenAI generation (JSON) & edit (multipart/form-data) payloads + response parsing.
  let oai_req = FrozenProviderRequest {
    provider: "openai".into(),
    endpoint: openai::endpoint_for_request(true),
    model: "gpt-image-1".into(),
    prompt_text: "Paint emblem".into(),
    prompt_sha256: "abc".into(),
    input_pngs: vec![png.clone()],
    input_image_sha256s: vec!["def".into()],
    params: [
      ("size".into(), json!("1024x1024")),
      ("background".into(), json!("transparent")),
    ]
    .into_iter()
    .collect(),
    request_digest: "req2".into(),
  };
  let oai_body = openai::build_request_payload(&oai_req);
  assert_eq!(oai_body["model"], json!("gpt-image-1"));
  assert_eq!(oai_body["background"], json!("transparent"));
  assert_eq!(oai_body["output_format"], json!("png"));
  let multipart = openai::build_edits_multipart_payload(&oai_req, "bound123");
  let mp_str = String::from_utf8_lossy(&multipart);
  assert!(mp_str.contains("name=\"model\"\r\n\r\ngpt-image-1"));
  assert!(mp_str.contains("name=\"image\"; filename=\"input_0.png\"\r\nContent-Type: image/png"));
  assert!(multipart.windows(png.len()).any(|w| w == png.as_slice()));
  let mut dalle_req = oai_req.clone();
  dalle_req.model = "dall-e-3".into();
  assert_eq!(
    openai::build_request_payload(&dalle_req)["response_format"],
    json!("b64_json")
  );
  let oai_resp = json!({ "created": 1730000000, "data": [{ "b64_json": b64 }] });
  let oai_parsed = openai::parse_response_payload(oai_resp.to_string().as_bytes()).unwrap();
  assert_eq!(oai_parsed.png_bytes, png);
}

#[test]
fn hourly_attempt_counter_counts_unknown_schema_attempts_by_filename_timestamp() {
  let tmp = TempDir::new().unwrap();
  let store = Store::open_at(tmp.path().to_path_buf()).unwrap();
  let ts = chrono::Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
  // Simulate an attempt written by a newer worktree binary with incompatible fields.
  fs::write(
    tmp.path().join("attempts").join(format!("{ts}-att-future123456.json")),
    r#"{"future_schema": 99}"#,
  )
  .unwrap();
  assert_eq!(store.recent_attempt_count(60).unwrap(), 1);
}

struct LeakySecretProvider;

impl ProviderNode for LeakySecretProvider {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "test.leaky_provider@1".into(),
      title: "Leaky Provider".into(),
      category: "Provider".into(),
      execution_class: ExecutionClass::Provider,
      inputs: vec![SocketSpec::required("prompt", ValueType::Text)],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn secret_name(&self) -> Option<&str> {
    Some("custom_secret")
  }

  fn freeze_request(&self, ctx: &ProviderContext<'_>) -> artflow::Result<FrozenProviderRequest> {
    let prompt_text = ctx.input("prompt")?.as_text()?.to_string();
    Ok(FrozenProviderRequest {
      provider: "custom".into(),
      endpoint: "https://example.invalid/gen".into(),
      model: "mock-1".into(),
      prompt_sha256: artflow::value::sha256_hex(prompt_text.as_bytes()),
      prompt_text,
      input_pngs: vec![],
      input_image_sha256s: vec![],
      params: ctx.params.clone(),
      request_digest: "fixed-digest-custom-secret-test".into(),
    })
  }

  fn dispatch(
    &self,
    _req: &FrozenProviderRequest,
    secret: Option<&str>,
  ) -> std::result::Result<ProviderResponse, ProviderDispatchError> {
    let s = secret.unwrap_or("missing");
    Err(ProviderDispatchError::Rejected {
      message: format!("Upstream failed with token {s}"),
      raw_response: None,
    })
  }
}

#[test]
fn named_secrets_gate_providers_independently_and_redact_archived_errors() {
  let tmp = TempDir::new().unwrap();
  let store = Store::open_at(tmp.path().join("store")).unwrap();
  fs::create_dir_all(tmp.path().join("p")).unwrap();
  fs::write(
    tmp.path().join("p/pipeline.yml"),
    r#"format: 1
id: p
nodes:
  txt:
    uses: text.value@1
    with: { text: "hello" }
  gen:
    uses: test.leaky_provider@1
    in: { prompt: txt.text }
    with: { model: mock-1 }
targets:
  out: gen.rgba
"#,
  )
  .unwrap();
  let manifest = tmp.path().join("artflow.yml");
  fs::write(
    &manifest,
    "format: 1\nproject_id: secret-test\npipelines:\n  p: p/pipeline.yml\n",
  )
  .unwrap();

  let mut reg = artflow::default_registry();
  reg.register_provider(LeakySecretProvider);
  let proj = load_project(&manifest, &reg).unwrap();

  // Armed only with `google` -> `custom_secret` provider must be blocked.
  let mut wrong_secrets = SecretStore::new();
  wrong_secrets.insert("google", "g-secret-xyz");
  assert!(
    run_node_from_ui_with_secrets(&proj, &reg, &store, "p", "gen", NodeRunMode::Single, None, &wrong_secrets)
      .is_err()
  );

  // Armed with `custom_secret` -> prepares and dispatches, and redacts secret from archived error.
  let mut right_secrets = SecretStore::new();
  right_secrets.insert("custom_secret", "super-secret-value-999");
  let (_, prep, _) =
    run_node_from_ui_with_secrets(&proj, &reg, &store, "p", "gen", NodeRunMode::Single, None, &right_secrets)
      .unwrap();
  let prep = prep.unwrap();
  let (_, _, att) = run_node_from_ui_with_secrets(
    &proj,
    &reg,
    &store,
    "p",
    "gen",
    NodeRunMode::Single,
    Some((&prep.prep_id, &prep.request_digest)),
    &right_secrets,
  )
  .unwrap();
  let err = att.unwrap().error.unwrap();
  assert!(!err.contains("super-secret-value-999"), "secret leaked: {err}");
  assert!(err.contains("[REDACTED]"), "expected redaction: {err}");
}

struct MultiFileLoader;

impl LoaderNode for MultiFileLoader {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "test.multi_loader@1".into(),
      title: "Multi File Loader".into(),
      category: "Input".into(),
      execution_class: ExecutionClass::Loader,
      inputs: vec![],
      outputs: vec![SocketSpec::required("text", ValueType::Text)],
    }
  }

  fn allow_multiple_files(&self) -> bool {
    true
  }

  fn load(&self, ctx: &LoaderContext<'_>) -> artflow::Result<(NodeOutput, String)> {
    let combined = ctx
      .files
      .iter()
      .map(|f| String::from_utf8_lossy(&f.bytes).trim().to_string())
      .collect::<Vec<_>>()
      .join("+");
    let digest = artflow::value::sha256_hex(combined.as_bytes());
    Ok((NodeOutput::single("text", Value::Text(combined)), digest))
  }
}

struct DemoPack;

impl NodePack for DemoPack {
  fn id(&self) -> &'static str {
    "demo-pack"
  }

  fn register(&self, registry: &mut NodeRegistry) {
    registry.register_loader(MultiFileLoader);
  }

  fn ui_bundle(&self) -> Option<NodeUiBundle> {
    Some(NodeUiBundle {
      id: "demo-pack".into(),
      entry_js: UiAsset::Embedded("export function register() {}"),
      styles_css: Some(UiAsset::Embedded(".demo-pack { color: inherit; }")),
    })
  }
}

#[test]
fn custom_node_pack_ui_bundles_multi_file_loader_and_sandboxed_asset_blobs() {
  let tmp = TempDir::new().unwrap();
  let store = Store::open_at(tmp.path().join("store")).unwrap();
  fs::create_dir_all(tmp.path().join("p")).unwrap();
  fs::create_dir_all(tmp.path().join("out_owned")).unwrap();
  fs::write(tmp.path().join("p/a.txt"), "alpha").unwrap();
  fs::write(tmp.path().join("p/b.txt"), "beta").unwrap();
  fs::write(tmp.path().join("p/mesh.glb"), b"glTF-binary-payload").unwrap();
  fs::write(
    tmp.path().join("p/pipeline.yml"),
    r#"format: 1
id: p
nodes:
  pair:
    uses: test.multi_loader@1
    with: { files: [a.txt, b.txt] }
  mesh:
    uses: core.load_bytes@1
    with: { file: mesh.glb, media_type: model/gltf-binary }
targets:
  pair: pair.text
  mesh: mesh.asset
"#,
  )
  .unwrap();
  let manifest = tmp.path().join("artflow.yml");
  fs::write(
    &manifest,
    r#"format: 1
project_id: pack-test
source_roots: [.]
owned_dirs: [out_owned]
pipelines:
  p: p/pipeline.yml
exports:
  out_owned/mesh.glb:
    target: p:mesh
    locked: false
"#,
  )
  .unwrap();

  let mut reg = artflow::default_registry();
  reg.register_pack(DemoPack);
  let reg = Arc::new(reg);
  let project = load_project(&manifest, &reg).unwrap();

  let (run_pair, vals) =
    build_target(&project, &reg, &store, "p:pair", &BuildOptions::default()).unwrap();
  assert_eq!(run_pair.status, "succeeded");
  assert_eq!(vals[&("pair".into(), "text".into())].as_text().unwrap(), "alpha+beta");

  // Non-PNG binary asset export & verify.
  export_target(&project, &reg, &store, "p:mesh", false).unwrap();
  verify_locked_offline(&project, &reg, &store).unwrap();
  let (run_mesh, _) =
    build_target(&project, &reg, &store, "p:mesh", &BuildOptions::default()).unwrap();
  let asset_sha = match &run_mesh.nodes["mesh"].outputs["asset"] {
    artflow::value::StoredValueMeta::Asset { blob_sha256, .. } => blob_sha256.clone(),
    other => panic!("expected asset meta, got {other:?}"),
  };

  let rt = tokio::runtime::Runtime::new().unwrap();
  rt.block_on(async move {
    let app = artflow::viewer::build_router(manifest, reg, store, tmp.path().join("web_dist"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
      let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://{addr}");
    let agent: ureq::Agent = ureq::Agent::config_builder()
      .http_status_as_error(false)
      .build()
      .into();

    // Node UI manifest and bundle endpoints.
    let ui_resp: serde_json::Value = agent
      .get(&format!("{base}/api/v1/nodes/ui"))
      .call()
      .unwrap()
      .into_body()
      .read_json()
      .unwrap();
    let bundle = &ui_resp["bundles"][0];
    assert_eq!(bundle["id"], json!("demo-pack"));
    let js_resp = agent
      .get(&format!("{base}{}", bundle["entry_url"].as_str().unwrap()))
      .call()
      .unwrap();
    assert_eq!(js_resp.status().as_u16(), 200);
    assert_eq!(js_resp.headers().get("x-content-type-options").unwrap(), "nosniff");
    assert!(js_resp.into_body().read_to_string().unwrap().contains("register"));
    let css_resp = agent
      .get(&format!("{base}{}", bundle["css_url"].as_str().unwrap()))
      .call()
      .unwrap();
    assert_eq!(css_resp.status().as_u16(), 200);

    // Sandboxed blob endpoint allows model/gltf-binary and clamps dangerous HTML/JS/SVG.
    let glb_resp = agent
      .get(&format!("{base}/api/v1/blobs/{asset_sha}?mime=model/gltf-binary"))
      .call()
      .unwrap();
    assert_eq!(glb_resp.status().as_u16(), 200);
    assert_eq!(glb_resp.headers().get("content-type").unwrap(), "model/gltf-binary");
    assert_eq!(glb_resp.headers().get("content-security-policy").unwrap(), "sandbox");
    assert_eq!(glb_resp.headers().get("x-content-type-options").unwrap(), "nosniff");

    for dangerous in ["text/html", "application/javascript", "image/svg+xml"] {
      let resp = agent
        .get(&format!("{base}/api/v1/blobs/{asset_sha}?mime={dangerous}"))
        .call()
        .unwrap();
      assert_eq!(resp.headers().get("content-type").unwrap(), "application/octet-stream");
      assert_eq!(resp.headers().get("content-security-policy").unwrap(), "sandbox");
    }

    server.abort();
  });
}

#[test]
fn viewer_serves_artifacts_and_restricts_runs_to_the_local_session() {
  let tmp = TempDir::new().unwrap();
  let data_tmp = TempDir::new().unwrap();
  let manifest = write_fixture_project(tmp.path());
  let reg = Arc::new(artflow::default_registry());
  let project = load_project(&manifest, &reg).unwrap();
  let store = Store::open_at(data_tmp.path().to_path_buf()).unwrap();

  let (run, _) =
    build_target(&project, &reg, &store, "emblem:preview", &BuildOptions::default()).unwrap();
  let png_sha = run.nodes["thumb"].preview_png_sha256.clone().unwrap();

  let rt = tokio::runtime::Runtime::new().unwrap();
  rt.block_on(async move {
    let dist_dir = tmp.path().join("web_dist");
    fs::create_dir_all(&dist_dir).unwrap();
    fs::write(dist_dir.join("index.html"), "<html>artflow-ui</html>").unwrap();

    let app = artflow::viewer::build_router(manifest, reg, store, dist_dir);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
      let _ = axum::serve(listener, app).await;
    });

    let base = format!("http://{addr}");
    let agent: ureq::Agent = ureq::Agent::config_builder()
      .http_status_as_error(false)
      .build()
      .into();

    let proj_resp = agent.get(&format!("{base}/api/v1/project")).call().unwrap();
    assert_eq!(proj_resp.status().as_u16(), 200);
    let proj_json: serde_json::Value = proj_resp.into_body().read_json().unwrap();
    assert_eq!(proj_json["project_id"], json!("test-fixture"));
    assert_eq!(proj_json["available_secrets"], json!([]));

    let runs_resp = agent.get(&format!("{base}/api/v1/runs")).call().unwrap();
    assert_eq!(runs_resp.status().as_u16(), 200);
    let runs_json: serde_json::Value = runs_resp.into_body().read_json().unwrap();
    assert_eq!(runs_json["runs"][0]["run_id"], json!(run.run_id));

    let blob_resp = agent
      .get(&format!("{base}/api/v1/blobs/{png_sha}/png"))
      .call()
      .unwrap();
    assert_eq!(blob_resp.status().as_u16(), 200);
    assert_eq!(blob_resp.headers().get("content-type").unwrap(), "image/png");

    let ref_resp = agent
      .get(&format!("{base}/api/v1/pipelines/emblem/nodes/ref1/source-png"))
      .call()
      .unwrap();
    assert_eq!(ref_resp.status().as_u16(), 200);
    assert_eq!(ref_resp.headers().get("content-type").unwrap(), "image/png");

    let post_resp = agent
      .post(&format!("{base}/api/v1/project"))
      .send_empty()
      .unwrap();
    assert_eq!(post_resp.status().as_u16(), 405);

    let evil_resp = agent
      .get(&format!("{base}/api/v1/project"))
      .header("Origin", "https://evil.example")
      .call()
      .unwrap();
    assert_eq!(evil_resp.status().as_u16(), 403);

    let html = agent
      .get(&base)
      .call()
      .unwrap()
      .into_body()
      .read_to_string()
      .unwrap();
    let token = html
      .split_once("name=\"artflow-session\" content=\"")
      .unwrap()
      .1
      .split('"')
      .next()
      .unwrap();
    let post = |origin: &str, session: &str, node: &str| {
      agent
        .post(&format!("{base}/api/v1/run"))
        .header("Origin", origin)
        .header("X-Artflow-Session", session)
        .send_json(json!({"pipeline_id":"emblem","node_id":node,"mode":"single"}))
        .unwrap()
    };
    assert_eq!(post(&base, "wrong", "thumb").status().as_u16(), 403);
    assert_eq!(post("http://localhost:42", token, "thumb").status().as_u16(), 403);
    assert_eq!(post(&base, token, "paint").status().as_u16(), 400);
    assert_eq!(post(&base, token, "thumb").status().as_u16(), 200);

    let git = |args: &[&str]| {
      let output = std::process::Command::new("git")
        .current_dir(tmp.path())
        .args(args)
        .output()
        .unwrap();
      assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
      );
      String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.invalid"]);
    git(&["config", "commit.gpgsign", "false"]);
    git(&["config", "core.autocrlf", "false"]);
    let path = tmp.path().join("emblem/pipeline.yml");
    let recipe = fs::read_to_string(&path).unwrap().replace(
      "  source:\n",
      "  color1:\n    uses: core.load_yaml@1\n    with: { file: palette.yml, key: primary }\n  color2:\n    uses: core.load_yaml@1\n    with: { file: palette.yml, key: secondary }\n  note:\n    uses: text.value@1\n    with:\n      text: |-\n        Line one\n        Line two\n  source:\n",
    );
    fs::write(&path, &recipe).unwrap();
    let palette = tmp.path().join("emblem/palette.yml");
    fs::write(
      &palette,
      "primary: \"#000000\" # my color\r\nsecondary: \"#111111\"\r\n",
    )
    .unwrap();
    git(&["add", "emblem"]);
    git(&["commit", "-qm", "Fixture"]);
    git(&["add", "artflow.yml"]);
    let url = |id: &str| format!("{base}/api/v1/pipelines/emblem/nodes/{id}/source");
    let read = |id: &str| {
      agent
        .get(&url(id))
        .call()
        .unwrap()
        .into_body()
        .read_json::<serde_json::Value>()
        .unwrap()
    };
    let save = |id: &str, rev: &serde_json::Value, value: serde_json::Value, session: &str| {
      agent
        .post(&url(id))
        .header("Origin", &base)
        .header("X-Artflow-Session", session)
        .send_json(json!({"revision":rev,"value":value}))
        .unwrap()
        .status()
        .as_u16()
    };
    let text = read("guide");
    assert_eq!(save("guide", &text["revision"], json!("New"), "bad"), 403);
    assert_eq!(save("guide", &text["revision"], json!("New"), token), 200);
    assert_eq!(save("guide", &text["revision"], json!("stale"), token), 409);
    assert_eq!(read("guide")["value"], "New");
    assert_eq!(
      git(&["diff", "--name-only", "HEAD~", "HEAD"]),
      "emblem/guide.txt"
    );

    // Per-node revisions: read both color1 & color2 BEFORE saving color1; color2 still saves cleanly!
    let c1 = read("color1");
    let c2 = read("color2");
    assert_eq!(save("color1", &c1["revision"], json!("#abcdef"), token), 200);
    assert_eq!(save("color2", &c2["revision"], json!("#223344"), token), 200);
    assert_eq!(
      fs::read_to_string(&palette).unwrap(),
      "primary: \"#abcdef\" # my color\r\nsecondary: \"#223344\"\r\n"
    );

    // Multi-line block scalar update keeps readable literal block syntax in YAML.
    let mut note = read("note");
    note["value"]["text"] = json!("Updated line 1\nUpdated line 2");
    assert_eq!(
      save("note", &note["revision"], note["value"].clone(), token),
      200
    );
    let updated_pipe = fs::read_to_string(&path).unwrap();
    assert!(updated_pipe.contains("text: |-\n        Updated line 1\n        Updated line 2"), "got:\n{updated_pipe}");

    let mut thumb = read("thumb");
    thumb["value"]["width"] = json!(7);
    assert_eq!(
      save("thumb", &thumb["revision"], thumb["value"].clone(), token),
      200
    );
    assert_eq!(git(&["diff", "--cached", "--name-only"]), "artflow.yml");
    assert_eq!(git(&["rev-list", "--count", "HEAD"]), "6");

    fs::write(&palette, "primary: blue\nsecondary: \"#223344\"\n").unwrap();
    let dirty = read("color1");
    assert_eq!(save("color1", &dirty["revision"], json!("red"), token), 409);
    server.abort();
  });
}

#[test]
fn non_pipelines_manifest_dir_resolves_canonical_git_root_and_code_paths() {
  let tmp = TempDir::new().unwrap();
  let git = |args: &[&str]| {
    let out = std::process::Command::new("git")
      .current_dir(tmp.path())
      .args(args)
      .output()
      .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
  };
  git(&["init", "-q"]);
  git(&["config", "user.name", "Test"]);
  git(&["config", "user.email", "test@example.invalid"]);
  git(&["config", "commit.gpgsign", "false"]);

  fs::create_dir_all(tmp.path().join("art/demo")).unwrap();
  fs::create_dir_all(tmp.path().join("custom_nodes/src")).unwrap();
  fs::write(tmp.path().join("custom_nodes/src/lib.rs"), "// v1\n").unwrap();
  fs::write(tmp.path().join("art/demo/msg.txt"), "hello").unwrap();
  fs::write(
    tmp.path().join("art/demo/pipeline.yml"),
    r#"format: 1
id: demo
nodes:
  m:
    uses: core.load_text@1
    with: { file: msg.txt }
targets:
  t: m.text
"#,
  )
  .unwrap();
  let manifest = tmp.path().join("art/artflow.yml");
  fs::write(
    &manifest,
    r#"format: 1
project_id: custom-layout
code_paths:
  - ../custom_nodes/src
source_roots:
  - ..
pipelines:
  demo: demo/pipeline.yml
"#,
  )
  .unwrap();
  git(&["add", "."]);
  git(&["commit", "-qm", "init"]);

  let reg = artflow::default_registry();
  let proj = load_project(&manifest, &reg).unwrap();
  assert_eq!(proj.repo_root, fs::canonicalize(tmp.path()).unwrap());
  assert_eq!(proj.pipelines["demo"].nodes["m"].display_file.as_deref(), Some("art/demo/msg.txt"));
  assert_eq!(proj.code_paths, vec!["custom_nodes/src".to_string()]);
  assert!(!collect_git_provenance(&proj).node_code_changed);

  // Editing custom_nodes/src triggers node_code_changed and fails `verify --locked`.
  fs::write(tmp.path().join("custom_nodes/src/lib.rs"), "// v2\n").unwrap();
  assert!(collect_git_provenance(&proj).node_code_changed);
  let store = Store::open_at(tmp.path().join("store")).unwrap();
  assert!(verify_locked_offline_checked(&proj, &reg, &store, true).is_err());
}

#[test]
fn viewer_forces_only_requested_work_and_binds_confirmation_to_frozen_inputs() {
  use NodeRunMode::*;
  let tmp = TempDir::new().unwrap();
  let manifest = write_fixture_project(tmp.path());
  let reg = artflow::default_registry();
  let project = load_project(&manifest, &reg).unwrap();
  let store = Store::open_at(tmp.path().join("store")).unwrap();
  let fake = FakeProvider::new(vec![FakeBehavior::Success(make_solid_png(
    8,
    8,
    [1, 2, 3, 255],
  ))]);
  let run = |node, mode, confirmation| {
    run_node_from_ui(
      &project,
      &reg,
      &store,
      "emblem",
      node,
      mode,
      confirmation,
      Some(&fake),
    )
  };
  run("source", Single, None).unwrap();
  let local = run("thumb", Single, None).unwrap().0;
  assert_eq!(local.nodes["source"].status, NodeStatus::Cached);
  assert_eq!(local.nodes["thumb"].status, NodeStatus::Succeeded);
  let full = run("thumb", WithDependencies, None).unwrap().0;
  assert_eq!(full.nodes["source"].status, NodeStatus::Succeeded);
  let prep = run("paint", Single, None).unwrap().1.unwrap();
  let confirm = Some((prep.prep_id.as_str(), prep.request_digest.as_str()));
  assert!(run("thumb", Single, confirm).is_err());
  let guide = tmp.path().join("emblem/guide.txt");
  let original = fs::read(&guide).unwrap();
  fs::write(&guide, "Changed").unwrap();
  let refreshed = run("paint", Single, None).unwrap().0;
  assert_eq!(refreshed.nodes["guide"].status, NodeStatus::Succeeded);
  assert_eq!(refreshed.nodes["prompt"].status, NodeStatus::Succeeded);
  assert_eq!(refreshed.nodes["finish"].status, NodeStatus::Cached);
  assert_eq!(refreshed.nodes["source"].status, NodeStatus::Cached);
  assert_eq!(refreshed.nodes["paint"].status, NodeStatus::Prepared);
  assert!(run("paint", Single, confirm).is_err());
  assert_eq!(fake.call_count(), 0);
  fs::write(&guide, original).unwrap();
  let (result, _, attempt) = run("paint", Single, confirm).unwrap();
  assert_eq!(result.status, "succeeded");
  let attempt = attempt.unwrap();
  assert_eq!(attempt.preparation_run_id.as_ref(), Some(&prep.run_id));
  assert_eq!(attempt.run_id, result.run_id);
  assert!(run("paint", Single, confirm).is_err());
  assert_eq!(fake.call_count(), 1);
}

#[test]
fn viewer_notifies_on_external_saves_and_tracks_new_sources() {
  use std::io::{BufRead, BufReader, Write};
  use std::net::TcpStream;
  use std::time::Duration;
  let tmp = TempDir::new().unwrap();
  let manifest = write_fixture_project(tmp.path());
  let dir = tmp.path().join("emblem");
  let store = Store::open_at(tmp.path().join("store")).unwrap();
  let app = artflow::viewer::build_router(
    manifest,
    Arc::new(artflow::default_registry()),
    store.clone(),
    tmp.path().into(),
  );
  let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
  let addr = listener.local_addr().unwrap();
  listener.set_nonblocking(true).unwrap();
  let rt = tokio::runtime::Runtime::new().unwrap();
  rt.spawn(async move {
    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
    axum::serve(listener, app).await.unwrap();
  });
  let mut stream = TcpStream::connect(addr).unwrap();
  stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
  write!(stream, "GET /api/v1/events HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
  let mut lines = BufReader::new(stream).lines();
  let mut wait = |name: &str| {
    let expected = format!("event: {name}");
    assert!(lines.by_ref().any(|line| line.unwrap() == expected), "missing {name}");
  };
  wait("hello");
  fs::write(dir.join("guide.txt"), "new").unwrap();
  wait("project-changed");
  fs::create_dir(dir.join("other")).unwrap();
  let new_source = dir.join("other/new.txt");
  fs::write(&new_source, "replacement").unwrap();
  let recipe = dir.join("pipeline.yml");
  let yaml = fs::read_to_string(&recipe)
    .unwrap()
    .replace("guide.txt", "other/new.txt");
  fs::write(&recipe, yaml).unwrap();
  wait("project-changed");
  for text in ["first", "second"] {
    let mut temp = tempfile::NamedTempFile::new_in(new_source.parent().unwrap()).unwrap();
    write!(temp, "{text}").unwrap();
    temp.persist(&new_source).unwrap();
    wait("project-changed");
  }
  store
    .append_event("run_finished", "emblem", None, None, json!({}))
    .unwrap();
  wait("artflow");
}

#[test]
fn static_routes_reject_windows_drive_paths_and_unknown_params_or_export_escapes_fail() {
  let tmp = TempDir::new().unwrap();
  let manifest = write_fixture_project(tmp.path());
  let reg = artflow::default_registry();
  let store = Store::open_at(tmp.path().join("store")).unwrap();
  let dist = tmp.path().join("web_dist");
  fs::create_dir_all(&dist).unwrap();
  fs::write(dist.join("index.html"), "<html><head></head><body>ok</body></html>").unwrap();
  fs::write(dist.join("data.bin"), b"raw-bytes").unwrap();

  let app = artflow::viewer::build_router(manifest.clone(), Arc::new(artflow::default_registry()), store.clone(), dist);
  let rt = tokio::runtime::Runtime::new().unwrap();
  rt.block_on(async move {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let agent = ureq::Agent::config_builder()
      .http_status_as_error(false)
      .build()
      .new_agent();

    for bad_path in ["/C:/Windows/win.ini", "/C:foo", "/../secret.key"] {
      let resp = agent.get(&format!("http://{addr}{bad_path}")).call().unwrap();
      assert_eq!(resp.status().as_u16(), 400, "path {bad_path} must be rejected");
    }
    let bin = agent.get(&format!("http://{addr}/data.bin")).call().unwrap();
    assert_eq!(bin.status().as_u16(), 200);
    assert_eq!(
      bin.headers().get("content-type").and_then(|v| v.to_str().ok()),
      Some("application/octet-stream")
    );
    assert_eq!(
      bin.headers().get("x-content-type-options").and_then(|v| v.to_str().ok()),
      Some("nosniff")
    );
    server.abort();
  });

  // Pure plan_target must not write blobs into an empty store.
  let proj = load_project(&manifest, &reg).unwrap();
  let dry_store = Store::open_at(tmp.path().join("dry_store")).unwrap();
  let _ = plan_target(&proj, &reg, &dry_store, "emblem:preview").unwrap();
  let blobs_dir = tmp.path().join("dry_store/blobs/sha256");
  assert_eq!(fs::read_dir(&blobs_dir).unwrap().count(), 0);

  // Prune must preserve blobs referenced by retained run records.
  let (run, _) = build_target(&proj, &reg, &store, "emblem:preview", &BuildOptions::default()).unwrap();
  let thumb_sha = run.nodes["thumb"].preview_png_sha256.clone().unwrap();
  store.prune_local_cache(&std::collections::BTreeSet::new()).unwrap();
  assert!(store.get_blob(&thumb_sha).is_ok());

  // Unknown node param must fail at load time (catches misspelled validation keys).
  let bad_pipe = tmp.path().join("emblem/bad_param.yml");
  fs::write(
    &bad_pipe,
    r#"format: 1
id: bad
nodes:
  src:
    uses: core.load_png@1
    with: { file: crest.png }
  val:
    uses: image.validate@1
    in: { image: src.rgba }
    with: { min_coverage: 0.1 }
targets:
  t: val.rgba
"#,
  )
  .unwrap();
  let err = artflow::graph::load_and_validate_pipeline(
    &bad_pipe,
    &proj.repo_root,
    &proj.source_roots,
    &reg,
  )
  .unwrap_err();
  assert!(err.to_string().contains("Unknown parameter `min_coverage`"), "{err}");

  // Export destination escaping owned_dirs must fail at project load time.
  let bad_manifest = tmp.path().join("artflow_bad_export.yml");
  fs::write(
    &bad_manifest,
    r#"format: 1
project_id: bad-exp
source_roots: [.]
owned_dirs: [assets/out]
pipelines:
  emblem: emblem/pipeline.yml
exports:
  ../escaped.png:
    target: emblem:thumb
"#,
  )
  .unwrap();
  assert!(load_project(&bad_manifest, &reg).is_err());
}

#[test]
fn wiremock_exercises_google_and_openai_http_transport_large_bodies_and_errors() {
  use artflow::provider::google::GoogleImageNode;
  use artflow::provider::openai::OpenAiImageNode;
  use artflow::provider::{ProviderContext, ProviderDispatchError, ProviderNode};
  use base64::Engine as _;
  use wiremock::matchers::{header, method, path};
  use wiremock::{Mock, MockServer, Request, ResponseTemplate};

  let rt = tokio::runtime::Runtime::new().unwrap();
  rt.block_on(async {
    let server = MockServer::start().await;

    // Build an incompressible valid PNG whose base64 JSON payload exceeds ureq's default 10 MB cap.
    let mut big_rgba = vec![0u8; 1600 * 1600 * 4];
    let mut rng: u32 = 0x1234_5678;
    for chunk in big_rgba.chunks_exact_mut(4) {
      rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
      chunk[0] = (rng >> 24) as u8;
      chunk[1] = (rng >> 16) as u8;
      chunk[2] = (rng >> 8) as u8;
      chunk[3] = 255;
    }
    let big_png =
      ImageData::new(1600, 1600, ColorSpace::Srgb, AlphaMode::Straight, big_rgba)
        .unwrap()
        .encode_png()
        .unwrap();
    let big_b64 = base64::engine::general_purpose::STANDARD.encode(&big_png);
    assert!(
      big_b64.len() > 10 * 1024 * 1024,
      "expected >10 MB base64 response payload, got {} bytes",
      big_b64.len()
    );

    let small_png = ImageData::new(
      4,
      4,
      ColorSpace::Srgb,
      AlphaMode::Straight,
      vec![40, 180, 220, 255].repeat(16),
    )
    .unwrap();
    let small_png_bytes = small_png.encode_png().unwrap();
    let small_b64 = base64::engine::general_purpose::STANDARD.encode(&small_png_bytes);

    // 1. Google >10 MB valid PNG response + x-goog-api-key header + JSON body assertion.
    Mock::given(method("POST"))
      .and(path("/v1beta/models/mock-big:generateContent"))
      .and(header("x-goog-api-key", "goog-wire-secret"))
      .and(|req: &Request| {
        let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
        body["contents"][0]["parts"][0]["text"] == "paint a crystal"
          && body["contents"][0]["parts"][1]["inlineData"]["mimeType"] == "image/png"
      })
      .respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "modelVersion": "mock-big-v1",
        "responseId": "goog-big-1",
        "candidates": [{
          "content": { "parts": [{ "inlineData": { "mimeType": "image/png", "data": big_b64 } }] }
        }]
      })))
      .expect(1)
      .mount(&server)
      .await;

    // 2. Google 429 error echoing secret -> must redact.
    Mock::given(method("POST"))
      .and(path("/v1beta/models/mock-429:generateContent"))
      .respond_with(ResponseTemplate::new(429).set_body_json(json!({
        "error": { "message": "Quota exceeded for goog-wire-secret" }
      })))
      .expect(1)
      .mount(&server)
      .await;

    // 3. Google dropped connection -> UnknownOutcome, never retried.
    Mock::given(method("POST"))
      .and(path("/v1beta/models/mock-drop:generateContent"))
      .respond_with_err(|_: &Request| {
        std::io::Error::new(std::io::ErrorKind::ConnectionReset, "connection reset")
      })
      .expect(1)
      .mount(&server)
      .await;

    // 4. OpenAI /v1/images/generations JSON request.
    Mock::given(method("POST"))
      .and(path("/v1/images/generations"))
      .and(header("authorization", "Bearer oai-wire-secret"))
      .and(|req: &Request| {
        let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
        body["model"] == "mock-oai" && body["prompt"] == "minimal badge"
      })
      .respond_with(
        ResponseTemplate::new(200)
          .insert_header("x-request-id", "req-oai-gen-1")
          .set_body_json(json!({
            "created": 1700000001,
            "data": [{ "b64_json": small_b64 }]
          })),
      )
      .expect(1)
      .mount(&server)
      .await;

    // 5. OpenAI /v1/images/edits binary multipart upload (closure matcher for non-UTF-8 PNG bytes).
    Mock::given(method("POST"))
      .and(path("/v1/images/edits"))
      .and(header("authorization", "Bearer oai-wire-secret"))
      .and(|req: &Request| {
        let is_multipart = req
          .headers
          .get("content-type")
          .and_then(|v| v.to_str().ok())
          .is_some_and(|ct| ct.starts_with("multipart/form-data; boundary="));
        let has_filename = req
          .body
          .windows(b"filename=\"input_0.png\"".len())
          .any(|w| w == b"filename=\"input_0.png\"");
        let has_png_magic = req
          .body
          .windows(8)
          .any(|w| w == b"\x89PNG\r\n\x1a\n");
        is_multipart && has_filename && has_png_magic
      })
      .respond_with(
        ResponseTemplate::new(200)
          .insert_header("x-request-id", "req-oai-edit-1")
          .set_body_json(json!({
            "created": 1700000002,
            "data": [{ "b64_json": small_b64 }]
          })),
      )
      .expect(1)
      .mount(&server)
      .await;

    let base_uri = server.uri();
    let small_png_clone = small_png.clone();

    // Run sync ureq dispatch inside spawn_blocking so wiremock's tokio server responds freely.
    tokio::task::spawn_blocking(move || {
      let make_node = |uses: &str, model: &str| artflow::graph::ResolvedNode {
        id: "paint".into(),
        title: "Paint".into(),
        group: None,
        hidden: false,
        preview_only: false,
        ui: None,
        uses: uses.into(),
        category: "Provider".into(),
        execution_class: artflow::graph::ExecutionClass::Provider,
        secret_name: None,
        live_preview: false,
        inputs: vec![],
        outputs: vec![],
        bindings: std::collections::BTreeMap::new(),
        params: std::collections::BTreeMap::from([("model".into(), json!(model))]),
        resolved_file: None,
        resolved_files: vec![],
        display_file: None,
        display_files: vec![],
      };

      let google = GoogleImageNode::with_transport_base(&base_uri);
      let g_inputs = std::collections::BTreeMap::from([
        ("prompt".into(), artflow::Value::Text("paint a crystal".into())),
        ("images".into(), artflow::Value::List(vec![artflow::Value::Image(small_png_clone.clone())])),
      ]);

      // Google >10 MB success (canonical endpoint stays production host!).
      let node_big = make_node("google.generate_image@1", "mock-big");
      let frozen_big = google
        .freeze_request(&ProviderContext {
          node: &node_big,
          inputs: &g_inputs,
          params: &node_big.params,
        })
        .unwrap();
      assert!(frozen_big.endpoint.starts_with("https://generativelanguage.googleapis.com/"));
      let resp = google.dispatch(&frozen_big, Some("goog-wire-secret")).unwrap();
      assert_eq!(resp.provider_request_id.as_deref(), Some("goog-big-1"));
      let decoded = ImageData::decode_png(&resp.png_bytes).unwrap();
      assert_eq!((decoded.width, decoded.height), (1600, 1600));

      // Google 429 redaction.
      let node_429 = make_node("google.generate_image@1", "mock-429");
      let frozen_429 = google
        .freeze_request(&ProviderContext {
          node: &node_429,
          inputs: &g_inputs,
          params: &node_429.params,
        })
        .unwrap();
      match google.dispatch(&frozen_429, Some("goog-wire-secret")) {
        Err(ProviderDispatchError::Rejected { message, .. }) => {
          assert!(!message.contains("goog-wire-secret"), "secret leaked: {message}");
          assert!(message.contains("[REDACTED]"), "expected redacted token: {message}");
        }
        other => panic!("expected Rejected, got {other:?}"),
      }

      // Google dropped connection -> UnknownOutcome.
      let node_drop = make_node("google.generate_image@1", "mock-drop");
      let frozen_drop = google
        .freeze_request(&ProviderContext {
          node: &node_drop,
          inputs: &g_inputs,
          params: &node_drop.params,
        })
        .unwrap();
      match google.dispatch(&frozen_drop, Some("goog-wire-secret")) {
        Err(ProviderDispatchError::UnknownOutcome { .. }) => {}
        other => panic!("expected UnknownOutcome, got {other:?}"),
      }

      // OpenAI generations JSON.
      let openai = OpenAiImageNode::with_transport_base(&base_uri);
      let node_oai = make_node("openai.generate_image@1", "mock-oai");
      let oai_gen_inputs = std::collections::BTreeMap::from([(
        "prompt".into(),
        artflow::Value::Text("minimal badge".into()),
      )]);
      let frozen_gen = openai
        .freeze_request(&ProviderContext {
          node: &node_oai,
          inputs: &oai_gen_inputs,
          params: &node_oai.params,
        })
        .unwrap();
      assert_eq!(frozen_gen.endpoint, "https://api.openai.com/v1/images/generations");
      let resp_gen = openai.dispatch(&frozen_gen, Some("oai-wire-secret")).unwrap();
      assert_eq!(resp_gen.provider_request_id.as_deref(), Some("req-oai-gen-1"));
      assert_eq!(ImageData::decode_png(&resp_gen.png_bytes).unwrap().width, 4);

      // OpenAI edits multipart with binary PNG.
      let oai_edit_inputs = std::collections::BTreeMap::from([
        ("prompt".into(), artflow::Value::Text("recolor badge".into())),
        ("images".into(), artflow::Value::List(vec![artflow::Value::Image(small_png_clone)])),
      ]);
      let frozen_edit = openai
        .freeze_request(&ProviderContext {
          node: &node_oai,
          inputs: &oai_edit_inputs,
          params: &node_oai.params,
        })
        .unwrap();
      assert_eq!(frozen_edit.endpoint, "https://api.openai.com/v1/images/edits");
      let resp_edit = openai.dispatch(&frozen_edit, Some("oai-wire-secret")).unwrap();
      assert_eq!(resp_edit.provider_request_id.as_deref(), Some("req-oai-edit-1"));
    })
    .await
    .unwrap();
  });
}

#[test]
fn paid_usage_cost_estimation_preflight_caps_and_post_call_preservation() {
  use artflow::engine::generate_paid_target_with_secrets;
  use artflow::provider::google::GoogleImageNode;
  use artflow::provider::openai::OpenAiImageNode;
  use artflow::provider::summarize_spend;
  use base64::Engine as _;
  use wiremock::matchers::{method, path};
  use wiremock::{Mock, MockServer, ResponseTemplate};

  let rt = tokio::runtime::Runtime::new().unwrap();
  rt.block_on(async {
    let server = MockServer::start().await;
    let png_bytes = make_solid_png(8, 8, [64, 180, 255, 255]);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

    // Google returns extra thinking tokens pushing actual cost (~$0.160) above a $0.14 pre-flight cap.
    Mock::given(method("POST"))
      .and(path("/v1beta/models/gemini-3-pro-image-preview:generateContent"))
      .respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "modelVersion": "gemini-3-pro-image-preview-001",
        "responseId": "goog-cost-1",
        "usageMetadata": {
          "promptTokenCount": 610,
          "candidatesTokenCount": 1120,
          "thoughtsTokenCount": 2000,
          "totalTokenCount": 3730,
          "promptTokensDetails": [
            { "modality": "TEXT", "tokenCount": 50 },
            { "modality": "IMAGE", "tokenCount": 560 }
          ],
          "candidatesTokensDetails": [
            { "modality": "IMAGE", "tokenCount": 1120 }
          ]
        },
        "candidates": [{
          "content": { "parts": [{ "inlineData": { "mimeType": "image/png", "data": b64 } }] }
        }]
      })))
      .expect(1)
      .mount(&server)
      .await;

    Mock::given(method("POST"))
      .and(path("/v1/images/generations"))
      .respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "created": 1700000100,
        "data": [{ "b64_json": b64 }],
        "usage": {
          "input_tokens": 40,
          "input_tokens_details": { "text_tokens": 40, "image_tokens": 0 },
          "output_tokens": 1056,
          "output_tokens_details": { "text_tokens": 0, "image_tokens": 1056 },
          "total_tokens": 1096
        }
      })))
      .expect(1)
      .mount(&server)
      .await;

    let base_uri = server.uri();
    tokio::task::spawn_blocking(move || {
      let tmp = TempDir::new().unwrap();
      let repo = tmp.path();
      fs::create_dir_all(repo.join("p")).unwrap();
      fs::write(repo.join("p/ref.png"), &png_bytes).unwrap();
      fs::write(
        repo.join("p/pipeline.yml"),
        r#"format: 1
id: p
nodes:
  prompt:
    uses: text.value@1
    with: { text: "crisp emblem" }
  ref_img:
    uses: core.load_png@1
    with: { file: ref.png }
  g_paint:
    uses: google.generate_image@1
    in: { prompt: prompt.text, images: [ref_img.rgba] }
    with: { model: gemini-3-pro-image-preview }
  o_paint:
    uses: openai.generate_image@1
    in: { prompt: prompt.text }
    with: { model: gpt-image-2.6-sunburst }
targets:
  g_paint: g_paint.rgba
  o_paint: o_paint.rgba
"#,
      )
      .unwrap();
      fs::write(
        repo.join("artflow.yml"),
        "format: 1\nproject_id: cost-test\nsource_roots: [p]\npipelines:\n  p: p/pipeline.yml\n",
      )
      .unwrap();

      let mut reg = artflow::default_registry();
      reg.register_provider(GoogleImageNode::with_transport_base(&base_uri));
      reg.register_provider(OpenAiImageNode::with_transport_base(&base_uri));
      let project = load_project(&repo.join("artflow.yml"), &reg).unwrap();
      let store = Store::open_at(repo.join("store")).unwrap();
      let mut secrets = SecretStore::new();
      secrets.insert("google", "goog-key");
      secrets.insert("openai", "oai-key");

      // 1. Prepare Google paid node and verify pre-flight cost estimate.
      let (prep_g, _) = prepare_paid_target(&project, &reg, &store, "p:g_paint").unwrap();
      let pre_g = prep_g.estimated_cost.as_ref().expect("preflight estimate");
      assert!((pre_g.estimated_usd - 0.1355).abs() < 0.01, "got: {}", pre_g.estimated_usd);

      // 2. Pre-flight --max-cost-usd 0.05 blocks BEFORE dispatch and keeps prep open.
      let blocked = generate_paid_target_with_secrets(
        &project,
        &reg,
        &store,
        "p:g_paint",
        &GenerateOptions {
          allow_paid_generation: true,
          prep_id: prep_g.prep_id.clone(),
          expected_request_digest: prep_g.request_digest.clone(),
          max_requests: 1,
          hourly_limit: 30,
          max_cost_usd: Some(0.05),
          hourly_usd_limit: None,
        },
        &secrets,
        false,
      );
      assert!(blocked.is_err());
      assert_eq!(store.list_attempts(None).unwrap().len(), 0);
      assert_eq!(store.list_open_preps(None).unwrap().len(), 1);

      // 3. Post-call preservation: pre-flight ~$0.136 <= $0.14 passes; actual cost ~$0.1596 > $0.14
      //    MUST still succeed and archive the generated PNG without discarding it.
      let att_g = generate_paid_target_with_secrets(
        &project,
        &reg,
        &store,
        "p:g_paint",
        &GenerateOptions {
          allow_paid_generation: true,
          prep_id: prep_g.prep_id.clone(),
          expected_request_digest: prep_g.request_digest.clone(),
          max_requests: 1,
          hourly_limit: 30,
          max_cost_usd: Some(0.14),
          hourly_usd_limit: None,
        },
        &secrets,
        false,
      )
      .unwrap();
      assert_eq!(att_g.outcome, AttemptOutcome::Succeeded);
      assert!(att_g.output_png_sha256.is_some());
      let usage_g = att_g.usage.as_ref().expect("google usage");
      assert_eq!(usage_g.input_text_tokens, Some(50));
      assert_eq!(usage_g.input_image_tokens, Some(560));
      assert_eq!(usage_g.thoughts_tokens, Some(2_000));
      assert_eq!(usage_g.output_image_tokens, Some(1_120));
      let cost_g = att_g.cost_estimate.as_ref().expect("google cost");
      // 50/1e6*2 + 560/1e6*2 + 2000/1e6*12 + 1120/1e6*120 = 0.0001 + 0.00112 + 0.024 + 0.1344 = 0.15962
      assert!((cost_g.estimated_usd - 0.15962).abs() < 1e-5, "got: {}", cost_g.estimated_usd);

      // 4. Rolling hourly_usd_limit blocks the NEXT call pre-flight while keeping att_g persisted.
      let (prep_o, _) = prepare_paid_target(&project, &reg, &store, "p:o_paint").unwrap();
      let capped_hourly = generate_paid_target_with_secrets(
        &project,
        &reg,
        &store,
        "p:o_paint",
        &GenerateOptions {
          allow_paid_generation: true,
          prep_id: prep_o.prep_id.clone(),
          expected_request_digest: prep_o.request_digest.clone(),
          max_requests: 1,
          hourly_limit: 30,
          max_cost_usd: None,
          hourly_usd_limit: Some(0.15),
        },
        &secrets,
        false,
      );
      assert!(capped_hourly.is_err());
      assert_eq!(store.list_attempts(None).unwrap().len(), 1);

      // 5. OpenAI succeeds with higher cap and persists modality token cost.
      let att_o = generate_paid_target_with_secrets(
        &project,
        &reg,
        &store,
        "p:o_paint",
        &GenerateOptions {
          allow_paid_generation: true,
          prep_id: prep_o.prep_id.clone(),
          expected_request_digest: prep_o.request_digest.clone(),
          max_requests: 1,
          hourly_limit: 30,
          max_cost_usd: Some(0.10),
          hourly_usd_limit: Some(1.00),
        },
        &secrets,
        false,
      )
      .unwrap();
      assert_eq!(att_o.outcome, AttemptOutcome::Succeeded);
      let cost_o = att_o.cost_estimate.as_ref().expect("openai cost");
      // 40/1e6*5 + 1056/1e6*30 = 0.0002 + 0.03168 = 0.03188
      assert!((cost_o.estimated_usd - 0.03188).abs() < 1e-5, "got: {}", cost_o.estimated_usd);

      // 6. Lazy backfill: strip usage/cost_estimate from att_g on disk and confirm enrichment restores it.
      let mut legacy = att_g.clone();
      legacy.usage = None;
      legacy.cost_estimate = None;
      store.save_attempt(&legacy).unwrap();
      let restored = store.find_attempt(&att_g.attempt_id).unwrap().unwrap();
      assert_eq!(restored.usage, att_g.usage);
      assert!((restored.cost_estimate.unwrap().estimated_usd - 0.15962).abs() < 1e-5);

      let summary = summarize_spend(&store.list_attempts_enriched(None).unwrap());
      assert_eq!(summary.total_calls, 2);
      assert!((summary.total_usd - (0.15962 + 0.03188)).abs() < 1e-4);
    })
    .await
    .unwrap();
  });
}

#[test]
fn cli_generate_accepts_secret_flag_without_tty_and_reports_preflight_cost_json() {
  use std::process::{Command, Stdio};

  let tmp = TempDir::new().unwrap();
  let repo = tmp.path();
  fs::create_dir_all(repo.join("p")).unwrap();
  fs::write(repo.join("p/ref.png"), make_solid_png(4, 4, [255, 0, 0, 255])).unwrap();
  fs::write(
    repo.join("p/pipeline.yml"),
    r#"format: 1
id: p
nodes:
  prompt:
    uses: text.value@1
    with: { text: "badge" }
  ref_img:
    uses: core.load_png@1
    with: { file: ref.png }
  paint:
    uses: google.generate_image@1
    in: { prompt: prompt.text, images: [ref_img.rgba] }
    with: { model: gemini-3-pro-image-preview }
targets:
  paint: paint.rgba
"#,
  )
  .unwrap();
  fs::write(
    repo.join("artflow.yml"),
    "format: 1\nproject_id: cli-cost-test\nsource_roots: [p]\npipelines:\n  p: p/pipeline.yml\n",
  )
  .unwrap();
  let key_file = repo.join("google.key");
  fs::write(&key_file, "fake-key-for-preflight-test").unwrap();

  let data_dir = repo.join("data");
  let bin = env!("CARGO_BIN_EXE_artflow");
  let manifest = repo.join("artflow.yml");

  let prep_out = Command::new(bin)
    .env("ARTFLOW_DATA_DIR", &data_dir)
    .args(["--manifest", manifest.to_str().unwrap(), "prepare", "p:paint", "--json"])
    .stdin(Stdio::null())
    .output()
    .unwrap();
  assert!(
    prep_out.status.success(),
    "prepare failed: {}",
    String::from_utf8_lossy(&prep_out.stderr)
  );
  let prep_json: serde_json::Value = serde_json::from_slice(&prep_out.stdout).unwrap();
  let est_usd = prep_json["estimated_cost_usd"].as_f64().expect("estimated_cost_usd");
  assert!(est_usd > 0.10 && est_usd < 0.20, "unexpected est: {est_usd}");
  let prep_id = prep_json["prep"]["prep_id"].as_str().unwrap();
  let digest = prep_json["prep"]["request_digest"].as_str().unwrap();

  // Run `artflow generate` in a non-TTY shell with `--secret` and tight `--max-cost-usd`:
  // must reach the pre-flight cost cap (NOT fail with any TTY/interactive-terminal block).
  let gen_out = Command::new(bin)
    .env("ARTFLOW_DATA_DIR", &data_dir)
    .args([
      "--manifest",
      manifest.to_str().unwrap(),
      "generate",
      "p:paint",
      "--allow-paid-generation",
      "--prep",
      prep_id,
      "--request",
      digest,
      "--secret",
      &format!("google={}", key_file.display()),
      "--max-cost-usd",
      "0.01",
      "--json",
    ])
    .stdin(Stdio::null())
    .output()
    .unwrap();
  assert!(!gen_out.status.success());
  let stderr = String::from_utf8_lossy(&gen_out.stderr);
  assert!(stderr.contains("Pre-flight estimated cost"), "got stderr: {stderr}");
  assert!(!stderr.contains("interactive terminal"), "should not require TTY: {stderr}");
}
