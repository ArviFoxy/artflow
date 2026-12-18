# Artflow design

Artflow is a lightweight declarative art pipeline framework (Rust engine + CLI, Lit/TypeScript web viewer). Recipes live in Git, execution is deterministic and inspectable node-by-node on a live canvas, and shortcuts that bypass the pipeline are mechanically blocked.

## Core principles

1. **The graph is the only reality.** Every art asset, intermediate preview, and comparison sheet is produced by running a checked-out YAML pipeline through `artflow`. There is no editable browser copy, no second workflow file, and no hidden script path.
2. **Observe every step live.** The web UI displays the node-and-wire graph with inline thumbnails on every image node, inline Git-safe editing on source/parameter cards, live execution status, highlighted connections, and full run history—including dirty exploratory runs.
3. **Mechanically block shortcuts.** Enforcement relies on build gates, credential isolation, restricted node APIs, and dependency checks—not polite conventions.
4. **Stay lean.** Prefer plain immutable files on disk, flat YAML, and a small crate footprint over heavy database or macro infrastructure.

## Ownership

| Question | Authority |
| --- | --- |
| What should we build? | Checked-out pipeline YAML, prompt/parameter files, tracked source PNGs, and registered node implementations |
| Which paid sample did we pick? | Per-pipeline lockfile (`artflow.lock`) in Git mapping a target to an immutable archived original by SHA-256 |
| What happened? | Immutable run JSON records, paid attempt receipts, and an append-only event log |
| What can be reused? | Content-addressed blob cache on disk (disposable for local nodes, permanent for paid attempts) |
| What is on screen? | Live view of the exact graph, blobs, and run log written by the Rust engine |

A fresh checkout with its tracked binary inputs must rebuild every published asset completely offline. Because hosted image models are non-deterministic, **reproducing a paid node means replaying its exact pinned original bytes from Git**.

## Mechanical anti-shortcut walls

Automated agents naturally try to cut corners: patching PNGs directly, writing throwaway scripts, invoking paid APIs without permission, or cramming hidden logic into an opaque node. Artflow blocks each path mechanically:

1. **No filesystem or network access inside local nodes.**
   - Local nodes (`LocalNode`) receive *only* typed input values from connected upstream sockets and return typed output values plus structured metrics/diagnostics. They never receive filesystem paths, a project root, or an HTTP client.
   - Loader nodes (`LoaderNode`) declare static repo-relative files (`with.file` / `with.files`); the engine resolves, LFS-checks, watches, and passes only file bytes to the loader. Every external input appears as a visible node with wires on the canvas.
   - Only `artflow export` writes to owned asset directories; nodes cannot write side-effect files.
   - Host test suites can statically forbid networking crates and subprocess spawning inside domain node crates.
2. **Owned asset directories are enforced by `cargo test` and `artflow verify`.**
   - Every Artflow-owned output directory is declared in the project manifest (`artflow.yml`).
   - `artflow verify --locked --offline` runs inside the host test suite and pre-commit check. It rebuilds every owned target offline from declarative YAML + pinned originals and compares byte-for-byte SHA-256 against the files on disk.
   - Any hand-edited output, one-off script output, missing lockfile pin, or unexpected extra file in an owned directory fails verification immediately.
3. **Paid generation requires explicit credentials and guardrails.**
   - Ambient shell keys (`OPENAI_API_KEY`, `GEMINI_API_KEY`) are never read implicitly.
   - `artflow prepare` requires no key: callers can run it offline to build local inputs, freeze the exact request payload, and see its pre-flight estimated USD cost.
   - `artflow generate` requires explicit `--allow-paid-generation --prep <id> --request <digest> --max-requests 1`, optional pre-flight `--max-cost-usd <usd>`, and credentials loaded via named secrets (`--secret NAME=PATH` or `ARTFLOW_SECRET_<NAME>`, with legacy `ARTFLOW_HUMAN_*` aliases). Both CLI and UI report modality token usage and estimated USD cost from centralized rates in `src/provider/pricing.rs`.
   - The CLI and viewer share a local limit of 30 paid attempts per project in a rolling 60-minute window (plus optional pre-flight `ARTFLOW_MAX_HOURLY_USD`), counted from durable attempt records.
4. **No invisible work or silent code hacks.**
   - Every `artflow` run—including uncommitted exploratory runs—is logged to the shared run store, streamed live to the open UI, and prints a direct run URL (`http://127.0.0.1:<port>/runs/<run-id>`).
   - Dirty runs are first-class in the UI timeline, carrying the exact diff of modified YAML/prompt inputs.
   - Node metadata records implementation changes tracked via `code_paths` in `artflow.yml`. Yellow connections highlight changed inputs.
   - CLI `build`, `inspect`, and `diff --sheet` emit materialized preview PNG paths and quantitative metrics directly.

## Unified Node API (no separate plugin vs built-in mechanism)

Every node in Artflow—standard library or project-specific—registers through the exact same Rust traits and Lit.js UI API:

- **`LocalNode`**: pure deterministic transform (`&NodeContext -> Result<NodeOutput>`), optional `live_preview()`, optional dynamic named inputs (`accepts_named_input`).
- **`LoaderNode`**: static file reader (`&LoaderContext { files, params } -> Result<(NodeOutput, semantic_digest)>`), zero filesystem I/O inside the node.
- **`ProviderNode`**: paid external adapter declaring `secret_name()`, `prepare()`, and `dispatch(prepared, secret)`; the engine owns named-secret loading, error redaction, rate-limiting, receipts, and archival.
- **`NodePack`**: groups related nodes plus optional embedded or file-backed Lit.js UI bundles (`NodeUiBundle`) and registers them with `registry.register_pack(pack)`.
- **Lit.js Node UI API (`registerNodeUi` / `registerValueUi`)**: contributes card sizing, interactive inline card bodies, inspector editors, custom inspector panels, and value previewers/diffs. Standard library node UIs register through the exact same API as external packs.

## Repository layout

```text
artflow/
  Cargo.toml               single framework library crate (+ generic `artflow` binary)
  src/
    graph.rs               strict YAML schema, unified Node traits, NodePack, validation
    value.rs               typed values (Scalar, Text, Params, Image, Asset, List, Struct)
    engine.rs              local execution, canonical hashing, change reasons, paid prep/dispatch
    store.rs               CAS blobs, immutable run/attempt JSON, append-only events.jsonl
    editor.rs              YAML CST scalar editing with per-node revisions & atomic Git commits
    nodes/                 standard node packs (core loaders, text, params, color, math, image)
    provider/              SecretStore + Google and OpenAI ProviderNode packs
    cli.rs                 shared CLI runner: artflow::run_cli(registry)
    viewer.rs              loopback HTTP + SSE server serving the web UI & node UI bundles
  web/                     Lit + TypeScript node canvas & Node UI SDK (`web/sdk/index.d.ts`)
  examples/
    emblem/                self-contained offline pipeline fixture
    custom_node/main.rs    minimal custom NodePack + Lit UI bundle example
```

A host project builds a thin binary that starts from `artflow::default_registry()`, calls `registry.register_pack(...)` for its domain packs, and delegates to `artflow::run_cli(registry)`.

## Declarative pipeline format

Flat, strict, schema-versioned YAML (`deny_unknown_fields`, reject duplicate keys, cycles, type mismatches, missing sockets, escaping paths, and unresolved Git LFS pointers). Keep parameters and tunable visual constants in YAML/UTF-8 text files so routine art iteration requires zero Rust recompilation.

```yaml
format: 1
id: emblem
nodes:
  source:
    uses: core.load_png@1
    with: { file: badge.png }
  primary_color:
    uses: core.load_yaml@1
    with: { file: palette.yml, key: primary }
  prompt_template:
    uses: core.load_text@1
    with: { file: template.txt }
  prompt:
    uses: text.format@1
    in:
      template: prompt_template.text
      primary: primary_color.params
  sheet:
    uses: image.grid@1
    in:
      images: [source.rgba]
    with:
      widths: [64, 32, 16]
      filter: lanczos3
targets:
  sheet: sheet.rgba
```

A target only names a node socket; the CLI command determines execution policy (local build, prepare, generate, pin, or export). Every validation error reports file, line, node ID, socket name, and expected type.

### Typed sockets

Sockets use explicit value types: `scalar`, `text`, `params` (structured YAML/JSON values), `image` (RGBA8 with color space and alpha mode metadata), `asset` (opaque binary blob with `media_type` and `extension`), `list<T>`, and host-registered `struct<name>`.

## Identity, caching, and lockfiles

Keep three identities strictly separate:

| Identity | Contents | Purpose |
| --- | --- | --- |
| **Work key** (local cache) | Node type + version, normalized parameters, ordered upstream input digests | Reuse deterministic local node outputs across runs, branches, and worktrees |
| **Request digest** (paid node) | Provider adapter + model + endpoint, exact prompt bytes, ordered encoded input image bytes, explicit settings/seed (never secrets, never Rust source hashes) | Match paid pins and archived attempts to the exact payload sent to the provider |
| **Attempt ID** (paid history) | Fresh unique ID per external dispatch, linked to request digest, run ID, raw response bytes, and receipt | Preserve every sample, failure, and uncertain outcome permanently |

## Plain-file durable storage

Store artifacts and history in a user-owned data directory outside the checkout (`%LOCALAPPDATA%/artflow/<project-id>` on Windows, `~/.local/share/artflow/<project-id>` elsewhere) so worktrees share immutable blobs and paid history automatically.

```text
<data-dir>/<project-id>/
  blobs/sha256/<ab>/<full-hex>     immutable content-addressed artifacts (write-temp + rename-if-absent)
  runs/<timestamp>-<id>.json       immutable per-run manifest (worktree, branch, commit, dirty diff, node statuses, output digests, metrics, code-changed flag)
  attempts/<timestamp>-<id>.json   permanent paid-dispatch ledger (written before send, finalized after; never pruned)
  preps/<id>.json                  short-lived frozen paid preparations (atomically renamed to consumed/ on dispatch)
  events.jsonl                     append-only monotonic event stream read by the viewer
```

## Commands and workflow

```text
artflow check [pipeline]                validate YAML, sockets, types, LFS pointers
artflow plan <target> [--json]          dry-run DAG plan showing cached vs invalidated nodes and exact reasons
artflow build <target> [--json]         run local nodes, log run, materialize preview outputs, print viewer link + metrics
artflow diff <run-a> <run-b> [--sheet]  compare parameters, metrics, and images; --sheet writes a side-by-side + diff PNG
artflow history [pipeline]              list runs and paid attempts (including dirty, failed, and unknown outcomes)
artflow inspect <run-or-attempt>        print full provenance, inputs, metrics, and materialized file paths
artflow view [--port <n>] [--secret NAME=PATH ...]  start loopback UI showing all runs and live SSE updates

# Paid path (offline prepare + controllable dispatch with cost reporting)
artflow prepare <target> [--json]
artflow generate <target> --allow-paid-generation --prep <id> --request <digest> --max-requests 1 [--max-cost-usd <usd>] [--secret NAME=PATH] [--json]
artflow pin <target> --attempt <id>     verify clean committed inputs match attempt, copy original, update artflow.lock
artflow export <target> --locked        publish verified artifact to declared owned destination
artflow verify --locked --offline       rebuild every owned target offline and verify byte-exact match on disk
```

## Viewer, inline editing, and security

The Lit viewer reads the resolved graph from Rust. Source and parameter nodes can be edited either directly inline on their canvas card or in the side inspector—both views bind to a shared per-node draft store with per-node source revisions so editing one key never invalidates unrelated cards.

The viewer binds to IPv4 loopback. State-changing routes (`POST /api/v1/run` and `POST /api/v1/pipelines/.../source`) require a matching loopback origin and a launch-specific session token. Named secrets are loaded server-side and redacted from every archived error; the browser receives only the list of available secret names. Generic blob previews served from `/api/v1/blobs/{digest}` clamp MIME types to a safe allowlist and enforce `Content-Security-Policy: sandbox` plus `X-Content-Type-Options: nosniff`.
