import './image-comparison';
import './source-editor';
import { repeat } from 'lit/directives/repeat.js';
import { keyed } from 'lit/directives/keyed.js';
import { diffLines } from 'diff';
import { LitElement, css, html, nothing, svg } from 'lit';
import { customElement, state } from 'lit/decorators.js';
import baseControlsCss from './base-controls.css?inline';
import './styles.css';
import { nodeSize, socketColor } from './graph-node';
import { GraphViewport } from './viewport';
import { submitRun, sameNode, type RunTarget, type SendRun } from './execution';
import { liveOutputs, priorVersions, type Version } from './live';
import { runElkLayout, type ElkLayoutResult, type NodeSize } from './layout';
import { isNodeEditable, NodeDraftStore } from './drafts';
import {
  getNodeUi,
  getValueUi,
  loadExternalNodeUiBundles,
  pipelineColors,
  registerNodeUi,
  registerValueUi,
  resolvePreviewBg,
  type ArtflowNodeUiApi,
} from './node-ui';
import { registerStandardNodeUis } from './std-nodes-ui';
import type {
  AttemptRecord,
  ColorSwatch,
  ContentPreview,
  NodeRunRecord,
  PreviewBackground,
  ProjectPayload,
  ResolvedNode,
  ResolvedPipeline,
  RunRecord,
  StoreEvent,
} from './types';

function createThemeSheet(): CSSStyleSheet | null {
  if (
    typeof CSSStyleSheet === 'undefined' ||
    typeof document === 'undefined' ||
    !('replaceSync' in CSSStyleSheet.prototype)
  ) {
    return null;
  }
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(baseControlsCss);
  if (Array.isArray(document.adoptedStyleSheets)) {
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  }
  return sheet;
}

const themeSheet = createThemeSheet();
registerStandardNodeUis();

const nodeUiApi: ArtflowNodeUiApi = {
  LitElement,
  html,
  svg,
  css,
  nothing,
  themeSheet,
  registerNodeUi,
  registerValueUi,
};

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
  @state() private snapshot: Record<string, ContentPreview> | null = null;
  @state() private activeRunId: string | null = null;
  @state() private selectedNodeId: string | null = null;
  @state() private sidebarTab: 'inspector' | 'history' = 'inspector';
  @state() private sseConnected = false;
  @state() private runningNodes = new Map<string, string>();
  @state() private showHidden = false;
  @state() private layout: ElkLayoutResult | null = null;
  @state() private layoutError: string | null = null;
  private layoutVersion = 0;

  private readonly viewport = new GraphViewport();
  private readonly drafts = new NodeDraftStore(undefined, () => {
    this.runMessage = 'Saved and committed';
    void this.loadAll();
  });
  private unsubscribeDrafts?: () => void;
  private uiBundlesReady: Promise<void>;

  @state() private previewScale: 'fit' | '1x' | '2x' | '4x' | '8x' = 'fit';
  @state() private previewBg: PreviewBackground = 'checker';
  @state() private versionId = '';
  @state() private versionContent?: ContentPreview;
  @state() private versionError = '';
  @state() private pendingRun: RunTarget | null = null;
  @state() private runMessage = '';
  @state() private syncError = '';
  @state() private historyView: 'runs' | 'paid' = 'runs';

  private sse: EventSource | null = null;
  private stale = new Set<string>();
  private previews: Record<string, NodeRunRecord> = {};
  private live: Record<string, NodeRunRecord> = {};
  private refreshId = 0;
  private inspectorCache?: { key: string; el: HTMLElement };
  private assetCache?: { key: string; el: HTMLElement };

  constructor() {
    super();
    this.uiBundlesReady = loadExternalNodeUiBundles(nodeUiApi).then((errs) => {
      if (errs.length > 0 && !this.syncError) {
        this.syncError = errs[0];
      }
    });
  }

  firstUpdated() {
    this.viewport.connect(this.querySelector('.canvas-wrap')!);
  }

  private onKeyDownBound = (e: KeyboardEvent) => {
    if (e.key === 'Escape' && !e.defaultPrevented) {
      this.selectNode(null);
    }
  };

  private onBeforeUnloadBound = (e: BeforeUnloadEvent) => {
    if (this.drafts.hasAnyDirty() || this.drafts.hasAnySaving()) {
      e.preventDefault();
      e.returnValue = true;
    }
  };

  connectedCallback() {
    super.connectedCallback();
    if (this.hasUpdated) this.viewport.connect(this.querySelector('.canvas-wrap')!);
    this.unsubscribeDrafts = this.drafts.subscribe(() => this.requestUpdate());
    window.addEventListener('keydown', this.onKeyDownBound);
    window.addEventListener('beforeunload', this.onBeforeUnloadBound);
    this.connectSse();
  }

  disconnectedCallback() {
    super.disconnectedCallback();
    this.unsubscribeDrafts?.();
    this.unsubscribeDrafts = undefined;
    window.removeEventListener('keydown', this.onKeyDownBound);
    window.removeEventListener('beforeunload', this.onBeforeUnloadBound);
    this.sse?.close();
    this.viewport.disconnect();
  }

  private diskChanged() {
    void this.loadAll();
  }

  private async loadAll() {
    const id = ++this.refreshId;
    await this.uiBundlesReady;
    const read = async (url: string) => {
      const response = await fetch(url, { cache: 'no-store' });
      const data = await response.json();
      if (!response.ok) throw Error(data.error ?? response.statusText);
      return data;
    };
    try {
      const [project, runs, attempts] = await Promise.all([
        read('/api/v1/project'),
        read('/api/v1/runs'),
        read('/api/v1/attempts'),
      ]);
      if (id !== this.refreshId) return;
      this.runs = runs.runs;
      this.attempts = attempts.attempts;
      this.syncError = '';
      this.project = project;
      if (!this.snapshot) {
        if (!project.pipelines[this.selectedPipeline]) {
          this.selectedPipeline = Object.keys(project.pipelines)[0] ?? '';
          this.activeRunId = null;
        }
        if (
          this.selectedNodeId &&
          !project.pipelines[this.selectedPipeline]?.nodes[this.selectedNodeId]
        ) {
          this.selectedNodeId = null;
        }
        void this.drafts.reloadCleanDrafts(this.selectedPipeline);
      }
    } catch (err) {
      if (id === this.refreshId) this.syncError = String(err);
      return;
    }

    const path = window.location.pathname;
    const runMatch = path.match(/^\/runs\/([^/]+)/);
    if (runMatch && !this.activeRunId) {
      const found = this.runs.find((r) => r.run_id.startsWith(runMatch[1]));
      if (found) {
        await this.selectRun(found);
      }
    }
    if (!this.activeRunId && this.runs.length > 0) {
      this.activeRunId =
        this.runs.find((r) => r.pipeline_id === this.selectedPipeline)?.run_id ?? null;
    }

    await this.recomputeLayout();
  }

  private async recomputeLayout(autoFit = false) {
    const pipe = this.activePipelineGraph();
    if (!pipe) {
      this.layout = null;
      return;
    }
    if (!this.snapshot && this.project) {
      const runs = this.runs.filter(
        (r) =>
          r.pipeline_id === this.selectedPipeline &&
          r.provenance.worktree === this.project?.provenance.worktree
      );
      const live = liveOutputs(pipe, runs, this.project.source_keys[this.selectedPipeline] ?? {});
      this.live = live.nodes;
      this.previews = live.previews;
      this.stale = live.stale;
      this.activeRunId = runs[0]?.run_id ?? null;
    } else {
      this.stale = new Set();
      this.previews = {};
    }
    const run = this.activeRun();
    const sizes: Record<string, NodeSize> = {};
    for (const id of pipe.topo_order) {
      const node = pipe.nodes[id];
      sizes[id] = nodeSize(node, this.content(node), !!this.nodePreviewUrl(node, run?.nodes[id]));
    }
    const ver = ++this.layoutVersion;
    try {
      const res = await runElkLayout(pipe, sizes, this.showHidden);
      if (ver !== this.layoutVersion) return;
      this.layout = res;
      this.layoutError = null;
      await this.updateComplete;
      if (ver === this.layoutVersion && this.isConnected) this.viewport.setGraph(res, autoFit);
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
      this.runningNodes = new Map();
      this.diskChanged();
    });
    es.addEventListener('project-changed', () => this.diskChanged());
    es.addEventListener('watch-error', () => {
      this.syncError = 'File watcher stopped';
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
    if (ev.pipeline_id !== this.selectedPipeline) return;
    if (ev.kind === 'node_started' && ev.node_id && ev.run_id) {
      this.runningNodes = new Map(this.runningNodes).set(ev.run_id, ev.node_id);
    } else if (ev.kind === 'node_finished' && ev.run_id) {
      const next = new Map(this.runningNodes);
      next.delete(ev.run_id);
      this.runningNodes = next;
    } else if (
      ev.kind === 'run_finished' ||
      ev.kind === 'run_failed' ||
      ev.kind === 'prep_created' ||
      ev.kind === 'attempt_finalized' ||
      ev.kind === 'pin_updated'
    ) {
      if (ev.kind === 'run_finished' || ev.kind === 'run_failed') {
        const next = new Map(this.runningNodes);
        if (ev.run_id) next.delete(ev.run_id);
        else next.clear();
        this.runningNodes = next;
      }
      void this.loadAll();
    }
  }

  private activeRun(): RunRecord | null {
    if (!this.activeRunId) return null;
    const run = this.runs.find((r) => r.run_id === this.activeRunId);
    if (!run) return null;
    return this.snapshot ? run : { ...run, nodes: this.live };
  }

  private isHistoricalRun(): boolean {
    return this.snapshot !== null;
  }

  private activePipelineGraph(): ResolvedPipeline | null {
    if (this.snapshot) return this.activeRun()?.graph ?? null;
    return this.project?.pipelines[this.selectedPipeline] ?? null;
  }

  private activePreviews(): Record<string, ContentPreview> | undefined {
    if (this.snapshot) return this.snapshot;
    return this.project?.node_previews?.[this.selectedPipeline];
  }

  private async selectRun(run: RunRecord, live = false) {
    this.layout = null;
    this.activeRunId = run.run_id;
    this.selectedPipeline = run.pipeline_id;
    this.selectedNodeId = null;
    this.versionId = '';
    window.history.replaceState({}, '', live ? '/' : `/runs/${run.run_id}`);
    this.snapshot = live ? null : {};
    if (!live) {
      const detail = await fetch(`/api/v1/runs/${encodeURIComponent(run.run_id)}`).then((r) =>
        r.json()
      );
      if (this.activeRunId !== run.run_id || !this.snapshot) return;
      this.snapshot = detail.node_previews ?? {};
    }
    await this.recomputeLayout(true);
  }

  private nodePreviewUrl(node: ResolvedNode, rec: NodeRunRecord | undefined): string | null {
    if (
      !this.snapshot &&
      node.execution_class === 'loader' &&
      node.outputs.some((o) => o.value_type === 'image')
    ) {
      return `/api/v1/pipelines/${encodeURIComponent(this.selectedPipeline)}/nodes/${encodeURIComponent(node.id)}/source-png?v=${this.project?.source_keys[this.selectedPipeline]?.[node.id] ?? ''}`;
    }
    const image = rec?.preview_png_sha256 ?? this.previews[node.id]?.preview_png_sha256;
    if (image) return `/api/v1/blobs/${image}/png`;
    return null;
  }

  private content(node: ResolvedNode): ContentPreview | undefined {
    return this.activePreviews()?.[node.id];
  }

  private hasDirtyOrSavingLineage(pipe: ResolvedPipeline, nodeId: string): boolean {
    const visited = new Set<string>();
    const stack = [nodeId];
    while (stack.length > 0) {
      const cur = stack.pop()!;
      if (visited.has(cur)) continue;
      visited.add(cur);
      if (
        this.drafts.isDirty(this.selectedPipeline, cur) ||
        this.drafts.isSaving(this.selectedPipeline, cur)
      ) {
        return true;
      }
      const node = pipe.nodes[cur];
      if (!node) continue;
      for (const refs of Object.values(node.bindings)) {
        for (const ref of refs) {
          stack.push(ref.node);
        }
      }
    }
    return false;
  }

  private secretAvailable(node: ResolvedNode): boolean {
    if (node.execution_class !== 'provider') return true;
    if (node.secret_name) {
      return (this.project?.available_secrets ?? []).includes(node.secret_name);
    }
    return !!this.project?.paid_enabled;
  }

  private renderWires(layout: ElkLayoutResult, run: RunRecord | null) {
    return html`
      <svg class="wires-svg" width="${layout.width}" height="${layout.height}">
        ${layout.edges.map(({ edge, members, fromPort, toPort, pathD, composed, viaHidden }) => {
          if (!pathD) return nothing;
          const sources = [...viaHidden, ...members.map((e) => e.from_node)];
          const edgeChanged = sources.some(
            (id) =>
              this.stale.has(id) ||
              run?.nodes[id]?.change_reasons.some(
                (reason) => reason.startsWith('changed') || reason.startsWith('upstream changed')
              )
          );
          const failed = sources.some((id) => run?.nodes[id]?.status === 'failed');
          const color = failed
            ? '#ef4444'
            : edgeChanged
              ? '#facc15'
              : socketColor(edge.value_type);
          const isRelated =
            !this.selectedNodeId ||
            members.some(
              (e) => e.from_node === this.selectedNodeId || e.to_node === this.selectedNodeId
            );
          const strokeWidth = this.selectedNodeId && isRelated ? 3.6 : composed ? 3 : 2;
          const strokeOpacity = isRelated ? (edgeChanged ? 0.95 : 0.65) : 0.14;
          const dash = composed ? '1 7' : 'none';
          return svg`<path d="${pathD}" fill="none" stroke="${color}" stroke-width="${strokeWidth}" stroke-opacity="${strokeOpacity}" stroke-dasharray="${dash}" stroke-linecap="round" stroke-linejoin="round">${
            composed
              ? svg`<title>Composed via hidden: ${viaHidden.join(' -> ')}</title>`
              : nothing
          }</path>
          ${[fromPort, toPort].map((p) =>
            p
              ? svg`<circle cx=${p.x} cy=${p.y} r="6" fill=${color} stroke="#121722" stroke-width="2"/>`
              : nothing
          )}`;
        })}
      </svg>
    `;
  }

  private renderCards(
    pipe: ResolvedPipeline,
    layout: ElkLayoutResult,
    run: RunRecord | null,
    swatches: ColorSwatch[]
  ) {
    const running = new Set(this.snapshot ? [] : this.runningNodes.values());
    const historical = this.isHistoricalRun();
    return repeat(
      layout.visibleNodeIds,
      (id) => id,
      (id) => {
        const node = pipe.nodes[id];
        if (!node) return nothing;
        const record = run?.nodes[id];
        const draft = this.drafts.get(this.selectedPipeline, id);
        return html`<graph-node
          .pipelineId=${this.selectedPipeline}
          .node=${node}
          .rect=${layout.nodes[id]}
          .contentPreview=${this.content(node)}
          .imageUrl=${this.nodePreviewUrl(node, record) ?? undefined}
          .drafts=${this.drafts}
          .draft=${draft}
          .draftVersion=${draft?.version ?? 0}
          .draftEditSeq=${draft?.editSeq ?? 0}
          .draftDirty=${!!draft?.dirty}
          .swatches=${swatches}
          .historical=${historical}
          .status=${running.has(id) ? 'running' : (record?.status ?? 'idle')}
          .selected=${this.selectedNodeId === id}
          .stale=${this.stale.has(id) && !!this.previews[id]}
          @select-node=${this.onNodeSelected}
        ></graph-node>`;
      }
    );
  }

  private onNodeSelected(event: CustomEvent<string>) {
    this.selectNode(event.detail);
  }

  private promptFor(node: ResolvedNode) {
    const ref = node.bindings.prompt?.[0];
    const input = ref && this.activePipelineGraph()?.nodes[ref.node];
    const preview = input && this.content(input);
    return preview?.kind === 'text' ? preview.text : undefined;
  }

  private async executeNode(node: ResolvedNode) {
    const pipe = this.activePipelineGraph();
    if (!pipe || this.pendingRun || this.snapshot || this.hasDirtyOrSavingLineage(pipe, node.id)) {
      return;
    }
    const target = { pipeline_id: this.selectedPipeline, node_id: node.id };
    const paid = node.execution_class === 'provider';
    const prompt = this.promptFor(node);
    if (paid && (!this.secretAvailable(node) || prompt === undefined)) return;
    const send: SendRun = async (command) => {
      const res = await fetch('/api/v1/run', {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'X-Artflow-Session':
            document.querySelector<HTMLMetaElement>('meta[name="artflow-session"]')?.content ?? '',
        },
        body: JSON.stringify(command),
      });
      const data = res.headers.get('content-type')?.includes('application/json')
        ? await res.json()
        : { error: await res.text() };
      if (!res.ok) throw Error(data.error ?? 'Could not run this node');
      return data;
    };
    const selected = () =>
      !this.snapshot && sameNode(target, this.selectedPipeline, this.selectedNodeId ?? '');
    this.pendingRun = target;
    this.runMessage = '';
    try {
      const run = await submitRun(
        send,
        target,
        paid ? { model: String(node.params.model ?? ''), prompt: prompt! } : undefined
      );
      if (selected()) {
        this.runMessage =
          run.status === 'succeeded' ? 'Run complete' : (run.nodes[node.id]?.error ?? run.status);
      }
    } catch (error) {
      if (selected()) this.runMessage = String(error);
    } finally {
      this.pendingRun = null;
      await this.loadAll();
    }
  }

  private renderRun(pipe: ResolvedPipeline, node: ResolvedNode) {
    if (this.isHistoricalRun()) return nothing;
    const dirtyLineage = this.hasDirtyOrSavingLineage(pipe, node.id);
    const paid = node.execution_class === 'provider';
    const hasSecret = this.secretAvailable(node);
    const running = Array.from(this.runningNodes.values()).includes(node.id);
    const waiting = sameNode(this.pendingRun, this.selectedPipeline, node.id);
    const disabled =
      !!this.syncError ||
      dirtyLineage ||
      !!this.pendingRun ||
      running ||
      (paid && (!hasSecret || this.promptFor(node) === undefined));
    return html`
      ${dirtyLineage
        ? html`<p class="billing">Save or discard unsaved changes before running this node.</p>`
        : paid
          ? html`<p class="billing">
              ${!hasSecret
                ? `Launch with --secret ${node.secret_name ?? 'provider'}=<file> to enable paid runs.`
                : this.promptFor(node) === undefined
                  ? 'Prompt unavailable. Check the connected text node.'
                  : `Each run sends one billable request (${node.uses}).`}
            </p>`
          : nothing}
      <button class="primary run-node" ?disabled=${disabled} @click=${() => this.executeNode(node)}>
        Run with all stale dependencies
      </button>
      ${running || waiting || this.runMessage
        ? html`<p role="status">
            ${running ? 'Running...' : waiting ? 'Preparing...' : this.runMessage}
          </p>`
        : nothing}
    `;
  }

  private transferMobileFocusIfCanvasHidden() {
    const active = document.activeElement;
    if (!(active instanceof HTMLElement) || !active.closest('.canvas-wrap')) return;
    const wrap = this.querySelector<HTMLElement>('.canvas-wrap');
    if (wrap && wrap.clientWidth > 0) return;
    active.blur();
    const target = this.querySelector<HTMLElement>(
      '.sidebar textarea, .sidebar input:not([type="range"]), .sidebar .cm-content, .sidebar .panel-top button'
    );
    target?.focus();
  }

  private selectNode(id: string | null) {
    if (id === this.selectedNodeId && this.sidebarTab === 'inspector') return;
    this.selectedNodeId = id;
    this.sidebarTab = 'inspector';
    this.runMessage = '';
    this.previewScale = 'fit';
    this.versionId = '';
    void this.updateComplete.then(() => {
      const panel = this.querySelector('.panel-body');
      if (panel) panel.scrollTop = 0;
      if (id) this.transferMobileFocusIfCanvasHidden();
      const n = id && this.layout?.nodes[id];
      if (n) this.viewport.reveal(n);
    });
  }

  private renderSource(
    node: ResolvedNode,
    pipe: ResolvedPipeline,
    rec: NodeRunRecord | undefined,
    swatches: ColorSwatch[]
  ) {
    const content = this.content(node);
    const nodeUi = getNodeUi(node);
    let inspectorEl: HTMLElement | null = null;
    if (nodeUi?.createInspector) {
      const contentKey = content ? JSON.stringify(content) : '';
      const key = `${this.selectedPipeline}::${node.id}::${this.activeRunId ?? 'live'}::${contentKey}`;
      if (this.inspectorCache?.key === key) {
        inspectorEl = this.inspectorCache.el;
      } else {
        const created = nodeUi.createInspector({
          pipelineId: this.selectedPipeline,
          pipe,
          node,
          record: rec,
          content,
          imageUrl: this.nodePreviewUrl(node, rec),
          selectNode: (id) => this.selectNode(id),
        });
        this.inspectorCache = created ? { key, el: created } : undefined;
        inspectorEl = created;
      }
    } else {
      this.inspectorCache = undefined;
    }

    let assetEl: HTMLElement | null = null;
    if (content?.kind === 'asset') {
      const assetUi = getValueUi('asset');
      if (assetUi?.createPreview) {
        const metaKey = rec ? JSON.stringify(rec.outputs) : JSON.stringify(content);
        const key = `${this.selectedPipeline}::${node.id}::${metaKey}`;
        if (this.assetCache?.key === key) {
          assetEl = this.assetCache.el;
        } else {
          const created = assetUi.createPreview({
            pipelineId: this.selectedPipeline,
            node,
            record: rec,
            content,
          });
          this.assetCache = created ? { key, el: created } : undefined;
          assetEl = created;
        }
      }
    } else {
      this.assetCache = undefined;
    }

    if (this.snapshot) {
      return html`${inspectorEl ?? html`<node-value .value=${content}></node-value>`}${assetEl ?? nothing}`;
    }

    const editable = isNodeEditable(node);
    const editor = editable
      ? html`<source-editor
          .pipelineId=${this.selectedPipeline}
          .node=${node}
          .drafts=${this.drafts}
          .swatches=${swatches}
          mode="inspector"
        ></source-editor>`
      : nothing;

    const wrappedEditor = !editable
      ? nothing
      : node.execution_class === 'loader' || nodeUi?.inlineInspector
        ? editor
        : html`<details class="params"><summary>Parameters</summary>${editor}</details>`;

    return html`
      ${inspectorEl ?? (!editable && content && content.kind !== 'asset' ? html`<node-value .value=${content}></node-value>` : nothing)}
      ${assetEl ?? nothing}
      ${wrappedEditor}
    `;
  }

  private async expandVersion(node: ResolvedNode, { run, record }: Version) {
    if (this.versionId === run.run_id) {
      this.versionId = '';
      return;
    }
    this.versionId = run.run_id;
    this.versionContent = undefined;
    this.versionError = '';
    await this.updateComplete;
    const reveal = () => this.querySelector('.version.open')?.scrollIntoView({ block: 'nearest' });
    if (record.preview_png_sha256) {
      reveal();
      return;
    }
    try {
      const response = await fetch('/api/v1/runs/' + encodeURIComponent(run.run_id));
      if (!response.ok) throw Error('Archived version unavailable');
      const data = await response.json();
      let content = data.node_previews?.[node.id];
      if (!content) {
        const output = Object.values(record.outputs).find(
          (out) => out.kind === 'params' || out.kind === 'struct'
        );
        if (output?.json_sha256) {
          const raw = await fetch('/api/v1/blobs/' + output.json_sha256 + '/text');
          if (raw.ok) {
            content = {
              kind: 'yaml',
              text: JSON.stringify(JSON.parse((await raw.json()).text), null, 2),
            };
          }
        }
      }
      if (this.versionId === run.run_id && this.selectedNodeId === node.id) {
        if (content) this.versionContent = content;
        else this.versionError = 'This version has no preview.';
        await this.updateComplete;
        reveal();
      }
    } catch (e) {
      if (this.versionId === run.run_id) this.versionError = String(e);
    }
  }

  private renderVersionDetail(
    node: ResolvedNode,
    record: NodeRunRecord,
    current: string | null,
    bgClass: string,
    bgStyle: string
  ) {
    if (record.preview_png_sha256) {
      const prior = '/api/v1/blobs/' + record.preview_png_sha256 + '/png';
      return html`<image-comparison
        .heading=${node.title}
        .beforeUrl=${prior}
        .afterUrl=${current ?? ''}
        .bgClass=${bgClass}
        .bgStyle=${bgStyle}
        .stale=${this.stale.has(node.id)}
      ></image-comparison>`;
    }
    const previous = this.versionContent;
    const now = this.content(node);
    if (!previous) return html`<p>${this.versionError || 'Loading...'}</p>`;
    if (previous.kind === 'color') {
      return html`<div class="color-history">
        <div style="background:${previous.hex}"><span>${previous.hex}</span></div>
        ${now?.kind === 'color'
          ? html`<div style="background:${now.hex}"><span>${now.hex}</span></div>`
          : nothing}
      </div>`;
    }
    if (previous.kind === 'scalar') {
      return html`<pre class="code-block past-text">${previous.value}</pre>`;
    }
    if (previous.kind === 'asset') {
      return html`<pre class="code-block past-text">${previous.media_type} (${previous.bytes} B)</pre>`;
    }
    const nowText =
      now && (now.kind === 'text' || now.kind === 'yaml' || now.kind === 'error')
        ? now.text
        : undefined;
    return html`<pre class="code-block past-text">${previous.text}</pre>
      ${nowText !== undefined && nowText !== previous.text
        ? html`<details>
            <summary>Changes to current</summary>
            <pre class="edit-diff">${diffLines(previous.text, nowText).map(
              (p) => html`<span class=${p.added ? 'add' : p.removed ? 'del' : ''}>${p.value}</span>`
            )}</pre>
          </details>`
        : nothing}`;
  }

  private renderVersions(
    node: ResolvedNode,
    rec: NodeRunRecord | undefined,
    url: string | null,
    run: RunRecord | null,
    bgClass: string,
    bgStyle: string
  ) {
    const versions = priorVersions(
      this.runs,
      this.selectedPipeline,
      node.id,
      this.previews[node.id] ?? rec,
      this.snapshot ? run?.started_at : undefined
    );
    if (!versions.length) return nothing;
    return html`<section class="section versions">
      <h3>Previous versions</h3>
      ${versions.map((v) => {
        const open = this.versionId === v.run.run_id;
        const when = new Date(v.run.started_at);
        const thumb = v.record.preview_png_sha256;
        return html`<div class="version ${open ? 'open' : ''}">
          <button aria-expanded=${open} @click=${() => this.expandVersion(node, v)}>
            ${thumb
              ? html`<img src="/api/v1/blobs/${thumb}/png" loading="lazy" alt="" />`
              : html`<span class="timeline-dot"></span>`}
            <time title=${when.toLocaleString()}
              >${when.toLocaleDateString(undefined, {
                day: 'numeric',
                month: 'short',
                year: 'numeric',
              })}</time
            >
            <span class="spacer"></span>
            <span class="run-meta">${when.toLocaleTimeString()}</span>
            <svg width="15" height="15" stroke="currentColor" fill="none" viewBox="0 0 16 16">
              <path d="m5 3 5 5-5 5" />
            </svg>
          </button>
          ${open ? this.renderVersionDetail(node, v.record, url, bgClass, bgStyle) : nothing}
        </div>`;
      })}
    </section>`;
  }

  private renderInspector(
    pipe: ResolvedPipeline | null,
    run: RunRecord | null,
    swatches: ColorSwatch[]
  ) {
    if (!pipe) return html`<div class="section">No pipeline loaded.</div>`;
    const node = this.selectedNodeId ? pipe.nodes[this.selectedNodeId] : null;
    if (!node) return nothing;
    const rec = run?.nodes[node.id];
    const previewUrl = this.nodePreviewUrl(node, rec);
    const stale = this.stale.has(node.id) && this.previews[node.id];
    const { cls: bgClass, style: bgStyle } = resolvePreviewBg(this.previewBg, swatches);
    const imgStyle =
      this.previewScale === 'fit'
        ? 'max-width:100%; max-height:min(340px,36dvh); object-fit:contain;'
        : `zoom:${parseInt(this.previewScale, 10)}; image-rendering:pixelated;`;
    return html`
      <div class="section">
        ${node.execution_class !== 'provider'
          ? this.renderSource(node, pipe, rec, swatches)
          : nothing}
        ${previewUrl
          ? html`
              <div
                title=${stale ? 'Last rendered image. Inputs have changed.' : nothing}
                class="preview-box ${bgClass} ${stale ? 'stale' : ''}"
                style=${bgStyle}
              >
                <img src="${previewUrl}" style="${imgStyle}" alt="${node.title}" />
              </div>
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
                <span class="spacer"></span>
                ${(['checker', 'dark', 'light'] as const).map(
                  (bg) => html`
                    <button
                      title="${bg} background"
                      aria-label="${bg} background"
                      class="bg-choice bg-${bg} ${this.previewBg === bg ? 'active' : ''}"
                      @click=${() => (this.previewBg = bg)}
                    ></button>
                  `
                )}
                ${swatches.length > 0
                  ? html`<span class="bg-divider"></span>${swatches.map((s) => {
                      const active =
                        typeof this.previewBg === 'object' && this.previewBg.node === s.id;
                      return html`<button
                        title="${s.label} (${s.hex})"
                        aria-label="${s.label} background"
                        class="bg-choice ${active ? 'active' : ''}"
                        style="background:${s.hex}"
                        @click=${() => (this.previewBg = { node: s.id })}
                      ></button>`;
                    })}`
                  : nothing}
              </div>
            `
          : nothing}
        ${node.execution_class === 'provider'
          ? keyed(
              node.id,
              html`
                <details class="params computed">
                  <summary>Computed prompt</summary>
                  <pre class="node-content text">
${this.promptFor(node) ?? 'No recorded prompt'}</pre
                  >
                </details>
                ${this.renderSource(node, pipe, rec, swatches)}
              `
            )
          : nothing}
        ${this.renderRun(pipe, node)}
      </div>

      ${rec?.diagnostics.length
        ? html`
            <div class="section">
              <h3>Diagnostics</h3>
              ${rec.diagnostics.map(
                (d) => html`
                  <div style="margin-bottom:6px;">
                    <span
                      >${d.code === 'PAID_UNPINNED'
                        ? 'No pinned result for these inputs.'
                        : d.message}</span
                    >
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
      ${this.renderVersions(node, rec, previewUrl, run, bgClass, bgStyle)}
      <details class="section">
        <summary>Metadata</summary>
        ${rec
          ? html`<span class="status-chip ${rec.status}">${rec.status.replace('_', ' ')}</span>`
          : nothing}
        <p>${node.uses} ${rec ? `· ${rec.elapsed_ms} ms` : ''}</p>
        <pre class="code-block">
${JSON.stringify(
          { parameters: node.params, metrics: rec?.metrics, changes: rec?.change_reasons },
          null,
          2
        )}</pre
        >
      </details>
    `;
  }

  private renderHistory() {
    const pins = this.project?.lockfiles[this.selectedPipeline]?.pins ?? {};
    const pinnedAttemptIds = new Set(Object.values(pins).map((p) => p.attempt_id));

    return html`
      <div class="history-tabs">
        <button
          class=${this.historyView === 'runs' ? 'active' : ''}
          @click=${() => (this.historyView = 'runs')}
        >
          Runs
        </button>
        <button
          class=${this.historyView === 'paid' ? 'active' : ''}
          @click=${() => (this.historyView = 'paid')}
        >
          Paid attempts
        </button>
      </div>
      ${this.historyView === 'runs'
        ? html`<div>
            ${this.runs.length === 0
              ? html`<div style="color:var(--muted);">
                  No runs recorded yet. Run <code>artflow build</code>.
                </div>`
              : this.runs.map(
                  (r) => html`
                    <button
                      class="run-item ${this.activeRunId === r.run_id ? 'active' : ''}"
                      @click=${() => this.selectRun(r)}
                    >
                      <div class="run-item-row">
                        <strong
                          >${r.graph.nodes[
                            r.graph.targets[r.target]?.node ?? r.target.replace(/^node:/, '')
                          ]?.title ?? r.target}</strong
                        >
                        <span class="status-chip ${r.status}">${r.status}</span>
                      </div>
                      <div class="run-meta">${new Date(r.started_at).toLocaleString()}</div>
                    </button>
                  `
                )}
          </div>`
        : html`<div>
            ${this.attempts.length === 0
              ? html`<div style="color:var(--muted);">No paid dispatches archived.</div>`
              : this.attempts.map(
                  (a) => html`
                    <div class="run-item">
                      <div class="run-item-row">
                        <strong>${a.target}</strong>
                        <span>
                          ${pinnedAttemptIds.has(a.attempt_id)
                            ? html`<span class="status-chip pinned_replay">PINNED</span>`
                            : nothing}
                          <span
                            class="status-chip ${a.outcome === 'succeeded'
                              ? 'succeeded'
                              : 'blocked'}"
                          >
                            ${a.outcome}
                          </span>
                        </span>
                      </div>
                      <div class="run-meta">
                        ${new Date(a.dispatched_at).toLocaleString()} / ${a.model}
                      </div>
                      ${a.output_png_sha256
                        ? html`
                            <div class="node-thumb-wrap" style="margin:6px 0 0; height:96px;">
                              <img
                                class="node-thumb"
                                src="/api/v1/blobs/${a.output_png_sha256}/png"
                                alt="${a.target}"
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
          </div>`}
    `;
  }

  render() {
    const pipe = this.activePipelineGraph();
    const run = this.activeRun();
    const historical = this.isHistoricalRun();
    const layout = this.layout;
    const swatches = pipelineColors(
      pipe,
      this.activePreviews(),
      historical ? undefined : this.drafts
    );
    const selected = this.selectedNodeId ? pipe?.nodes[this.selectedNodeId] : null;
    const selectedContent = selected ? this.content(selected) : undefined;
    const selectedNodeUi = selected ? getNodeUi(selected) : undefined;
    const studio =
      !!selected &&
      !historical &&
      (!!selectedNodeUi?.wideInspector ||
        (selected.execution_class === 'loader' &&
          selectedContent?.kind === 'color' &&
          !!getValueUi('color')?.wideInspector));
    const dirtyCount = this.drafts.dirtyNodesFor(this.selectedPipeline).length;

    return html`
      <div class="app">
        <header class="topbar">
          <span class="brand"><img src="/artflow.svg" width="26" height="26" alt="" />Artflow</span>

          ${this.project
            ? html`
                <select
                  aria-label="Pipeline"
                  .value=${this.selectedPipeline}
                  @change=${(e: Event) => {
                    this.runningNodes = new Map();
                    this.runMessage = '';
                    this.selectedPipeline = (e.target as HTMLSelectElement).value;
                    const match = this.runs.find((r) => r.pipeline_id === this.selectedPipeline);
                    this.activeRunId = match?.run_id ?? null;
                    this.snapshot = null;
                    window.history.replaceState({}, '', '/');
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
          ${historical
            ? html`
                <span class="pill historical"
                  >Viewing ${new Date(run!.started_at).toLocaleString()}</span
                >
                <button
                  @click=${() => {
                    const latest = this.runs.find((r) => r.pipeline_id === this.selectedPipeline);
                    if (latest) void this.selectRun(latest, true);
                  }}
                >
                  Back to live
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
                  if (
                    !this.showHidden &&
                    this.selectedNodeId &&
                    pipe?.nodes[this.selectedNodeId]?.hidden
                  ) {
                    this.selectedNodeId = null;
                  }
                  void this.recomputeLayout(true);
                }}
              >
                ${this.showHidden
                  ? html`<svg
                      width="15"
                      height="15"
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="2"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                    >
                      <path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7Z" />
                      <circle cx="12" cy="12" r="3" />
                    </svg>`
                  : html`<svg
                      width="15"
                      height="15"
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="2"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                    >
                      <path d="M9.88 9.88a3 3 0 1 0 4.24 4.24" />
                      <path
                        d="M10.73 5.08A10.43 10.43 0 0 1 12 5c7 0 10 7 10 7a13.16 13.16 0 0 1-1.67 2.68"
                      />
                      <path
                        d="M6.61 6.61A13.526 13.526 0 0 0 2 12s3 7 10 7a9.74 9.74 0 0 0 5.39-1.61"
                      />
                      <line x1="2" x2="22" y1="2" y2="22" />
                    </svg>`}
                <span>${this.showHidden ? `Showing ${hiddenCount}` : `${hiddenCount} hidden`}</span>
              </button>
            `;
          })()}
          ${this.syncError
            ? html`<span class="sync-warning" role="alert" title=${this.syncError}
                >${this.syncError}</span
              >`
            : dirtyCount > 0
              ? html`<span class="sync-warning" role="status"
                  >${dirtyCount} unsaved ${dirtyCount === 1 ? 'draft' : 'drafts'}</span
                >`
              : nothing}
          ${!this.sseConnected ? html`<span>Reconnecting...</span>` : nothing}
          <button
            @click=${() => {
              this.selectedNodeId = null;
              this.sidebarTab = this.sidebarTab === 'history' ? 'inspector' : 'history';
              if (this.sidebarTab === 'history') {
                void this.updateComplete.then(() => this.transferMobileFocusIfCanvasHidden());
              }
            }}
          >
            <svg
              width="16"
              height="16"
              fill="none"
              viewBox="0 0 24 24"
              stroke="currentColor"
              stroke-width="1.7"
            >
              <path d="M3 11a9 9 0 1 1 2 7M3 4v7h6m3-5v6l4 2" /></svg
            >History
          </button>
        </header>

        <div
          class="workspace ${studio ? 'with-studio' : ''} ${this.selectedNodeId ||
          this.sidebarTab === 'history'
            ? 'has-panel'
            : ''}"
        >
          <div
            class="canvas-wrap"
            @pointerdown=${this.viewport.pointerDown}
            @pointermove=${this.viewport.pointerMove}
            @pointerup=${(event: PointerEvent) => {
              if (this.viewport.pointerUp(event)) this.selectNode(null);
            }}
            @pointercancel=${this.viewport.endDrag}
            @lostpointercapture=${this.viewport.endDrag}
            @wheel=${this.viewport.wheel}
          >
            <div class="canvas-stage">
              ${pipe && layout
                ? html`
                    ${layout.groups.map(
                      (g) => html`
                        <div
                          class="group-frame"
                          style="left:${g.x}px; top:${g.y}px; width:${g.w}px; height:${g.h}px; border-color:${hexToRgba(g.color, 0.29)}; background:${hexToRgba(g.color, 0.04)};"
                        >
                          <div class="group-label" style="color:${g.color};">${g.title}</div>
                        </div>
                      `
                    )}
                    ${this.renderWires(layout, run)}
                    ${this.renderCards(pipe, layout, run, swatches)}
                  `
                : nothing}
            </div>
            ${pipe && layout
              ? nothing
              : this.layoutError
                ? html`<div style="padding:32px; color:#fca5a5;">
                    Layout error: ${this.layoutError}
                  </div>`
                : html`<div style="padding:32px; color:var(--muted);">Loading pipeline...</div>`}

            <div class="canvas-hud">
              <button @click=${this.viewport.fit} title="Fit graph">
                <svg
                  width="14"
                  height="14"
                  viewBox="0 0 16 16"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.6"
                >
                  <path d="M1 6V1h5m4 0h5v5m0 4v5h-5m-4 0H1v-5" /></svg
                >Fit
              </button>
              <button
                class="step"
                aria-label="Zoom out"
                @click=${() => this.viewport.zoomCenter(1 / 1.18)}
              >
                &minus;
              </button>
              <button
                class="zoom-level"
                title="Actual size"
                @click=${() => this.viewport.zoomCenter()}
              ></button>
              <button
                class="step"
                aria-label="Zoom in"
                @click=${() => this.viewport.zoomCenter(1.18)}
              >
                +
              </button>
            </div>
          </div>

          <aside class="sidebar">
            <div class="panel-top">
              <strong>${this.sidebarTab === 'history' ? 'History' : selected && selected.title}</strong>
              <button aria-label="Close panel" @click=${() => this.selectNode(null)}>&times;</button>
            </div>
            <div class="panel-body">
              ${this.sidebarTab === 'inspector'
                ? this.renderInspector(pipe, run, swatches)
                : this.renderHistory()}
            </div>
          </aside>
        </div>
      </div>
    `;
  }
}
