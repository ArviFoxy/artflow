import { LitElement, html, nothing, svg } from 'lit';
import { customElement, state } from 'lit/decorators.js';
import './styles.css';
import type {
  AttemptRecord,
  NodeRunRecord,
  PrepRecord,
  ProjectPayload,
  ResolvedNode,
  ResolvedPipeline,
  RunRecord,
  StoreEvent,
} from './types';

const COL_WIDTH = 324;
const ROW_HEIGHT = 272;
const CARD_WIDTH = 248;
const PAD_X = 48;
const PAD_Y = 48;

function socketColor(vt: unknown): string {
  if (vt === 'image') return '#38bdf8';
  if (vt === 'text') return '#fbbf24';
  if (vt === 'scalar') return '#f472b6';
  if (typeof vt === 'object' && vt !== null) {
    if ('list' in vt) return '#34d399';
    if ('struct' in vt) return '#a78bfa';
  }
  return '#94a3b8';
}

function nodePos(node: ResolvedNode): { x: number; y: number } {
  return {
    x: PAD_X + node.layout_col * COL_WIDTH,
    y: PAD_Y + node.layout_row * ROW_HEIGHT,
  };
}

@customElement('artflow-app')
export class ArtflowApp extends LitElement {
  // Use light DOM so our single stylesheet applies cleanly without shadow duplication.
  protected createRenderRoot() {
    return this;
  }

  @state() private project: ProjectPayload | null = null;
  @state() private selectedPipeline = '';
  @state() private runs: RunRecord[] = [];
  @state() private attempts: AttemptRecord[] = [];
  @state() private preps: PrepRecord[] = [];
  @state() private activeRunId: string | null = null;
  @state() private selectedNodeId: string | null = null;
  @state() private sidebarTab: 'inspector' | 'history' = 'inspector';
  @state() private sseConnected = false;
  @state() private runningNodes: Set<string> = new Set();

  // Local read-only display state (pan, zoom, preview background, comparison).
  @state() private panX = 16;
  @state() private panY = 16;
  @state() private zoom = 0.78;
  @state() private dragging = false;
  private dragStartX = 0;
  private dragStartY = 0;

  @state() private previewScale: 'fit' | '1x' | '2x' | '4x' | '8x' = 'fit';
  @state() private previewBg: 'checker' | 'dark' | 'light' | 'game' = 'checker';
  @state() private compareRunId = '';
  @state() private diffSheetSha: string | null = null;
  @state() private diffMetrics: Record<string, unknown> | null = null;

  private sse: EventSource | null = null;

  connectedCallback() {
    super.connectedCallback();
    void this.loadAll();
    this.connectSse();
  }

  disconnectedCallback() {
    super.disconnectedCallback();
    this.sse?.close();
  }

  private async loadAll() {
    const [projRes, runsRes, attRes, prepRes] = await Promise.all([
      fetch('/api/v1/project'),
      fetch('/api/v1/runs'),
      fetch('/api/v1/attempts'),
      fetch('/api/v1/preps'),
    ]);
    if (projRes.ok) {
      this.project = (await projRes.json()) as ProjectPayload;
      const ids = Object.keys(this.project.pipelines);
      if (!this.selectedPipeline && ids.length > 0) {
        this.selectedPipeline = ids[0];
      }
    }
    if (runsRes.ok) {
      const data = (await runsRes.json()) as { runs: RunRecord[] };
      this.runs = data.runs;
    }
    if (attRes.ok) {
      const data = (await attRes.json()) as { attempts: AttemptRecord[] };
      this.attempts = data.attempts;
    }
    if (prepRes.ok) {
      const data = (await prepRes.json()) as { preps: PrepRecord[] };
      this.preps = data.preps;
    }

    // Honor URL deep-links `/runs/<id>` or `/attempts/<id>`.
    const path = window.location.pathname;
    const runMatch = path.match(/^\/runs\/([^/]+)/);
    if (runMatch && !this.activeRunId) {
      const found = this.runs.find((r) => r.run_id.startsWith(runMatch[1]));
      if (found) {
        this.activeRunId = found.run_id;
        this.selectedPipeline = found.pipeline_id;
      }
    }
    if (!this.activeRunId && this.runs.length > 0) {
      const pipeRun = this.runs.find((r) => r.pipeline_id === this.selectedPipeline) ?? this.runs[0];
      this.activeRunId = pipeRun.run_id;
      this.selectedPipeline = pipeRun.pipeline_id;
    }
  }

  private connectSse() {
    this.sse?.close();
    const es = new EventSource('/api/v1/events');
    this.sse = es;
    es.addEventListener('hello', () => {
      this.sseConnected = true;
    });
    es.addEventListener('artflow', (ev) => {
      this.sseConnected = true;
      try {
        const msg = JSON.parse((ev as MessageEvent).data) as StoreEvent;
        this.handleEvent(msg);
      } catch {
        // Ignore malformed event frames.
      }
    });
    es.onerror = () => {
      this.sseConnected = false;
    };
  }

  private handleEvent(ev: StoreEvent) {
    if (ev.kind === 'node_started' && ev.node_id) {
      const next = new Set(this.runningNodes);
      next.add(ev.node_id);
      this.runningNodes = next;
    } else if (ev.kind === 'node_finished' && ev.node_id) {
      const next = new Set(this.runningNodes);
      next.delete(ev.node_id);
      this.runningNodes = next;
    } else if (
      ev.kind === 'run_finished' ||
      ev.kind === 'prep_created' ||
      ev.kind === 'attempt_finalized' ||
      ev.kind === 'pin_updated'
    ) {
      this.runningNodes = new Set();
      if (ev.kind === 'run_finished' && ev.run_id) {
        this.activeRunId = ev.run_id;
      }
      void this.loadAll();
    }
  }

  private activeRun(): RunRecord | null {
    if (!this.activeRunId) return null;
    return this.runs.find((r) => r.run_id === this.activeRunId) ?? null;
  }

  private isHistoricalRun(): boolean {
    const run = this.activeRun();
    if (!run) return false;
    const latest = this.runs.find((r) => r.pipeline_id === run.pipeline_id);
    return latest !== undefined && latest.run_id !== run.run_id;
  }

  private activePipelineGraph(): ResolvedPipeline | null {
    const run = this.activeRun();
    if (run && run.pipeline_id === this.selectedPipeline) {
      return run.graph;
    }
    return this.project?.pipelines[this.selectedPipeline] ?? null;
  }

  private selectRun(run: RunRecord) {
    this.activeRunId = run.run_id;
    this.selectedPipeline = run.pipeline_id;
    this.compareRunId = '';
    this.diffSheetSha = null;
    this.diffMetrics = null;
    window.history.replaceState({}, '', `/runs/${run.run_id}`);
  }

  private async runComparison(otherRunId: string) {
    this.compareRunId = otherRunId;
    this.diffSheetSha = null;
    this.diffMetrics = null;
    const cur = this.activeRun();
    if (!cur || !otherRunId) return;
    const res = await fetch(
      `/api/v1/diff?a=${encodeURIComponent(otherRunId)}&b=${encodeURIComponent(cur.run_id)}`
    );
    if (res.ok) {
      const data = (await res.json()) as {
        report: { image_diff_metrics?: Record<string, unknown> };
        diff_sheet_sha256: string | null;
      };
      this.diffSheetSha = data.diff_sheet_sha256;
      this.diffMetrics = data.report.image_diff_metrics ?? null;
    }
  }

  private onCanvasMouseDown(e: MouseEvent) {
    if ((e.target as HTMLElement).closest('.node-card')) return;
    this.dragging = true;
    this.dragStartX = e.clientX - this.panX;
    this.dragStartY = e.clientY - this.panY;
  }

  private onCanvasMouseMove(e: MouseEvent) {
    if (!this.dragging) return;
    this.panX = e.clientX - this.dragStartX;
    this.panY = e.clientY - this.dragStartY;
  }

  private onCanvasMouseUp() {
    this.dragging = false;
  }

  private zoomAround(nextZoomRaw: number, anchorX: number, anchorY: number) {
    const nextZoom = Math.max(0.2, Math.min(2.5, nextZoomRaw));
    const ratio = nextZoom / this.zoom;
    this.panX = anchorX - (anchorX - this.panX) * ratio;
    this.panY = anchorY - (anchorY - this.panY) * ratio;
    this.zoom = nextZoom;
  }

  private zoomCenter(factor: number) {
    const wrap = this.querySelector('.canvas-wrap') as HTMLElement | null;
    if (!wrap) {
      this.zoom = Math.max(0.2, Math.min(2.5, this.zoom * factor));
      return;
    }
    const rect = wrap.getBoundingClientRect();
    this.zoomAround(this.zoom * factor, rect.width / 2, rect.height / 2);
  }

  private onCanvasWheel(e: WheelEvent) {
    e.preventDefault();
    const wrap = e.currentTarget as HTMLElement;
    const rect = wrap.getBoundingClientRect();
    const mx = e.clientX - rect.left;
    const my = e.clientY - rect.top;
    const clampedDelta = Math.max(-200, Math.min(200, e.deltaY));
    const factor = Math.exp(-clampedDelta * 0.0015);
    this.zoomAround(this.zoom * factor, mx, my);
  }

  private fitGraph() {
    this.panX = 16;
    this.panY = 16;
    this.zoom = 0.72;
  }

  private renderWires(pipe: ResolvedPipeline) {
    let maxW = 1200;
    let maxH = 800;
    for (const n of Object.values(pipe.nodes)) {
      const p = nodePos(n);
      maxW = Math.max(maxW, p.x + CARD_WIDTH + 160);
      maxH = Math.max(maxH, p.y + ROW_HEIGHT + 160);
    }

    return html`
      <svg class="wires-svg" width="${maxW}" height="${maxH}">
        ${pipe.edges.map((edge) => {
          const from = pipe.nodes[edge.from_node];
          const to = pipe.nodes[edge.to_node];
          if (!from || !to) return nothing;
          const fp = nodePos(from);
          const tp = nodePos(to);
          const outIdx = Math.max(
            0,
            from.outputs.findIndex((o) => o.name === edge.from_socket)
          );
          const inIdx = Math.max(
            0,
            to.inputs.findIndex((i) => i.name === edge.to_socket)
          );
          const x1 = fp.x + CARD_WIDTH;
          const y1 = fp.y + 56 + outIdx * 18;
          const x2 = tp.x;
          const y2 = tp.y + 56 + inIdx * 18;
          const dx = Math.max(48, Math.abs(x2 - x1) * 0.45);
          const d = `M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`;
          const color = socketColor(edge.value_type);
          const isRelated =
            !this.selectedNodeId ||
            edge.from_node === this.selectedNodeId ||
            edge.to_node === this.selectedNodeId;
          const strokeWidth =
            this.selectedNodeId && isRelated ? 3 : 2;
          const strokeOpacity = isRelated ? 0.85 : 0.2;
          return svg`<path d="${d}" fill="none" stroke="${color}" stroke-width="${strokeWidth}" stroke-opacity="${strokeOpacity}" />`;
        })}
      </svg>
    `;
  }

  private nodePreviewUrl(node: ResolvedNode, rec: NodeRunRecord | undefined): string | null {
    if (rec?.preview_png_sha256) {
      return `/api/v1/blobs/${rec.preview_png_sha256}/png`;
    }
    if (node.uses === 'core.load_png@1' && this.selectedPipeline) {
      return `/api/v1/pipelines/${encodeURIComponent(this.selectedPipeline)}/nodes/${encodeURIComponent(node.id)}/source-png`;
    }
    // Fall back to the latest run that actually executed this node (e.g. sprites/normals/prep nodes).
    for (const r of this.runs) {
      if (r.pipeline_id === this.selectedPipeline) {
        const hit = r.nodes[node.id]?.preview_png_sha256;
        if (hit) return `/api/v1/blobs/${hit}/png`;
      }
    }
    return null;
  }

  private renderNodeCard(node: ResolvedNode, rec: NodeRunRecord | undefined) {
    const pos = nodePos(node);
    const isRunning = this.runningNodes.has(node.id);
    const openPrep = this.preps.find(
      (p) => p.pipeline_id === this.selectedPipeline && p.node_id === node.id
    );
    const status = isRunning
      ? 'running'
      : openPrep && (!rec || rec.status === 'blocked')
        ? 'prepared'
        : rec?.status ?? 'idle';

    const selected = this.selectedNodeId === node.id;
    const changes = (rec?.change_reasons ?? []).filter((r) => r !== 'unchanged' && r !== 'new');
    const catClass = `cat-${node.category.toLowerCase()}`;

    const previewUrl = this.nodePreviewUrl(node, rec);
    return html`
      <div
        class="node-card status-${status} ${selected ? 'selected' : ''}"
        style="left:${pos.x}px; top:${pos.y}px;"
        @click=${() => {
          this.selectedNodeId = node.id;
          this.sidebarTab = 'inspector';
        }}
      >
        <div class="node-head ${catClass}">
          <span class="node-title" title="${node.title}">${node.title}</span>
          <span class="status-chip ${status}">${status.replace('_', ' ')}</span>
        </div>
        <div class="node-uses">
          ${node.uses}${rec ? ` · ${rec.elapsed_ms}ms` : ''}
        </div>

        <div class="sockets">
          <div class="sock-col">
            ${node.inputs.map(
              (inp) => html`
                <div class="sock">
                  <span class="sock-dot" style="background:${socketColor(inp.value_type)}"></span>
                  <span>${inp.name}</span>
                </div>
              `
            )}
          </div>
          <div class="sock-col right">
            ${node.outputs.map(
              (out) => html`
                <div class="sock">
                  <span>${out.name}</span>
                  <span class="sock-dot" style="background:${socketColor(out.value_type)}"></span>
                </div>
              `
            )}
          </div>
        </div>

        ${previewUrl
          ? html`
              <div class="node-thumb-wrap">
                <img
                  class="node-thumb"
                  src="${previewUrl}"
                  alt="${node.title}"
                  loading="lazy"
                />
              </div>
            `
          : nothing}

        ${openPrep
          ? html`
              <div class="prep-box">
                <div><strong>Ready to generate</strong> (${openPrep.prep_id})</div>
                <div class="mono">confirm: ${openPrep.confirm_code} · ${openPrep.input_image_sha256s.length} imgs</div>
                <div class="prep-thumbs">
                  ${openPrep.input_image_sha256s.map(
                    (h) => html`<img src="/api/v1/blobs/${h}/png" alt="ref" />`
                  )}
                </div>
              </div>
            `
          : nothing}

        ${changes.length > 0
          ? html`
              <div class="change-badges">
                ${changes.slice(0, 3).map(
                  (c) => html`
                    <span class="delta-badge ${c.includes('NODE CODE') ? 'code' : ''}">
                      Δ ${c}
                    </span>
                  `
                )}
              </div>
            `
          : nothing}
      </div>
    `;
  }

  private renderInspector(pipe: ResolvedPipeline | null, run: RunRecord | null) {
    if (!pipe) return html`<div class="section">No pipeline loaded.</div>`;
    const node = this.selectedNodeId ? pipe.nodes[this.selectedNodeId] : null;
    if (!node) {
      return html`
        <div class="section">
          <h3>Inspector</h3>
          <p style="color:var(--muted); margin:0;">
            Click any node card on the canvas to inspect full-resolution previews, pixel diffs,
            quantitative metrics, parameters, and provenance.
          </p>
        </div>
        ${run?.provenance.dirty_files.length
          ? html`
              <div class="section">
                <h3>Dirty Checkout Files (${run.provenance.dirty_files.length})</h3>
                ${run.provenance.dirty_files.map(
                  (f) => html`
                    <div style="margin-bottom:8px;">
                      <div class="mono"><strong>${f.status}</strong> ${f.path}</div>
                      ${f.diff_excerpt
                        ? html`<pre class="code-block">${f.diff_excerpt}</pre>`
                        : nothing}
                    </div>
                  `
                )}
              </div>
            `
          : nothing}
      `;
    }

    const rec = run?.nodes[node.id];
    const openPrep = this.preps.find(
      (p) => p.pipeline_id === this.selectedPipeline && p.node_id === node.id
    );
    const imgStyle =
      this.previewScale === 'fit'
        ? 'max-width:100%; max-height:290px; object-fit:contain;'
        : `width:auto; height:auto; transform:scale(${parseInt(this.previewScale, 10)}); image-rendering:pixelated; transform-origin:center;`;

    const previewUrl = this.nodePreviewUrl(node, rec);
    return html`
      <div class="section">
        <h3>${node.title} (${node.id})</h3>
        <div class="mono" style="color:var(--muted); margin-bottom:6px;">
          ${node.uses}${node.display_file ? ` · ${node.display_file}` : ''}
        </div>
        ${previewUrl
          ? html`
              <div class="preview-controls">
                ${(['fit', '1x', '2x', '4x', '8x'] as const).map(
                  (s) => html`
                    <button
                      class=${this.previewScale === s ? 'active' : ''}
                      @click=${() => (this.previewScale = s)}
                    >
                      ${s}
                    </button>
                  `
                )}
                ${(['checker', 'dark', 'light', 'game'] as const).map(
                  (bg) => html`
                    <button
                      class=${this.previewBg === bg ? 'active' : ''}
                      @click=${() => (this.previewBg = bg)}
                    >
                      ${bg}
                    </button>
                  `
                )}
              </div>
              <div class="preview-box bg-${this.previewBg}">
                <img
                  src="${previewUrl}"
                  style="${imgStyle}"
                  alt="${node.title}"
                />
              </div>
            `
          : nothing}
      </div>

      ${openPrep
        ? html`
            <div class="section">
              <h3>Human-Gated Paid Preparation</h3>
              <div class="code-block">
artflow generate ${openPrep.pipeline_id}:${openPrep.target} --allow-paid-generation --prep ${openPrep.prep_id} --request ${openPrep.request_digest} --max-requests 1
              </div>
              <div style="margin-top:6px; color:var(--muted); font-size:11px;">
                Confirm code: <strong style="color:var(--text)">${openPrep.confirm_code}</strong> ·
                ${openPrep.price_note}
              </div>
            </div>
          `
        : nothing}

      ${rec && Object.keys(rec.metrics).length > 0
        ? html`
            <div class="section">
              <h3>Quantitative Metrics</h3>
              <table class="kv-table">
                ${Object.entries(rec.metrics).map(
                  ([k, v]) => html`
                    <tr>
                      <td>${k}</td>
                      <td class="mono">${JSON.stringify(v)}</td>
                    </tr>
                  `
                )}
              </table>
            </div>
          `
        : nothing}

      ${rec?.diagnostics.length
        ? html`
            <div class="section">
              <h3>Diagnostics</h3>
              ${rec.diagnostics.map(
                (d) => html`
                  <div style="margin-bottom:6px;">
                    <span class="status-chip blocked">${d.code}</span>
                    <span> ${d.message}</span>
                  </div>
                `
              )}
            </div>
          `
        : nothing}

      ${rec?.error
        ? html`
            <div class="section" style="border-color:var(--err);">
              <h3>Error</h3>
              <div class="code-block">${rec.error}</div>
            </div>
          `
        : nothing}

      <div class="section">
        <h3>Compare Target Against Prior Run</h3>
        <select
          style="width:100%; margin-bottom:8px;"
          .value=${this.compareRunId}
          @change=${(e: Event) => this.runComparison((e.target as HTMLSelectElement).value)}
        >
          <option value="">Select prior run...</option>
          ${this.runs
            .filter((r) => r.run_id !== run?.run_id && r.pipeline_id === this.selectedPipeline)
            .map(
              (r) => html`
                <option value="${r.run_id}">
                  ${r.run_id} (${r.target} · ${r.status}${r.provenance.dirty ? ' · dirty' : ''})
                </option>
              `
            )}
        </select>
        ${this.diffSheetSha
          ? html`
              <div class="preview-box bg-dark">
                <img
                  src="/api/v1/blobs/${this.diffSheetSha}/png"
                  style="max-width:100%; object-fit:contain;"
                  alt="Run comparison diff"
                />
              </div>
              ${this.diffMetrics
                ? html`<div class="mono" style="margin-top:6px; font-size:11px;">
                    ${JSON.stringify(this.diffMetrics)}
                  </div>`
                : nothing}
            `
          : nothing}
      </div>

      <div class="section">
        <h3>Parameters & Provenance</h3>
        <table class="kv-table">
          <tr>
            <td>Work key</td>
            <td class="mono">${rec?.work_key ? rec.work_key.slice(0, 16) : '-'}</td>
          </tr>
          ${Object.entries(node.params).map(
            ([k, v]) => html`
              <tr>
                <td>${k}</td>
                <td class="mono">${JSON.stringify(v)}</td>
              </tr>
            `
          )}
        </table>
      </div>
    `;
  }

  private renderHistory() {
    const pins = this.project?.lockfiles[this.selectedPipeline]?.pins ?? {};
    const pinnedAttemptIds = new Set(Object.values(pins).map((p) => p.attempt_id));

    return html`
      <div class="section">
        <h3>Runs (${this.runs.length})</h3>
        ${this.runs.length === 0
          ? html`<div style="color:var(--muted);">No runs recorded yet. Run <code>artflow build</code>.</div>`
          : this.runs.map(
              (r) => html`
                <div
                  class="run-item ${this.activeRunId === r.run_id ? 'active' : ''}"
                  @click=${() => this.selectRun(r)}
                >
                  <div class="run-item-row">
                    <strong class="mono">${r.run_id}</strong>
                    <span class="status-chip ${r.status}">${r.status}</span>
                  </div>
                  <div class="run-meta">
                    ${r.pipeline_id}:${r.target} · ${r.provenance.branch}@${r.provenance.commit}
                    ${r.provenance.dirty ? html`<span class="delta-badge">DIRTY</span>` : nothing}
                    ${r.provenance.node_code_changed
                      ? html`<span class="delta-badge code">NODE CODE CHANGED</span>`
                      : nothing}
                  </div>
                </div>
              `
            )}
      </div>

      <div class="section">
        <h3>Paid Attempt History (${this.attempts.length})</h3>
        ${this.attempts.length === 0
          ? html`<div style="color:var(--muted);">No paid dispatches archived.</div>`
          : this.attempts.map(
              (a) => html`
                <div class="run-item">
                  <div class="run-item-row">
                    <strong class="mono">${a.attempt_id}</strong>
                    <span>
                      ${pinnedAttemptIds.has(a.attempt_id)
                        ? html`<span class="status-chip pinned_replay">PINNED</span>`
                        : nothing}
                      <span class="status-chip ${a.outcome === 'succeeded' ? 'succeeded' : 'blocked'}">
                        ${a.outcome}
                      </span>
                    </span>
                  </div>
                  <div class="run-meta">
                    ${a.pipeline_id}:${a.target} · ${a.model} · req ${a.request_digest.slice(0, 10)}
                  </div>
                  ${a.output_png_sha256
                    ? html`
                        <div class="node-thumb-wrap" style="margin:6px 0 0; height:84px;">
                          <img
                            class="node-thumb"
                            src="/api/v1/blobs/${a.output_png_sha256}/png"
                            alt="${a.attempt_id}"
                          />
                        </div>
                      `
                    : nothing}
                  ${a.error
                    ? html`<div class="run-meta" style="color:#fca5a5;">${a.error}</div>`
                    : nothing}
                </div>
              `
            )}
      </div>
    `;
  }

  render() {
    const prov = this.activeRun()?.provenance ?? this.project?.provenance;
    const pipe = this.activePipelineGraph();
    const run = this.activeRun();
    const historical = this.isHistoricalRun();

    return html`
      <div class="app">
        <header class="topbar">
          <span class="brand">ARTFLOW</span>
          <span class="readonly-tag">Read-Only</span>

          ${this.project
            ? html`
                <select
                  .value=${this.selectedPipeline}
                  @change=${(e: Event) => {
                    this.selectedPipeline = (e.target as HTMLSelectElement).value;
                    const match = this.runs.find((r) => r.pipeline_id === this.selectedPipeline);
                    this.activeRunId = match?.run_id ?? null;
                    this.selectedNodeId = null;
                  }}
                >
                  ${Object.keys(this.project.pipelines).map(
                    (id) => html`<option value="${id}">${id}</option>`
                  )}
                </select>
              `
            : nothing}

          ${prov
            ? html`
                <span class="pill" title="${prov.worktree}">
                  ${prov.branch}@${prov.commit}
                </span>
                ${prov.dirty ? html`<span class="pill dirty">DIRTY CHECKOUT</span>` : nothing}
                ${prov.node_code_changed
                  ? html`<span class="pill code-changed">NODE CODE CHANGED</span>`
                  : nothing}
              `
            : nothing}

          ${historical
            ? html`
                <span class="pill historical">HISTORICAL RUN: ${run?.run_id}</span>
                <button
                  @click=${() => {
                    const latest = this.runs.find((r) => r.pipeline_id === this.selectedPipeline);
                    if (latest) this.selectRun(latest);
                  }}
                >
                  Jump to Latest
                </button>
              `
            : nothing}

          <span class="spacer"></span>

          <span class="pill ${this.sseConnected ? 'live' : ''}">
            <span class="dot"></span>
            ${this.sseConnected ? 'LIVE SSE' : 'RECONNECTING'}
          </span>
        </header>

        <div class="workspace">
          <div
            class="canvas-wrap ${this.dragging ? 'dragging' : ''}"
            @mousedown=${this.onCanvasMouseDown}
            @mousemove=${this.onCanvasMouseMove}
            @mouseup=${this.onCanvasMouseUp}
            @mouseleave=${this.onCanvasMouseUp}
            @wheel=${this.onCanvasWheel}
          >
            ${pipe
              ? html`
                  <div
                    class="canvas-stage"
                    style="transform: translate(${this.panX}px, ${this.panY}px) scale(${this.zoom});"
                  >
                    ${this.renderWires(pipe)}
                    ${pipe.topo_order.map((id) =>
                      this.renderNodeCard(pipe.nodes[id], run?.nodes[id])
                    )}
                  </div>
                `
              : html`<div style="padding:32px; color:var(--muted);">Loading pipeline...</div>`}

            <div class="canvas-hud">
              <button @click=${this.fitGraph}>Fit</button>
              <button @click=${() => (this.zoom = 1)}>100%</button>
              <button @click=${() => this.zoomCenter(1.18)}>+</button>
              <button @click=${() => this.zoomCenter(1 / 1.18)}>-</button>
              <span class="pill">${Math.round(this.zoom * 100)}%</span>
            </div>
          </div>

          <aside class="sidebar">
            <div class="tabs">
              <button
                class="tab ${this.sidebarTab === 'inspector' ? 'active' : ''}"
                @click=${() => (this.sidebarTab = 'inspector')}
              >
                Inspector
              </button>
              <button
                class="tab ${this.sidebarTab === 'history' ? 'active' : ''}"
                @click=${() => (this.sidebarTab = 'history')}
              >
                History (${this.runs.length} / ${this.attempts.length})
              </button>
            </div>
            <div class="panel-body">
              ${this.sidebarTab === 'inspector'
                ? this.renderInspector(pipe, run)
                : this.renderHistory()}
            </div>
          </aside>
        </div>
      </div>
    `;
  }
}
