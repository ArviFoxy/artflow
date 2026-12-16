import { LitElement, html, nothing, svg } from 'lit';
import { customElement, state } from 'lit/decorators.js';
import './styles.css';
import {
  runElkLayout,
  type ElkLayoutResult,
  type NodeSize,
  type PositionedNode,
} from './layout';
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

const BASE_CARD_W = 220;
const WIDE_CARD_W = 390;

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

function hexToRgba(hex: string, alpha: number): string {
  const clean = hex.replace('#', '');
  if (clean.length !== 6) return `rgba(148,163,184,${alpha})`;
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

@customElement('artflow-app')
export class ArtflowApp extends LitElement {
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
  @state() private showHidden = false;
  @state() private layout: ElkLayoutResult | null = null;
  @state() private layoutError: string | null = null;
  private layoutVersion = 0;

  @state() private panX = 24;
  @state() private panY = 24;
  @state() private zoom = 0.65;
  @state() private dragging = false;
  private dragStartX = 0;
  private dragStartY = 0;
  private pointerDownX = 0;
  private pointerDownY = 0;
  private hasAutoFitted = false;

  @state() private previewScale: 'fit' | '1x' | '2x' | '4x' | '8x' = 'fit';
  @state() private previewBg: 'checker' | 'dark' | 'light' | 'game' = 'checker';
  @state() private compareRunId = '';
  @state() private diffSheetSha: string | null = null;
  @state() private diffMetrics: Record<string, unknown> | null = null;

  private sse: EventSource | null = null;
  private onKeyDownBound = (e: KeyboardEvent) => {
    if (e.key === 'Escape' && this.selectedNodeId) {
      this.selectedNodeId = null;
    }
  };

  connectedCallback() {
    super.connectedCallback();
    window.addEventListener('keydown', this.onKeyDownBound);
    void this.loadAll();
    this.connectSse();
  }

  disconnectedCallback() {
    super.disconnectedCallback();
    window.removeEventListener('keydown', this.onKeyDownBound);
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

    await this.recomputeLayout(!this.hasAutoFitted);
  }

  private async recomputeLayout(autoFit = false) {
    const pipe = this.activePipelineGraph();
    if (!pipe) {
      this.layout = null;
      return;
    }
    const run = this.activeRun();
    const sizes: Record<string, NodeSize> = {};
    for (const id of pipe.topo_order) {
      sizes[id] = this.estimateNodeSize(pipe.nodes[id], run);
    }
    const ver = ++this.layoutVersion;
    try {
      const res = await runElkLayout(pipe, sizes, this.showHidden);
      if (ver !== this.layoutVersion) return;
      this.layout = res;
      this.layoutError = null;
      if (autoFit) {
        await this.updateComplete;
        this.fitGraph();
        this.hasAutoFitted = true;
      }
    } catch (err) {
      if (ver !== this.layoutVersion) return;
      this.layoutError = String(err);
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
        // Ignore malformed frames.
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
    const livePipe = this.project?.pipelines[this.selectedPipeline] ?? null;
    if (run && run.pipeline_id === this.selectedPipeline) {
      // Carry over display-only group/hidden metadata from live YAML when inspecting older runs.
      if (livePipe) {
        const mergedNodes: Record<string, ResolvedNode> = {};
        for (const [id, n] of Object.entries(run.graph.nodes)) {
          const live = livePipe.nodes[id];
          mergedNodes[id] = live
            ? {
                ...n,
                group: live.group,
                hidden: live.hidden,
              }
            : n;
        }
        return { ...run.graph, groups: livePipe.groups, nodes: mergedNodes };
      }
      return run.graph;
    }
    return livePipe;
  }

  private selectRun(run: RunRecord) {
    this.activeRunId = run.run_id;
    this.selectedPipeline = run.pipeline_id;
    this.compareRunId = '';
    this.diffSheetSha = null;
    this.diffMetrics = null;
    window.history.replaceState({}, '', `/runs/${run.run_id}`);
    void this.recomputeLayout(false);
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

  private nodePreviewUrl(node: ResolvedNode, rec: NodeRunRecord | undefined): string | null {
    if (rec?.preview_png_sha256) {
      return `/api/v1/blobs/${rec.preview_png_sha256}/png`;
    }
    if (node.uses === 'core.load_png@1' && this.selectedPipeline) {
      return `/api/v1/pipelines/${encodeURIComponent(this.selectedPipeline)}/nodes/${encodeURIComponent(node.id)}/source-png`;
    }
    for (const r of this.runs) {
      if (r.pipeline_id === this.selectedPipeline) {
        const hit = r.nodes[node.id]?.preview_png_sha256;
        if (hit) return `/api/v1/blobs/${hit}/png`;
      }
    }
    return null;
  }

  private nodeColorSwatch(node: ResolvedNode, run: RunRecord | null): string | null {
    // Check if downstream shade node reported `base_color` or if this loader node has a hex color.
    if (node.uses !== 'core.load_yaml@1') return null;
    const key = node.params['key'];
    if (typeof key !== 'string') return null;
    const pipe = this.activePipelineGraph();
    if (!pipe || !run) return null;
    for (const edge of pipe.edges) {
      if (edge.from_node === node.id) {
        const bc = run.nodes[edge.to_node]?.metrics['base_color'];
        if (typeof bc === 'string' && bc.startsWith('#')) return bc;
      }
    }
    return null;
  }

  private estimateNodeSize(node: ResolvedNode, run: RunRecord | null): NodeSize {
    const rec = run?.nodes[node.id];
    const hasImg = this.nodePreviewUrl(node, rec) !== null;
    const openPrep = this.preps.find(
      (p) => p.pipeline_id === this.selectedPipeline && p.node_id === node.id
    );
    const hasSwatch = this.nodeColorSwatch(node, run) !== null;
    const isWide =
      node.uses === 'image.grid@1' ||
      node.uses === 'image.scale_sheet@1' ||
      node.uses === 'image.diff@1';
    const isRef = node.uses === 'core.load_png@1';
    const w = isWide ? WIDE_CARD_W : isRef ? 168 : BASE_CARD_W;
    const sockRows = Math.max(node.inputs.length, node.outputs.length, 1);
    const headerAndSocks = 28 + 10 + sockRows * 19;
    let thumbH = 0;
    if (hasImg) {
      if (isWide) {
        thumbH = 248;
      } else if (isRef) {
        thumbH = 132;
      } else if (node.uses === 'image.resize@1') {
        thumbH = 104;
      } else {
        thumbH = 176;
      }
    }
    let extra = 0;
    if (hasImg) extra += thumbH + 8;
    if (hasSwatch) extra += 26;
    if (openPrep) extra += 82;
    return { w, h: headerAndSocks + extra, thumbH };
  }

  private zoomAround(nextZoomRaw: number, anchorX: number, anchorY: number) {
    const nextZoom = Math.max(0.18, Math.min(2.5, nextZoomRaw));
    const ratio = nextZoom / this.zoom;
    this.panX = anchorX - (anchorX - this.panX) * ratio;
    this.panY = anchorY - (anchorY - this.panY) * ratio;
    this.zoom = nextZoom;
  }

  private zoomCenter(factor: number) {
    const wrap = this.querySelector('.canvas-wrap') as HTMLElement | null;
    if (!wrap) {
      this.zoom = Math.max(0.18, Math.min(2.5, this.zoom * factor));
      return;
    }
    const rect = wrap.getBoundingClientRect();
    this.zoomAround(this.zoom * factor, rect.width / 2, rect.height / 2);
  }

  private onCanvasMouseDown(e: MouseEvent) {
    if ((e.target as HTMLElement).closest('.node-card')) return;
    this.dragging = true;
    this.pointerDownX = e.clientX;
    this.pointerDownY = e.clientY;
    this.dragStartX = e.clientX - this.panX;
    this.dragStartY = e.clientY - this.panY;
  }

  private onCanvasMouseMove(e: MouseEvent) {
    if (!this.dragging) return;
    this.panX = e.clientX - this.dragStartX;
    this.panY = e.clientY - this.dragStartY;
  }

  private onCanvasMouseUp(e: MouseEvent) {
    if (!this.dragging) return;
    this.dragging = false;
    const moved = Math.hypot(e.clientX - this.pointerDownX, e.clientY - this.pointerDownY);
    if (moved < 5 && !(e.target as HTMLElement).closest('.node-card') && !(e.target as HTMLElement).closest('.canvas-hud')) {
      this.selectedNodeId = null;
    }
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
    const layout = this.layout;
    const wrap = this.querySelector('.canvas-wrap') as HTMLElement | null;
    if (!layout || !wrap) return;
    const rect = wrap.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const pad = 24;
    const sx = (rect.width - pad * 2) / layout.width;
    const sy = (rect.height - pad * 2) / layout.height;
    const nextZoom = Math.max(0.2, Math.min(1.0, Math.min(sx, sy)));
    this.zoom = nextZoom;
    this.panX = Math.round((rect.width - layout.width * nextZoom) / 2);
    this.panY = Math.round((rect.height - layout.height * nextZoom) / 2);
  }

  private renderWires(layout: ElkLayoutResult, run: RunRecord | null) {
    return html`
      <svg class="wires-svg" width="${layout.width}" height="${layout.height}">
        ${layout.edges.map(({ edge, pathD, composed, viaHidden }) => {
          if (!pathD) return nothing;
          // Color edges yellow when the upstream producer (or any hidden node along the composed path) changed!
          const fromRec = run?.nodes[edge.from_node];
          const hiddenChanged = viaHidden.some((h) => run?.nodes[h]?.status === 'succeeded');
          const hiddenFailed = viaHidden.some((h) => run?.nodes[h]?.status === 'failed');
          const edgeChanged = fromRec?.status === 'succeeded' || hiddenChanged;
          const color = hiddenFailed
            ? '#ef4444'
            : edgeChanged
              ? '#facc15'
              : socketColor(edge.value_type);

          const isRelated =
            !this.selectedNodeId ||
            edge.from_node === this.selectedNodeId ||
            edge.to_node === this.selectedNodeId;
          const strokeWidth =
            this.selectedNodeId && isRelated ? 3.2 : edgeChanged ? 2.6 : 1.9;
          const strokeOpacity = isRelated ? (edgeChanged ? 0.95 : 0.65) : 0.14;
          const dash = composed ? '6 5' : 'none';
          return svg`<path d="${pathD}" fill="none" stroke="${color}" stroke-width="${strokeWidth}" stroke-opacity="${strokeOpacity}" stroke-dasharray="${dash}" stroke-linecap="round" stroke-linejoin="round">${
            composed ? svg`<title>Composed via hidden: ${viaHidden.join(' -> ')}</title>` : nothing
          }</path>`;
        })}
      </svg>
    `;
  }

  private renderNodeCard(node: ResolvedNode, rect: PositionedNode | undefined, run: RunRecord | null) {
    if (!rect) return nothing;
    const rec = run?.nodes[node.id];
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
    const isChangedRoot =
      rec?.status === 'succeeded' &&
      node.execution_class === 'loader' &&
      (rec.change_reasons ?? []).some((r) => r.startsWith('changed'));
    const catClass = `cat-${node.category.toLowerCase()}`;
    const previewUrl = this.nodePreviewUrl(node, rec);
    const swatch = this.nodeColorSwatch(node, run);

    return html`
      <div
        class="node-card status-${status} ${selected ? 'selected' : ''} ${isChangedRoot ? 'changed-root' : ''} ${node.hidden ? 'hidden-node-revealed' : ''}"
        style="left:${rect.x}px; top:${rect.y}px; width:${rect.w}px;"
        @click=${(e: MouseEvent) => {
          e.stopPropagation();
          this.selectedNodeId = node.id;
          this.sidebarTab = 'inspector';
        }}
      >
        <div class="node-head ${catClass}">
          <span class="node-title" title="${node.title} (${node.uses})">${node.title}</span>
          <span class="status-dot ${status}" title="${status.replace('_', ' ')}"></span>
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

        ${swatch
          ? html`<div class="swatch-bar" style="background:${swatch};">${swatch}</div>`
          : nothing}

        ${previewUrl
          ? html`
              <div class="node-thumb-wrap" style="height:${rect.thumbH}px;">
                <img class="node-thumb" src="${previewUrl}" alt="${node.title}" />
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
            Click any node on the canvas to inspect full-resolution previews, pixel diffs,
            timing, metrics, and provenance. Press <strong>Esc</strong> or click the canvas
            background to deselect.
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
    const previewUrl = this.nodePreviewUrl(node, rec);
    const imgStyle =
      this.previewScale === 'fit'
        ? 'max-width:100%; max-height:310px; object-fit:contain;'
        : `width:auto; height:auto; transform:scale(${parseInt(this.previewScale, 10)}); image-rendering:pixelated; transform-origin:center;`;

    return html`
      <div class="section">
        <div class="run-item-row" style="margin-bottom:4px;">
          <h3 style="margin:0;">${node.title}</h3>
          ${rec
            ? html`<span class="status-chip ${rec.status}">${rec.status.replace('_', ' ')}</span>`
            : nothing}
        </div>
        <div class="mono" style="color:var(--muted); margin-bottom:8px; font-size:11px;">
          ${node.uses}${rec ? ` · ${rec.elapsed_ms} ms` : ''}${node.display_file ? ` · ${node.display_file}` : ''}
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
                <img src="${previewUrl}" style="${imgStyle}" alt="${node.title}" />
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
            <td>Node ID</td>
            <td class="mono">${node.id}</td>
          </tr>
          <tr>
            <td>Work key</td>
            <td class="mono">${rec?.work_key ? rec.work_key.slice(0, 16) : '-'}</td>
          </tr>
          ${rec?.change_reasons.length
            ? html`
                <tr>
                  <td>Change reason</td>
                  <td class="mono">${rec.change_reasons.join(', ')}</td>
                </tr>
              `
            : nothing}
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
                        <div class="node-thumb-wrap" style="margin:6px 0 0; height:96px;">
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
    const layout = this.layout;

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
                    void this.recomputeLayout(true);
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

          ${(() => {
            const hiddenCount = pipe
              ? Object.values(pipe.nodes).filter((n) => n.hidden).length
              : 0;
            if (hiddenCount === 0) return nothing;
            return html`
              <button
                class="eye-toggle ${this.showHidden ? 'active' : ''}"
                title="${this.showHidden ? 'Hide hidden nodes' : 'Show hidden nodes'}"
                @click=${() => {
                  this.showHidden = !this.showHidden;
                  if (!this.showHidden && this.selectedNodeId && pipe?.nodes[this.selectedNodeId]?.hidden) {
                    this.selectedNodeId = null;
                  }
                  void this.recomputeLayout(true);
                }}
              >
                ${this.showHidden
                  ? html`<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/></svg>`
                  : html`<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9.88 9.88a3 3 0 1 0 4.24 4.24"/><path d="M10.73 5.08A10.43 10.43 0 0 1 12 5c7 0 10 7 10 7a13.16 13.16 0 0 1-1.67 2.68"/><path d="M6.61 6.61A13.526 13.526 0 0 0 2 12s3 7 10 7a9.74 9.74 0 0 0 5.39-1.61"/><line x1="2" x2="22" y1="2" y2="22"/></svg>`}
                <span>${this.showHidden ? `Showing ${hiddenCount}` : `${hiddenCount} hidden`}</span>
              </button>
            `;
          })()}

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
            @mouseleave=${() => (this.dragging = false)}
            @wheel=${this.onCanvasWheel}
          >
            ${pipe && layout
              ? html`
                  <div
                    class="canvas-stage"
                    style="transform: translate(${this.panX}px, ${this.panY}px) scale(${this.zoom});"
                  >
                    ${layout.groups.map(
                      (g) => html`
                        <div
                          class="group-frame"
                          style="left:${g.x}px; top:${g.y}px; width:${g.w}px; height:${g.h}px; border-color:${hexToRgba(g.color, 0.45)}; background:${hexToRgba(g.color, 0.06)};"
                        >
                          <div
                            class="group-label"
                            style="background:${hexToRgba(g.color, 0.14)}; color:${g.color};"
                          >
                            ${g.title}
                          </div>
                        </div>
                      `
                    )}
                    ${this.renderWires(layout, run)}
                    ${layout.visibleNodeIds.map((id) =>
                      this.renderNodeCard(pipe.nodes[id], layout.nodes[id], run)
                    )}
                  </div>
                `
              : this.layoutError
                ? html`<div style="padding:32px; color:#fca5a5;">Layout error: ${this.layoutError}</div>`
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
