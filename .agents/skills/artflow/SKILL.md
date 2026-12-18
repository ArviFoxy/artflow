---
name: artflow
description: >-
  Explains Artflow's side-by-side AI-assisted workflow and helps users set up,
  iterate on, run, and lock declarative Artflow asset pipelines. Use when the
  user asks how Artflow works, wants to create or wire up a pipeline, wants to
  add nodes, prompts, palettes, paid image generation, or exports, or wants to
  launch the live Artflow canvas alongside their AI coding tool.
---

# Artflow: Side-by-Side AI-Assisted Asset Pipelines

Artflow is a Git-backed, declarative asset pipeline engine (Rust CLI + live web
canvas) built around **working side by side with an AI coding tool**.

## How the workflow feels in practice

The intended setup puts two views next to each other:

- **Your AI coding tool** (T3 Code, Claude Code, Antigravity, Codex, etc.) on
  one side — where you ask for bigger structural changes: creating or rewiring
  nodes, organizing groups, splitting shared parameters into isolated files,
  adding contact sheets, authoring custom Rust + Lit.js nodes, or configuring
  exports.
- **The live Artflow canvas** (`artflow view`) on the other — ideally docked
  right inside your tool's side preview tab (or in a browser window beside your
  editor) so you can watch the pipeline evolve in real time.

Both sides read and write the **same files in Git**:
- When the AI edits `pipeline.yml`, prompt templates, or Rust nodes and runs
  `artflow check` or `artflow build`, the open canvas updates live over SSE —
  showing new cards, amber stale edges where inputs changed, fresh thumbnails,
  and run history.
- When you want hands-on creative control — dialing a color in the OKLCH Color
  Studio, dragging a 3D light direction dial or numeric slider, tweaking prompt
  wording directly on a card, triggering a local or paid run, or flipping
  through visual history — you do it right in the UI.
- **UI saves commit directly to Git while you work:** Clicking **Save & commit**
  in the canvas writes the updated YAML/text file and creates a real Git commit
  on the active branch. The user may tune colors, prompts, or parameters in the
  UI at any point — even while the agent is working on another part of the
  pipeline — so `HEAD` and parameter files on disk can advance underneath an
  agent session. Be aware that this happens routinely: re-read files or check
  `git log` / `git status` before modifying shared files or committing.

### Why Artflow is shaped this way

- **One declarative graph in Git:** Because every published asset is produced
  from checked-out YAML, parameter files, and pinned originals (verified via
  `artflow verify --locked --offline`), output directories stay reproducible on
  any fresh checkout instead of drifting through one-off scripts or manual
  image edits.
- **Tunable inputs live in small YAML and text files:** Loading colors,
  prompts, and visual constants through `core.load_yaml@1` (with `key:` to
  isolate per-asset entries) and `core.load_text@1` turns them into live
  editable cards on the canvas. Tweaking them needs no Rust recompilation, and
  editing one item leaves sibling branches cached.
- **Paid generation is controllable, cost-transparent, and pinned:** Hosted
  image models cost money and produce a different sample on each call. Artflow
  separates offline preparation (`artflow prepare`, which builds local inputs,
  freezes the exact request, and prints a pre-flight USD estimate with zero
  network calls) from dispatch (triggered either from an armed UI or via
  `artflow generate` with explicit `--allow-paid-generation`, frozen
  `--prep`/`--request`, `--secret NAME=PATH`, and optional `--max-cost-usd`).
  Every attempt records exact provider-reported tokens and estimated USD cost
  in console/JSON output and the UI; once you pick a favorite, `artflow pin`
  records it in `artflow.lock` so future builds replay it offline.

---

## Setting up a pipeline together

When onboarding someone or starting a new pipeline, aim for a small, runnable
graph first so the live canvas is open quickly and you can grow it together.

### 1. Understand what is being built

Clarify what isn't already obvious from the repository:
- What assets the pipeline will produce (sprites, icons, textures, style
  studies, contact sheets).
- Whether Artflow's standard nodes cover the first slice (image transforms,
  OKLCH color mixing, formatted prompts, sliders, 3D directions, Google/OpenAI
  image nodes) or whether the project needs custom Rust nodes.
- Whether paid image generation (`google.generate_image@1` or
  `openai.generate_image@1`) will be included.

For pure standard-node pipelines, the `artflow` binary runs directly. When a
host project needs domain-specific Rust nodes, Artflow is typically added as a
Git submodule (`third_party/artflow`) with a thin wrapper binary that starts
from `artflow::default_registry()`, registers its `NodePack`s, and calls
`artflow::run_cli(registry)`. See `examples/emblem/` and
`examples/custom_node/main.rs` for runnable templates.

### 2. Scaffold a small vertical slice

Create an `artflow.yml` manifest (`format: 1`, `project_id`, `default_target`,
`source_roots`, `owned_dirs`, `pipelines`, `exports`) and a
`<name>/pipeline.yml` (`format: 1`, `id`, `groups`, `nodes`, `targets`).

A few patterns make the graph comfortable to work with in the UI:
- **Split per-asset knobs** with `core.load_yaml@1` + `key:` (for example
  `palette.yml` keys per variant) so tweaking one branch doesn't mark siblings
  stale.
- **Compose prompts visibly** with `core.load_text@1` and `text.format@1`
  (passing `with: { optional: [extra] }` for per-variant override files that
  can start empty).
- **Group parallel branches** (`groups:`) where visual grouping clarifies
  variants or reference sets, leaving standalone utilities ungrouped.
- **Tuck plumbing away** with `hidden: true` on validation or alpha-bleed
  intermediates — they collapse into dotted wires by default and reappear with
  one click on the eye icon.
- **Add an `image.grid@1` contact sheet early** (using `widths: [...]` for real
  display scales, or `preview_only: true` for exploratory studies) so outputs
  are easy to judge right on the canvas.

See [references/node-catalog.md](./references/node-catalog.md) for the exact
standard node `uses:` IDs, sockets, and `with:` parameter names.

### 3. Validate, build once, and open the UI side-by-side

```bash
artflow check
artflow build <pipeline>:<target>
artflow view --port 8192
```

- Running `artflow view` in the background keeps the canvas alive while you
  continue chatting.
- If the coding tool offers a built-in side preview pane (for example T3 Code's
  `preview_open` targeting port `8192`), opening the viewer there puts chat and
  canvas side by side automatically; otherwise share `http://127.0.0.1:8192` so
  the user can place it next to their editor.
- When the user wants to run paid nodes from the UI, launch with a named secret
  file (`--secret google=<path>` or `--secret openai=<path>`); secrets stay in
  memory for the viewer session and are never persisted or logged.

### 4. Orient the user in the live canvas

Once the graph is on screen, a brief walkthrough helps new users feel at home:
- **Direct card & inspector edits:** edit hex colors (or open the full OKLCH
  Color Studio), drag 3D direction dials or sliders, and edit YAML or prompt
  cards inline; **Save & commit** records a clean Git commit and highlights
  affected downstream wires in amber.
- **Running nodes:** click any node and use the inspector's **Run** button to
  rebuild just that node or all stale dependencies.
- **History & visual comparison:** open **Previous versions** on a node or the
  top-right **History** panel to inspect diffs or compare images side by side
  against checker, dark, light, or live pipeline palette swatches.
- **Hidden nodes & structural edits:** toggle the eye icon in the top bar to
  inspect hidden intermediates, and come back to chat whenever you want bigger
  structural changes to the graph.

### 5. Paid generation, pinning, and locked exports

When a pipeline includes paid image nodes and you're ready to lock in results:
1. Run paid nodes from the armed UI, or run `artflow prepare <pipeline>:<target> --json`
   followed by `artflow generate <pipeline>:<target> --allow-paid-generation --prep <id> --request <digest> --secret <provider>=<path> --json`
   when a secret file is provided (for example via T3 secret delivery). Both
   console output and the History tab report estimated USD cost per call and
   rolling spend. Editing upstream inputs marks the paid node stale while
   keeping its previous output visible until you choose to regenerate.
2. Pin the winning archived attempt into Git:
   ```bash
   artflow pin <pipeline>:<target> --attempt <attempt-id>
   ```
3. Publish to declared owned destinations and verify offline reproducibility:
   ```bash
   artflow export <pipeline>:<target> --locked
   artflow verify --locked --offline
   ```
   Wiring `artflow verify --locked --offline` into the project's test suite
   keeps owned asset folders in lockstep with the graph.

### 6. Extending with custom nodes (Rust + Lit.js)

Standard and custom nodes use the exact same API (`LocalNode`, `LoaderNode`,
`ProviderNode` grouped into a `NodePack`, plus an optional Lit.js UI bundle
calling `registerNodeUi` / `registerValueUi`). Pure deterministic rendering or
processing goes in `LocalNode` (which operates solely on typed socket inputs
and params), while tunable knobs stay in YAML loaders. See
`examples/custom_node/main.rs` and `web/sdk/index.d.ts` for a complete
starting point.
