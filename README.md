# Artflow

Declarative, Git-backed art pipeline engine in Rust with a live Lit/TypeScript node canvas.

Recipes, prompts, palettes, and parameters live in Git. Deterministic local nodes execute offline into a content-addressed cache; paid image-generation providers require explicit credentials, opt-in flags, and lockfile pinning, report estimated USD costs in console/JSON/UI, and keep every published asset reproducible offline.

See [DESIGN.md](DESIGN.md) for the full architecture and anti-shortcut invariants.

## AI skill

This repository ships an introductory agent skill at [.agents/skills/artflow/SKILL.md](.agents/skills/artflow/SKILL.md) covering the side-by-side AI + live UI workflow and guided pipeline setup (auto-discovered by T3 Code, Antigravity, Codex, and compatible tools).

## Quick start

```bash
# Run unit and integration tests
cargo test --all-targets

# Build and test the web viewer
npm --prefix web ci
npm --prefix web test
npm --prefix web run build
npx --prefix web playwright install --only-shell chromium
npm --prefix web run test:ui       # isolated component + full-stack browser tests & visual sheets
npm --prefix web run harness       # interactive component gallery in a browser

# Check and build the self-contained offline example pipeline
cargo run --bin artflow -- --manifest examples/emblem/artflow.yml check
cargo run --bin artflow -- --manifest examples/emblem/artflow.yml build emblem:sheet

# Launch the interactive loopback viewer
cargo run --bin artflow -- --manifest examples/emblem/artflow.yml view
```

## CLI reference

Pass `--manifest <path/to/artflow.yml>` (or run inside a directory with an ancestor `artflow.yml`):

- `artflow check [pipeline]` — validate YAML syntax, socket types, cycles, path safety, and Git LFS pointers.
- `artflow plan <target> [--json]` — dry-run DAG plan with cache status and invalidation reasons.
- `artflow build <target> [--json]` — run local nodes, log the run, materialize outputs to `.artflow/out/`.
- `artflow diff <run-a> <run-b> [--sheet]` — compare two runs and optionally render a visual diff sheet.
- `artflow history [pipeline]` / `artflow inspect <id>` — inspect recorded runs and paid attempts.
- `artflow view [--port <n>] [--secret NAME=PATH ...] [--web-dist <dir>]` — serve the loopback node canvas.
- `artflow prepare <target> [--json]` — build local dependencies offline, freeze a paid provider request receipt, and report its pre-flight cost estimate.
- `artflow generate <target> --allow-paid-generation --prep <id> --request <digest> --max-requests 1 [--max-cost-usd <usd>] [--secret NAME=PATH] [--json]` — execute one prepared paid generation and report modality token usage + estimated USD cost.
- `artflow pin <target> --attempt <id>` — pin an archived paid output into `artflow.lock` + `originals/`.
- `artflow export <target> --locked` / `artflow verify --locked --offline` — publish and verify owned outputs.

### Named secrets & spend guardrails

Providers declare their required secret name (for example `google` or `openai`). Supply secrets via repeatable `--secret NAME=PATH` flags (on both `artflow view` and `artflow generate`) or `ARTFLOW_SECRET_<NAME>` environment variables (`--gemini-key-file`, `ARTFLOW_HUMAN_<NAME>_KEY`, and `ARTFLOW_HUMAN_GEMINI_API_KEY` remain accepted as backwards-compatible aliases). Ambient `OPENAI_API_KEY` / `GEMINI_API_KEY` env vars are never read implicitly. Secrets are never persisted and are automatically redacted from archived provider errors.

Per-model standard-tier token rates are centralized in `src/provider/pricing.rs`. Paid runs log exact provider-reported modality tokens and estimated USD cost in CLI output, `--json`, and the viewer UI. Optional `--max-cost-usd <usd>` and `ARTFLOW_MAX_HOURLY_USD` caps are enforced strictly pre-flight (never aborting mid-flight or discarding a paid artifact).

## Standard node library

All standard nodes register through the unified Node API:

- **Loaders (`CoreLoaderPack`)**: `core.load_png@1`, `core.load_text@1`, `core.load_yaml@1` (outputs `params`), `core.load_bytes@1` (outputs `asset`).
- **Text (`TextPack`)**: `text.value@1`, `text.concat@1`, `text.format@1`.
- **Params (`ParamsPack`)**: `params.merge@1`, `params.pick@1`.
- **Color (`ColorPack`)**: `color.value@1`, `color.mix@1` (OKLCH mixing and lightness/chroma/hue shifts).
- **Math (`MathPack`)**: `math.direction3@1` (interactive 3D orbital dial), `math.scalar@1` (numeric slider).
- **Image (`ImagePack`)**: `image.resize@1`, `image.grid@1` (row-major grid or aspect-preserving multi-width contact sheet), `image.diff@1`, `image.trim_pad@1`, `image.composite@1`, `image.alpha_bleed@1`, `image.validate@1`, `image.color_adjust@1`, `image.channel_pack@1`.
- **Providers (`StandardProviderPack`)**: `google.generate_image@1`, `openai.generate_image@1`.

## Authoring custom nodes (Rust + Lit.js)

There is no separate "plugin" mechanism: built-in nodes and host-defined nodes implement the exact same traits (`LocalNode`, `LoaderNode`, `ProviderNode`) and group into a `NodePack`:

```rust
use artflow::{
  ExecutionClass, LocalNode, NodeContext, NodeDescriptor, NodeOutput, NodePack,
  NodeRegistry, NodeUiBundle, Result, SocketSpec, UiAsset, Value, ValueType,
};

struct MyNode;
impl LocalNode for MyNode {
  fn descriptor(&self) -> NodeDescriptor { /* ... */ }
  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> { /* ... */ }
}

struct MyPack;
impl NodePack for MyPack {
  fn id(&self) -> &'static str { "my_pack" }
  fn register(&self, registry: &mut NodeRegistry) {
    registry.register_local(MyNode);
  }
  fn ui_bundle(&self) -> Option<NodeUiBundle> {
    Some(NodeUiBundle {
      id: "my_pack".into(),
      entry_js: UiAsset::Embedded(include_str!("ui.js")),
      styles_css: None,
    })
  }
}

fn main() {
  let mut registry = artflow::default_registry();
  registry.register_pack(MyPack);
  artflow::run_cli(registry).unwrap();
}
```

See [examples/custom_node/main.rs](examples/custom_node/main.rs) and the TypeScript SDK types in [web/sdk/index.d.ts](web/sdk/index.d.ts) for a complete runnable example.

## Consuming as a Git submodule

Add Artflow to a host repository at `third_party/artflow`:

```bash
git submodule add -b main https://github.com/ArviFoxy/artflow.git third_party/artflow
```

When contributing changes back to Artflow from inside a host checkout:

```bash
# Always create or switch to a branch inside the submodule before committing
git -C third_party/artflow switch -c my-feature
# Commit and push the submodule first, then commit the updated pointer in the host repo
git -C third_party/artflow push -u origin my-feature
git config push.recurseSubmodules check
```

Setting `push.recurseSubmodules=check` prevents pushing a host commit that references an unpushed Artflow submodule commit.
