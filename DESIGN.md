# Artflow design

Artflow is a lightweight declarative art pipeline framework (Rust engine + CLI, Lit/TypeScript web viewer). Recipes live in Git, execution is deterministic and inspectable node-by-node on a live ComfyUI-style canvas, and shortcuts that bypass the pipeline are mechanically blocked.

## Core principles

1. **The graph is the only reality.** Every art asset, intermediate preview, and comparison sheet is produced by running a checked-out YAML pipeline through `artflow`. There is no editable browser copy, no second workflow file, and no hidden script path.
2. **Observe every step live.** The web UI displays the node-and-wire graph with inline thumbnails on every image node, live execution status, highlighted connections, and full run history—including dirty exploratory runs.
3. **Mechanically block shortcuts.** Enforcement relies on build gates, credential isolation, restricted node APIs, and dependency checks—not polite conventions.
4. **Stay lean.** Prefer plain immutable files on disk, flat YAML, and a small crate footprint over heavy database or macro infrastructure.

## Ownership

| Question | Authority |
| --- | --- |
| What should we build? | Checked-out pipeline YAML, prompt/data files, tracked source PNGs, and registered node implementations |
| Which paid sample did we pick? | Per-pipeline lockfile (`artflow.lock`) in Git mapping a target to an immutable archived original by SHA-256 |
| What happened? | Immutable run JSON records, paid attempt receipts, and an append-only event log |
| What can be reused? | Content-addressed blob cache on disk (disposable for local nodes, permanent for paid attempts) |
| What is on screen? | Live view of the exact graph, blobs, and run log written by the Rust engine |

A fresh checkout with its tracked binary inputs must rebuild every published asset completely offline. Because hosted image models are non-deterministic, **reproducing a paid node means replaying its exact pinned original bytes from Git**.

## Mechanical anti-shortcut walls

AI coding agents naturally try to cut corners: patching PNGs directly, writing throwaway Python scripts, invoking paid APIs without permission, or cramming hidden logic into an opaque node. Artflow blocks each path mechanically:

1. **No filesystem or network access inside local nodes.**
   - Custom local nodes receive *only* typed input values from connected upstream sockets and return typed output values plus structured metrics/diagnostics. They never receive filesystem paths, a project root, or an HTTP client.
   - Only built-in framework loader nodes (`core.load_png`, `core.load_text`, `core.load_yaml`) read declared files from disk, so every external input is forced to appear as a visible node with wires on the canvas.
   - Only `artflow export` writes to owned asset directories; nodes cannot write side-effect files.
   - A test checks `pipelines/Cargo.lock` and `pipelines/nodes/src/` to forbid networking crates (`reqwest`, `ureq`, `hyper`, etc.) and subprocess spawning (`std::process::Command`) inside local node code.
2. **Owned asset directories are enforced by `cargo test` and the asset compiler.**
   - Every Artflow-owned output directory is declared in the project manifest.
   - `artflow verify --locked --offline` runs inside the game's test suite and pre-commit check. It rebuilds every owned target offline from the declarative YAML + pinned originals and compares byte-for-byte SHA-256 against the files in `assets/`.
   - Any hand-edited PNG, one-off script output, missing lockfile pin, or unexpected extra file in an owned directory fails verification immediately.
3. **Paid generation requires an explicit Run action.**
   - Provider API keys must **not** be exposed in the default shell environment inherited by AI agents.
   - `artflow prepare` requires no key: agents can run it freely to build local inputs, freeze the exact request payload and preview thumbnails, and print the CLI confirmation command.
   - `artflow generate` requires: explicit `--allow-paid-generation --prep <id> --request <digest> --max-requests 1`, a real interactive terminal (`stdin` TTY / Windows console check, rejecting piped subprocesses), and credentials loaded from an interactive OS prompt or human-only terminal session.
   - The CLI and viewer share a local limit of 30 paid attempts per project in a rolling 60-minute window.
4. **No invisible work or silent code hacks.**
   - Every `artflow` run—including uncommitted exploratory runs—is logged to the shared run store, streamed live to the open UI, and prints a direct run URL (`http://127.0.0.1:<port>/runs/<run-id>`).
   - Dirty runs are first-class in the UI timeline, carrying the exact diff of modified YAML/prompt inputs.
   - Node metadata records implementation changes. Yellow connections highlight changed inputs.
   - CLI `build`, `inspect`, and `diff --sheet` emit materialized preview PNG paths and quantitative metrics directly, eliminating any excuse for agents to write ad-hoc Python comparison scripts.

## Repository and workspace boundary

Keep `artflow/` independently buildable with zero host-project names, palettes, prompts, or domain types. Start with modules inside a single framework crate rather than splitting into half a dozen crates prematurely.

```text
artflow/
  Cargo.toml               single framework library crate (+ generic CLI bin)
  Cargo.lock
  src/
    graph.rs               strict YAML schema, types, validation, topological planner
    engine.rs              parallel local execution, canonical hashing, change reasons
    store.rs               CAS blobs, immutable run/attempt JSON, append-only events.jsonl
    nodes/                 generic nodes (load_png, load_text, load_yaml, concat_text, resize, grid, diff)
    provider/              allowlisted HTTP image-generation adapter (dispatch only)
    cli.rs                 shared CLI runner: artflow::run_cli(registry)
    viewer.rs              loopback HTTP + SSE server serving bundled web UI
  web/                     Lit + TypeScript node canvas
  examples/                small offline fixture pipeline with no host dependencies
```

A host project builds a thin binary (`pipelines/cli`) that registers its domain nodes and calls `artflow::run_cli(registry)`. Keep `artflow/` and `pipelines/` excluded from the game's root Cargo workspace so art tooling never touches the game build graph. Provide a repo-local launcher script that reuses a shared `CARGO_TARGET_DIR` across worktrees so parallel agent worktrees do not duplicate gigabytes of Rust build artifacts.

## Declarative pipeline format

Flat, strict, schema-versioned YAML (`deny_unknown_fields`, reject duplicate keys, cycles, type mismatches, missing sockets, escaping paths, and unresolved Git LFS pointers). Keep parameters and tunable visual constants in YAML/UTF-8 text files so routine art iteration requires zero Rust recompilation.

```yaml
format: 1
id: emblem
nodes:
  source:
    uses: core.load_png@1
    with: { file: crest.png }
  guide:
    uses: core.load_text@1
    with: { file: ../../ART.md }
  prompt_body:
    uses: core.load_text@1
    with: { file: finish.txt }
  prompt:
    uses: text.concat@1
    in: { parts: [guide.text, prompt_body.text] }
  thumbnail:
    uses: image.resize@1
    in: { image: source.rgba }
    with: { width: 64, height: 64, filter: lanczos3 }
  paint:
    uses: google.generate_image@1
    in:
      prompt: prompt.text
      images: [source.rgba]
    with:
      model: gemini-nano-banana-3
      seed: 42
      size: 1K
      background: transparent
targets:
  preview: thumbnail.rgba
  candidate: paint.rgba
  release: paint.rgba
```

A target only names a node socket; the CLI command determines execution policy (local build, prepare, generate, pin, or export). Every validation error reports file, line, node ID, socket name, and expected type.

### Node contract

Each registered node declares:
- Namespaced type and explicit schema version (e.g. `image.resize@1`).
- Typed input and output sockets (`scalar`, `text`, `bytes`, `image`, `list`, or host-registered structured data). Images carry explicit width, height, color space, and straight/premultiplied alpha metadata.
- Execution class: `local` (deterministic, offline, pure transform) or `provider` (paid external dispatch).
- Structured metrics and diagnostics returned alongside outputs (e.g. dimensions, alpha coverage, centroid, hole counts, validation failures), automatically stored in run records and displayed in both `--json` output and the UI inspector.

## Identity, caching, and lockfiles

Keep three identities strictly separate:

| Identity | Contents | Purpose |
| --- | --- | --- |
| **Work key** (local cache) | Node type + version, normalized parameters, ordered upstream input digests | Reuse deterministic local node outputs across runs, branches, and worktrees |
| **Request digest** (paid node) | Provider adapter + model + endpoint, exact prompt bytes, ordered encoded input image bytes, explicit settings/seed (never secrets, never Rust source hashes) | Match paid pins and archived attempts to the exact payload sent to the provider |
| **Attempt ID** (paid history) | Fresh unique ID per external dispatch, linked to request digest, run ID, raw response bytes, and receipt | Preserve every sample, failure, and uncertain outcome permanently |

**Why paid pins never include Rust source hashes:** Keying paid pins solely on the exact bytes sent to the provider guarantees that refactoring a Rust rendering node without changing the produced PNG pixels never falsely invalidates an approved paid pin—while any code change that alters even a single pixel of the subject PNG immediately changes the request digest and flags the pin as stale.

## Plain-file durable storage (zero database complexity)

Store artifacts and history in a user-owned data directory outside the checkout (`%LOCALAPPDATA%/artflow/<project-id>` on Windows, `~/.local/share/artflow/<project-id>` elsewhere) so worktrees share immutable blobs and paid history automatically.

```text
<data-dir>/<project-id>/
  blobs/sha256/<ab>/<full-hex>     immutable content-addressed artifacts (write-temp + rename-if-absent)
  runs/<timestamp>-<id>.json       immutable per-run manifest (worktree, branch, commit, dirty diff, node statuses, output digests, metrics, code-changed flag)
  attempts/<timestamp>-<id>.json   permanent paid-dispatch ledger (written before send, finalized after; never pruned)
  preps/<id>.json                  short-lived frozen paid preparations (atomically renamed to consumed/ on dispatch)
  events.jsonl                     append-only monotonic event stream read by the viewer
```

- **Windows-safe atomic installs:** Write to a unique temp file in the same directory, fsync, and rename. For immutable CAS blobs, ignore `AlreadyExists` so concurrent worktrees or an open viewer never collide on Windows file locks.
- **Zero-eviction rule for paid history:** Cache pruning may only delete unreferenced local intermediates; it never touches `attempts/`, `runs/`, or any blob referenced by an attempt or pinned lockfile.
- **Tracked Git storage:** Pinning copies only the selected original provider PNG into `pipelines/<name>/originals/<sha256>.png` and writes a reviewable, sorted entry into `pipelines/<name>/artflow.lock`. Rejecting or superseding a take keeps all previous candidates in `attempts/` without polluting Git.

## Commands and workflow

```text
artflow check [pipeline]                validate YAML, sockets, types, LFS pointers, and no-network rules
artflow plan <target> [--json]          dry-run DAG plan showing cached vs invalidated nodes and exact reasons
artflow build <target> [--json]         run local nodes, log run, materialize preview PNGs, print viewer link + metrics
artflow diff <run-a> <run-b> [--sheet]  compare parameters, metrics, and images; --sheet writes a side-by-side + diff PNG
artflow history [pipeline]              list runs and paid attempts (including dirty, failed, and unknown outcomes)
artflow inspect <run-or-attempt>        print full provenance, inputs, metrics, and materialized file paths
artflow view [--port <n>] [--gemini-key-file <path>]               start loopback UI showing all runs and live SSE updates

# Paid path (prepare = agent-safe; generate = human-only)
artflow prepare <target>
artflow generate <target> --allow-paid-generation --prep <id> --request <digest> --max-requests 1
artflow pin <target> --attempt <id>     verify clean committed inputs match attempt, copy original, update artflow.lock
artflow export <target> --locked        publish verified artifact to declared owned destination
artflow verify --locked --offline       rebuild every owned target offline and verify byte-exact match in assets/
```

- **Dirty iteration vs. clean publication:** `build`, `diff`, `prepare`, and `generate` all work on a dirty checkout and record the full dirty input snapshot + diff in the run/attempt record. `pin`, `export`, and `verify --locked` require clean committed inputs whose hashes match the pinned attempt's upstream request digest.
- **Materialized previews for AI inspection:** `build` and `diff --sheet` mirror target outputs into a gitignored `.artflow/out/` directory inside the active worktree (and return absolute paths in `--json`) so agents can inspect rendered PNGs directly and embed them in chat without touching internal CAS directories or bypassing Artflow.
- **Paid dispatch safety:** `generate` always dispatches at most one concrete request, writes the `attempts/<id>.json` intent durably *before* sending, performs zero automatic retries, records raw response bytes even on validation failure, and marks timeouts/crashes as `outcome: unknown` rather than guessing.

## Named text inputs

`text.format@1` requires a `template` text socket. Each additional named binding becomes a typed input referenced as `{{name}}`. Text inputs have surrounding whitespace trimmed. Numeric inputs and scalar YAML values are inserted directly, including strings without YAML quotes. The template controls whitespace between fields. Names may contain letters, digits, underscores and hyphens. The `with.optional` list can name placeholders that accept an absent input. When an optional text input is blank or absent and occupies its own paragraph, its trailing blank line is omitted as well. Missing required fields, malformed braces and non-scalar YAML selections fail before generation. Values are never recursively evaluated.

## Viewer and execution

The Lit viewer reads the resolved graph from Rust. The canvas has no independent copy of the recipe. Select a text, color, YAML or parameter node to edit its tracked source. A composed prompt links to its constituent files. Set `hidden: true` on a node to collapse it by default. The eye reveals the intermediate steps. Dotted connections represent paths through hidden nodes. ELK arranges the group interiors, then routes between frames at their exact boundary ports.

Groups have one level. The viewer bundles a group's wires when every visible member connects to the same outside socket. This works in either direction. A single wire between two frames represents a complete set of pairwise connections. Internal edges, incompatible types, distinct external sockets and dotted versus direct paths stay separate. Bundles preserve the underlying input order and membership for selection and change highlighting. They have no effect on execution.

Select a node for its output and metadata. **Run with all stale dependencies** uses the CLI engine to rebuild missing or stale local inputs, reuse current cached inputs and execute the selected node. Upstream paid nodes require a matching pin for production builds. A terminal local node marked `preview_only: true` can replay the latest successful archived image in this worktree for the exact project, pipeline, node and request digest. Its run records the attempt and image hash. Preview-only nodes cannot feed other nodes or be exported. Previous versions groups consecutive identical output records for the selected node. Empty, failed and blocked records are excluded. The timestamps mark the earliest recorded run of each distinct version. The separate History panel keeps every run and paid attempt. A saved run shows its own graph and recorded outputs. Return to live mode to run a node.

The viewer binds to IPv4 loopback. Only `POST /api/v1/run` can initiate runs. The other command is a POST to the node's source endpoint for **Save & commit**. It requires a matching loopback origin and a launch-specific session token. The server reads the optional Gemini key file once. The browser receives only a capability flag. The inspector shows a read-only computed prompt in a collapsed section. Running a provider node authorizes one paid request. The viewer prepares the inputs offline and checks the displayed model and prompt against the receipt. The server rechecks the full digest, consumes the receipt once and archives the attempt under the same hourly limit as the CLI.

The editor uses CodeMirror for YAML and iro.js with Color.js for color selection. The server resolves the source from the pipeline and node IDs. A save checks the source revision, the tracked file and its Git status, then commits just that file in the loaded repository. The browser edits one text file or the values of a declared YAML section at a time. A YAML syntax tree locates scalar ranges so comments and other fields stay intact. Changes to keys, array lengths and graph wiring belong in the recipe. A failed commit restores the original content if the file still matches the attempted edit. Saving never runs the provider.

These checks prevent accidental requests and cross-origin browser submissions. A process running as the same user can obtain the viewer token. Run the viewer only for trusted local sessions. Leave the key file option off when running untrusted automation. Keep the credential outside the repository.

## Delivery slices and deferred scope

Build in tight, verifiable increments:

1. **Core engine, CAS store, and CLI (`check`, `plan`, `build`, `diff --sheet`, `verify`):** Offline fixture + molecular local pipeline running deterministically with materialized previews, quantitative metrics, and `cargo test` ownership enforcement.
2. **Lit viewer:** Live SSE node canvas with inline per-node thumbnails, highlighted changes, inspector drawer, and run history rail.
3. **Human-gated paid protocol and lockfile pinning:** `prepare`, interactive TTY + credential-isolated `generate`, durable `attempts/` archive, `pin`, and `export --locked`, verified end-to-end against a fake adapter (timeout, crash, duplicate prep, dirty-to-clean pin, redaction, hourly cap).
4. **Live Google provider adapter:** Fixture-tested serialization/decoding; any live paid call remains a manual user action.

**Explicitly deferred until actually needed:**
- SQLite index (add only if plain JSON history scanning becomes measurably slow).
- Subgraph macro/template expansion in YAML (wait until 3+ pipelines have real duplication).
- `watch` daemon mode, portable `archive export`/`import` bundles, and CI TypeScript contract codegen.
- Visual graph editing or remote execution (permanently out of scope).
