# Artflow design

Proposed architecture. The commands, file formats and crate names below describe the intended interface.

Artflow builds art from versioned recipes. Edit text in Git, inspect the planned work, run the CLI, then see the result in the browser. A single graph can have several named outputs. Opening an output, inspecting an old run or comparing two attempts never creates another editable graph.

## Ownership

| Question | Authority |
| --- | --- |
| What should we build? | The checked-out project manifest, recipes, prompts, source files and locked node implementations |
| Which generated sample did we choose? | The project lockfile in Git, mapping a named selection to an immutable request and result |
| What happened? | Immutable run snapshots, ordered events and archived artifacts |
| What can be reused? | A rebuildable lookup index over verified artifacts |
| What is on screen? | A read-only projection of a specific checkout or historical snapshot, with its revision visible |

A fresh checkout with its tracked binary inputs must rebuild every published output offline. A seed cannot guarantee that a hosted model will recreate an image. **For a paid step, reproduction means replaying the exact archived result.** A new request creates a distinct attempt, even when it sends identical bytes.

## Repository and dependency boundary

Keep Artflow independently buildable in its own Rust workspace with a Cargo lockfile. Keep the TypeScript viewer in the same directory with a locked npm dependency graph. A host project depends on the framework through normal Rust dependencies. The framework can be extracted without rewriting imports.

```text
artflow/
  Cargo.toml
  Cargo.lock
  crates/
    core/        identifiers, types, graph validation, canonical encoding and planner
    engine/      scheduling, artifact I/O, execution journal and replay
    nodes/       generic image, text, comparison and verification nodes
    providers/   optional network adapters and metered request dispatch
    cli/         command parser, shared application services and generic binary
    viewer/      read-only HTTP API, event stream and bundled static files
  web/           Lit components, TypeScript, CSS, generated API types and tests
  examples/      small offline fixtures with no host-project dependencies
```

Start with these boundaries as modules where practical. Split out the network adapter and viewer so the viewer cannot initiate execution. Keep the same Rust application services behind the generic CLI and any host binary. Compile extensions into a small host executable via `artflow_cli::run(registry)`. Avoid dynamic Rust ABI loading and a second CLI implementation. The host registers extra node types and supplies project discovery. No host names, palettes, paths, prompts or domain-specific types belong in the framework.

## A single declarative authoring format

Use strict, schema-versioned YAML with typed parameters, stable node IDs, named ports and explicit file inputs. Generate JSON Schema and CLI help from the Rust registry. Keep prompts in ordinary UTF-8 files. Define reusable subgraphs once and instantiate them with named arguments. Expand finite maps in stable order with readable instance IDs. Resolve paths relative to the declaring file, constrained to declared project roots.

```yaml
format: 1
id: emblem
nodes:
  source:
    uses: core.load_png@1
    with: { file: crest.png }
  thumbnail:
    uses: image.resize@1
    in: { image: source.rgba }
    with: { width: 64, height: 64, filter: lanczos3 }
  paint:
    uses: google.generate_image@1
    in: { images: [source.rgba] }
    with:
      prompt_file: finish.txt
      model: gemini-nano-banana-3
      seed: 42
      size: 1K
      background: transparent
targets:
  preview: thumbnail.rgba
  candidate: paint.rgba
  release: paint.rgba
```

A target only names a value. The command sets execution policy. In the example, inspection of a candidate can resolve a specific attempt, whereas release export resolves the lockfile and the declared destination.

The root project manifest declares the pipeline index, source roots, allowed export paths, tool requirements and default local target. Reject duplicate YAML keys, unknown fields, missing ports, incompatible types, cycles, undeclared files, unresolved LFS pointers and multiple writers to one output. Error messages identify the file, line, node, port and expected value. No shell snippets, arbitrary expressions, secret interpolation or ambient parameter overrides. Store output-affecting choices in the recipe. CLI options select declared targets and instances, never silently change their inputs.

A node descriptor declares its namespaced type, schema version, implementation fingerprint, parameter schema, typed ports, execution class, determinism requirements and preview representation. Values include scalar, text, bytes, image, collection and registered structured types. Images declare dimensions, format, color space and alpha convention. Preserve ordered lists, especially reference images.

Local nodes receive typed values and restricted artifact readers/writers. They return values, diagnostics and optional preview metadata. The engine owns file resolution, persistence and exports. Provider nodes construct a typed request. Only the CLI dispatch layer receives a one-shot paid authorization and resolves credentials. Native extensions are trusted code. Enforce the contract with review, dependency checks and offline tests. Do not claim an in-process Rust trait isolates hostile code.

## Planning and execution

1. Resolve the project and checkout, validate the graph, expand instances and restrict execution to ancestors of the requested targets. Keep source locations through expansion.
2. Snapshot the resolved recipe, renderer identities and exact reachable inputs. Hash actual file bytes. For local iteration record dirty inputs and label them clearly. Require committed, matching reachable inputs and tools for paid generation, selection and publication. Unrelated edits elsewhere in a checkout do not block a build.
3. Return a structured plan with per-node reasons such as unchanged, changed parameter, new input, missing pin, archived, blocked or paid request required. A pure plan makes no network requests. Mark unresolved downstream keys as pending until upstream artifacts exist.
4. Run ready local nodes with bounded parallelism and memory limits. Use a stable order for equal-priority nodes. Acquire per-key locks, recheck after waiting, validate outputs, write temporary files, hash and atomically install them. Write the completion record after the bytes are durable. A failed node blocks its descendants and retains diagnostics. Cancellation never rolls back a known paid receipt.
5. Record a run even for a completely cached build. Store output hashes, provenance, timing and the final state. Publish only through an explicit declared export after validation. A preview never writes into a production asset directory.

A concurrent edit creates a new revision. Running jobs keep the snapshot they started with. The viewer marks older results as out of date. Publication checks the current revision again and rejects stale results.

## Three independent identities

| Identity | Included | Purpose |
| --- | --- | --- |
| Revision | Canonical graph, resolved inputs, tool identities and selected pins, plus Git and checkout provenance | Reconstruct what the user saw and ran |
| Work key | Node type and schema, implementation and relevant tool hashes, normalized parameters, ordered input artifact digests, output contract | Reuse equivalent local work across runs and branches |
| Attempt ID | A fresh unique ID per provider dispatch, linked to the exact logical request digest and run | Preserve distinct samples and uncertain outcomes |

Use SHA-256 with a versioned, length-delimited canonical encoding. Sort map keys, preserve array order, normalize finite numeric values, resolve defaults and reject nonfinite numbers. Normalize declared text deliberately and hash the bytes actually sent. Include dependency locks, fonts, renderer options and platform details when they affect output. Derive a conservative implementation fingerprint from source and dependency inputs. Refine its scope after measuring invalidation. Record the full Git commit separately so an unrelated documentation edit does not invalidate an image.

The provider request digest covers the adapter and API contract, endpoint identity, model, requested version, prompt and system text, ordered encoded inputs, settings, seed and any provider defaults explicitly supplied. Exclude secrets and transient headers. Record the returned model revision and request ID if available. Preserve unknown values as unknown. Hash the actual returned bytes separately. Downstream work depends on the chosen artifact bytes, so changing attempts never silently changes published art.

## Commands and payment boundary

```text
artflow list
artflow nodes describe image.resize
artflow check
artflow plan emblem:preview --json
artflow build emblem:preview
artflow watch emblem:preview
artflow view
artflow history emblem --node paint
artflow inspect <run>
artflow diff <run-a> <run-b>
artflow replay <run> --offline
artflow verify --locked --offline
```

The example below describes the only billable path. Preparing a request runs local dependencies, freezes the exact payload and reports the provider, model, reference thumbnails, parameters, request digest, matching past attempts, request count and price information when known. No key is needed to prepare.

```text
artflow prepare emblem:candidate
artflow generate emblem:candidate --allow-paid-generation --preparation <id> --request <digest> --max-requests 1
artflow pin emblem:paint --attempt <attempt>
artflow export emblem:release --locked
```

- Start with exactly one concrete provider call per invocation. Disallow wildcards, hidden fan-out, background retries, environment-based approval, persistent approval and approvals from the viewer. A key enables authentication only. A cached hit never authorizes fresh work.
- Require both the preparation ID and digest to match an unconsumed preparation for the current project, checkout and target. Revalidate inputs under a lock before dispatch. Consume the preparation atomically. A duplicate command or competing process cannot spend it again. Expire unused preparations. A deliberately new sample with the same request requires a new preparation, explicit `--new-sample` and a reason. A matching archived sample is the default recommendation.
- Ordinary builds, watch mode, CI, replay and the viewer cannot buy anything. A missing or mismatched pin produces a useful blocked state. Offer explicit commands to inspect existing candidates or prepare a request. Never substitute the most recent success.
- A call count is not a currency cap. Show the source of a price estimate or mark it unavailable. Report actual charges only when the provider returns them. Never infer that an interrupted call was free.
- Write the request and dispatch intent durably before sending. Record accepted, succeeded, rejected, cancelled before send, failed locally or outcome unknown. A timeout or crash after dispatch becomes unknown. Recover via a supported status lookup when explicitly requested, or record manual reconciliation as a new event. Never automatically resend. If the provider returns unusable art, archive the receipt and raw image before reporting validation failure.
- Resolve credentials through an environment variable or a configured OS credential store at dispatch time. Never put keys in arguments, YAML, Git, snapshots, cache keys, HTTP responses, browser storage, logs or error dumps. Use a fixed provider allowlist, no redirects, sanitized diagnostics and no telemetry. Keep secrets out of test fixtures.

## Durable history and version selection

Use a user-owned data directory outside the checkout and build cache, scoped by a stable project ID. Worktrees share immutable objects and history. Partition live state by checkout ID and display branch and commit. Never store the only copy of paid art in a temporary build directory.

| Storage | Contents | Retention |
| --- | --- | --- |
| Git | Recipes, code, prompts, lockfiles, approved selections, verification expectations | Normal source history |
| Git binary storage | Approved original provider outputs and required replay inputs, by digest | Part of a reproducible checkout |
| Durable local archive | All attempts, including failures, sanitized requests and receipts, input snapshots, candidate outputs and run events | Never evicted by cache cleanup |
| Disposable store | Recomputable local intermediates, decoded previews and thumbnails | Size-limited with explicit collection |
| SQLite index | Run and event queries, work keys, object references, locks and preparation state | Reindex history from immutable manifests and receipts |

Use append-only run events with monotonically increasing sequence numbers. Use a single local writer transaction for each state transition. Never hold a database transaction open during rendering or network I/O. Recovery treats unclosed dispatch intents as potentially billed, even after index reconstruction. Persist run, node execution, attempt and artifact records separately. A cache hit records a reference to the original producer. Keep exact provider response artifacts and all candidate images, even for rejected or superseded takes. Deduplicate bytes by digest while retaining each attempt's identity. Store enough committed inputs and snapshots to explain every request. Local-only intermediate previews can be regenerated. Report missing inputs or incompatible runtimes honestly for old exploratory runs.

Pinning verifies compatibility with the current request and writes a reviewable lockfile entry with the logical selection, request digest, attempt and output index, exact artifact digest and receipt reference. Copy the selected original into tracked binary storage. A candidate remains inspectable without affecting any target. Reverting the lockfile restores the former choice. A missing blob or corrupt hash blocks replay. Lockfile and schema migrations are explicit, reviewable changes with backward readers for history.

Provide `archive verify`, `archive export` and `archive import` with checksummed portable bundles, resumable copying and idempotent import. Back up the full paid history independently of Git. Only approved assets travel with a normal clone. Report which attempts lack a verified backup. No automatic cloud upload. Cache pruning must first mark every pinned, paid, in-flight and archived dependency. If reachability is uncertain, retain the object. Never offer automatic deletion of paid history.

## One view of execution

The CLI runs without a daemon. `artflow view` serves bundled Lit and TypeScript assets on loopback and reads the same Rust query layer as `history`, `inspect`, `plan` and `diff`. The viewer never parses YAML independently. A read-only watcher observes the current checkout for plan refreshes. Only an explicit CLI watch command schedules local builds.

- Expose versioned GET endpoints for project and checkout, resolved graph, runs, attempts, diffs, artifact metadata, preview bytes and events. Generate TypeScript contracts from the Rust models and validate them in CI. Reject write methods, foreign origins and arbitrary filesystem paths. Bind to loopback with host checks, a session capability and a restrictive same-origin policy. No external fonts, analytics or hosted frontend assets.
- Serve a snapshot and its event cursor from one consistent read. Stream later events over SSE using committed sequence numbers. Resume after reconnect, ignore duplicates, refetch on gaps or incompatible revisions and show a disconnected state. A fresh browser and CLI must converge without an in-memory notification bus.
- One project page opens on the checked-out revision. Use a pipeline selector, a collapsible dependency graph with typed ports and thumbnails, a large output comparison area and a run history rail. Selecting a node shows parameters, resolved inputs, ordered references, provenance, cache reasons, elapsed time and diagnostics. Put a clear revision badge on historical views. Stable URLs point to pipeline, target, run, node and attempt.
- Keep the active checkout, last successful result, pinned output and inspected attempt distinct. Offer fit, true pixel size, zoom, pan, alpha backgrounds, synchronized comparisons and a difference view. Selection and zoom are local display state. No editable graph, save dialog, generation action or second copy of a recipe.
- The history rail includes failures, unknown outcomes, cache hits and all returned images. Group related requests and expose prompt, parameter, reference order, model, tool, usage and image differences. Show which candidate is pinned and why a result became stale.

## Verification and delivery order

| Deliverable | Exit test |
| --- | --- |
| Offline graph and CLI | A clean checkout validates and builds a fixture. Editing a single input invalidates only its dependents. Unknown fields and cycles fail with source locations. |
| Persistent store and replay | Separate processes share work safely. Crash injection never exposes partial objects. A cache purge preserves the archive. Offline rebuilds verify output hashes. |
| Read-only viewer | The browser follows a CLI run, reconnects without losing events, compares revisions and cannot mutate state. CLI JSON and browser payloads pass the same fixtures. |
| Host extension and real preview | A host-defined structured type and renderer work without framework edits. A viewer can inspect the result through generic preview metadata. |
| Paid protocol against a fake adapter | Default commands cause zero outbound requests. Race, timeout, crash, request change, duplicate command, invalid image, redaction, multiple samples and recovery tests pass without a paid call. |
| Locked publication | A fresh clone plus tracked binaries reproduces a selected result with empty caches, no credentials and networking disabled. Hand-editing an owned output or changing an unpinned input fails verification. |
| Real adapter availability | Verify serialization and decoding from recorded, sanitized fixtures. Any live paid generation is a separate user action. |

Keep these tests in the implementation from the first working slice. A general node marketplace, visual editor, remote execution cluster and multi-user synchronization are outside the initial scope.
