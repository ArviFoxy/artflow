import { backgrounds, panImage, showDimensions } from './image-comparison';
import { attemptCost } from './cost';
import { generationIdentity, generationUsage } from './generation';
import { recordedAttempt } from './history';
import './run-history';
import { draftActions } from './draft-actions';
import './source-editor';
import { repeat } from 'lit/directives/repeat.js';
import { keyed } from 'lit/directives/keyed.js';
import { diffLines } from 'diff';
import { LitElement, css, html, nothing, svg } from 'lit';
import { customElement, state } from 'lit/decorators.js';
import { initArtflowTheme } from './theme';
import { nodeSize, socketColor } from './graph-node';
import { GraphViewport } from './viewport';
import { submitRun, sameNode, type RunTarget, type SendRun } from './execution';
import { liveOutputs, priorVersions, type Version } from './live';
import { runElkLayout, type ElkLayoutResult, type NodeSize } from './layout';
import { isNodeEditable, NodeDraftStore } from './drafts';
import {
  cardStatus,
  getNodeUi,
  getValueUi,
  loadExternalNodeUiBundles,
  pipelineColors,
  registerNodeUi,
  registerValueUi,
  resolvePreviewBg,
  type ArtflowNodeUiApi,
} from './node-ui';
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
  SpendSummary,
  StoreEvent,
} from './types';

const themeSheet = initArtflowTheme();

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

function recordedChange(record?: NodeRunRecord) {
  return record?.change_reasons.some(reason =>
    reason.startsWith('changed') || reason.startsWith('upstream changed') || reason === 'NODE CODE CHANGED'
  ) ?? false;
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
  @state() private spend?: SpendSummary;
  @state() private snapshot: Record<string, ContentPreview> | null = null;
  @state() private activeRunId: string | null = null;
  @state() private selectedNodeId: string | null = null;
  @state() private sidebarTab: 'inspector' | 'history' = 'inspector';
  @state() private sseConnected = false;
  @state() private runningNodes = new Map<string, RunTarget>();
  @state() private showHidden = false;
  @state() private layout: ElkLayoutResult | null = null;
  @state() private layoutError: string | null = null;
  private layoutVersion = 0;

  private readonly viewport = new GraphViewport();
  private readonly drafts = new NodeDraftStore(undefined, (pipeline, id) => {
    const title = this.project?.pipelines[pipeline]?.nodes[id]?.title ?? id;
    this.notice = `${title} saved and committed`;
    clearTimeout(this.noticeTimer);
    this.noticeTimer = window.setTimeout(() => (this.notice = ''), 3500);
    this.diskChanged();
  });
  private unsubscribeDrafts?: () => void;
  private uiBundlesReady: Promise<void>;

  @state() private previewScale: 'fit' | '1x' | '2x' | '4x' | '8x' = 'fit';
  @state() private previewBg: PreviewBackground = 'checker';
  @state() private versionId = '';
  @state() private versionContent?: ContentPreview;
  @state() private versionError = '';
  @state() private pendingRun: RunTarget | null = null;
  @state() private runFeedback?: { error?: string };
  @state() private dispatching = false;
  @state() private syncError = '';
  @state() private attemptId = '';
  @state() private snapshotError = '';
  @state() private notice = '';
  @state() private elapsed = 0;
  private timer?: number;
  private noticeTimer?: number;
  private refreshTimer?: number;
  private submitting = false;
  private layoutKey = '';
  private snapshotRequest = 0;
  private returnFocus?: HTMLElement;
  private readonly started = new Map<string, number>();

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
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || this.querySelector('dialog[open], :popover-open')) return;
    if (e.key === 'Escape') {
      this.selectNode(null);
      return;
    }
    if (e.composedPath().some(el => el instanceof HTMLElement &&
      (el.matches('input, select, textarea') || el.isContentEditable))) return;
    if (e.key === ' ' && (e.target as Element).closest('.sidebar')) return;
    if (e.key === ' ') {
      if (!e.repeat) this.viewport.panKey(true);
      if (!(e.target as Element).closest('button')) e.preventDefault();
      return;
    }
    switch (e.key.toLowerCase()) {
      case 'f': this.viewport.fit(); break;
      case '0': this.viewport.zoomCenter(); break;
      case '+': case '=': this.viewport.zoomCenter(1.18); break;
      case '-': this.viewport.zoomCenter(1 / 1.18); break;
      default: return;
    }
    e.preventDefault();
  };

  private releasePan = (e: KeyboardEvent | Event) => {
    if (!(e instanceof KeyboardEvent) || e.key === ' ') {
      if (this.viewport.panKey(false)) e.preventDefault();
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
    window.addEventListener('keyup', this.releasePan);
    window.addEventListener('blur', this.releasePan);
    window.addEventListener('beforeunload', this.onBeforeUnloadBound);
    this.connectSse();
  }

  disconnectedCallback() {
    super.disconnectedCallback();
    this.unsubscribeDrafts?.();
    this.unsubscribeDrafts = undefined;
    window.removeEventListener('keydown', this.onKeyDownBound);
    window.removeEventListener('keyup', this.releasePan);
    window.removeEventListener('blur', this.releasePan);
    clearInterval(this.timer);
    clearTimeout(this.refreshTimer);
    clearTimeout(this.noticeTimer);
    window.removeEventListener('beforeunload', this.onBeforeUnloadBound);
    this.sse?.close();
    this.viewport.disconnect();
  }

  private diskChanged() {
    // A paid click produces separate preparation, dispatch and watcher events.
    // Keep the action disabled until the pending receipt and outcome are reconciled.
    if (this.submitting) return;
    clearTimeout(this.refreshTimer);
    this.refreshTimer = window.setTimeout(async () => {
      const completed = this.pendingRun;
      await this.loadAll();
      if (completed) {
        this.started.delete('pending');
        this.pendingRun = null;
      }
    }, this.project ? 120 : 0);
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
      this.spend = attempts.spend_summary;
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
      }
      void this.drafts.reloadCleanDrafts();
    } catch (err) {
      if (id === this.refreshId) this.syncError = String(err);
      return;
    }

    const path = window.location.pathname;
    const attemptMatch = path.match(/^\/attempts\/([^/]+)/);
    if (attemptMatch && !this.attemptId) {
      const attempt = this.attempts.find(a => a.attempt_id === attemptMatch[1]);
      if (attempt) {
        if (this.project?.pipelines[attempt.pipeline_id]) this.selectedPipeline = attempt.pipeline_id;
        this.showHistory(attempt.attempt_id);
      }
    }
    const runMatch = path.match(/^\/runs\/([^/]+)/);
    if (runMatch && !this.activeRunId) {
      const found = this.runs.find((r) => r.run_id.startsWith(runMatch[1]));
      if (found) return this.selectRun(found);
      this.snapshot = {};
      this.snapshotError = 'Could not find this run.';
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
    const geometry = pipe.topo_order.map(id => {
      const { group, hidden, inputs, outputs } = pipe.nodes[id];
      return [id, group, hidden, inputs, outputs, sizes[id]];
    });
    const key = JSON.stringify([geometry, pipe.edges, pipe.groups, this.showHidden]);
    const ver = ++this.layoutVersion;
    this.requestUpdate();
    if (this.layout && key === this.layoutKey) {
      if (autoFit) this.viewport.fit();
      return;
    }
    try {
      const res = await runElkLayout(pipe, sizes, this.showHidden);
      if (ver !== this.layoutVersion) return;
      this.layout = res;
      this.layoutKey = key;
      this.layoutError = null;
      await this.updateComplete;
      if (ver === this.layoutVersion && this.isConnected) {
        this.viewport.select(this.selectedNodeId ? res.nodes[this.selectedNodeId] : undefined);
        this.viewport.setGraph(res, autoFit);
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
      this.runningNodes = new Map();
      for (const id of this.started.keys()) {
        if (id !== 'pending') this.started.delete(id);
      }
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
    if (ev.kind === 'node_started' && ev.node_id && ev.run_id) {
      this.started.set(ev.run_id, Date.now());
      this.runningNodes = new Map(this.runningNodes).set(ev.run_id, {
        pipeline_id: ev.pipeline_id, node_id: ev.node_id,
      });
    } else if (ev.kind === 'node_finished' && ev.run_id) {
      const next = new Map(this.runningNodes);
      next.delete(ev.run_id);
      this.started.delete(ev.run_id);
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
        if (ev.run_id) {
          next.delete(ev.run_id);
          this.started.delete(ev.run_id);
        } else {
          next.clear();
          this.started.clear();
        }
        this.runningNodes = next;
      }
      this.diskChanged();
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
    if (this.snapshot) return this.snapshotError ? null : this.activeRun()?.graph ?? null;
    return this.project?.pipelines[this.selectedPipeline] ?? null;
  }

  private activePreviews(): Record<string, ContentPreview> | undefined {
    if (this.snapshot) return this.snapshot;
    return this.project?.node_previews?.[this.selectedPipeline];
  }

  private async selectLive(pipeline = this.selectedPipeline) {
    this.snapshotRequest++;
    this.snapshot = null;
    this.snapshotError = '';
    this.selectedPipeline = this.project?.pipelines[pipeline]
      ? pipeline : Object.keys(this.project?.pipelines ?? {})[0] ?? '';
    this.selectedNodeId = null;
    this.sidebarTab = 'inspector';
    this.viewport.select();
    this.activeRunId = null;
    this.runFeedback = undefined;
    this.versionId = '';
    this.layout = null;
    window.history.replaceState({}, '', '/');
    await Promise.all([this.drafts.reloadCleanDrafts(this.selectedPipeline), this.recomputeLayout(true)]);
  }

  private async selectRun(run: RunRecord) {
    const request = ++this.snapshotRequest;
    this.layoutVersion++;
    this.layout = null;
    this.viewport.select();
    this.activeRunId = run.run_id;
    this.attemptId = '';
    this.selectedPipeline = run.pipeline_id;
    this.selectedNodeId = null;
    this.versionId = '';
    this.snapshotError = '';
    window.history.replaceState({}, '', `/runs/${run.run_id}`);
    this.snapshot = {};
    this.previews = {};
    this.stale = new Set();
    try {
      const response = await fetch(`/api/v1/runs/${encodeURIComponent(run.run_id)}`);
      if (!response.ok) throw Error(response.statusText);
      const detail = await response.json();
      if (request !== this.snapshotRequest) return;
      if (detail.run_id !== run.run_id || !detail.node_previews) throw Error('Incomplete snapshot');
      this.snapshot = detail.node_previews;
      await this.recomputeLayout(true);
    } catch {
      if (request === this.snapshotRequest) this.snapshotError = 'Could not load this run.';
    }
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

  private lineage(pipe: ResolvedPipeline, nodeId: string) {
    const visited = new Set<string>();
    const stack = [nodeId];
    while (stack.length > 0) {
      const cur = stack.pop()!;
      if (visited.has(cur)) continue;
      visited.add(cur);
      const node = pipe.nodes[cur];
      if (!node) continue;
      for (const refs of Object.values(node.bindings)) {
        for (const ref of refs) {
          stack.push(ref.node);
        }
      }
    }
    const dirty = [...visited].filter(id => this.drafts.isDirty(pipe.id, id));
    const pins = Object.values(this.project?.lockfiles[pipe.id]?.pins ?? {});
    const missing = [...visited].filter(id => {
      if (id === nodeId || pipe.nodes[id]?.execution_class !== 'provider') return false;
      const current = this.live[id];
      if (current?.preview_png_sha256 || (this.previews[id] && !this.stale.has(id))) return false;
      return !pins.some(pin => pin.node === id &&
        (!current?.request_digest || pin.request_digest === current.request_digest));
    });
    return { dirty, missing };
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
          const stale = sources.some(id => this.stale.has(id) && this.previews[id]);
          const edgeChanged = stale || sources.some(id => recordedChange(run?.nodes[id]));
          const failed = sources.some((id) => run?.nodes[id]?.status === 'failed');
          const color = failed ? '#ef4444'
            : stale ? 'var(--stale)'
            : edgeChanged ? '#a4acff'
            : socketColor(edge.value_type);
          const isRelated =
            !this.selectedNodeId ||
            members.some(
              (e) => e.from_node === this.selectedNodeId || e.to_node === this.selectedNodeId
            );
          const strokeWidth = this.selectedNodeId && isRelated ? 2.5 : composed ? 2 : 1.5;
          const strokeOpacity = isRelated ? (edgeChanged ? 0.95 : 0.65) : 0.24;
          const dash = composed ? '1 7' : 'none';
          const connections = members.map(e =>
            `${e.from_node}.${e.from_socket} → ${e.to_node}.${e.to_socket}`).join('\n');
          const description = composed ? `${connections}\nVia hidden nodes · ${viaHidden.join(', ')}` : connections;
          return svg`<path d="${pathD}" fill="none" stroke="${color}" vector-effect="non-scaling-stroke"
            stroke-width="${strokeWidth}" stroke-opacity="${strokeOpacity}" stroke-dasharray="${dash}"
            stroke-linecap="round" stroke-linejoin="round"></path>
          <path d=${pathD} fill="none" vector-effect="non-scaling-stroke" stroke="transparent"
            stroke-width="12" pointer-events="stroke" aria-label=${description}><title>${description}</title></path>
          ${[fromPort, toPort].map((p) =>
            p
              ? svg`<circle cx=${p.x} cy=${p.y} r="6" fill=${color} stroke="#121722" stroke-width="2" pointer-events="all"><title>${description}</title></circle>`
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
    const running = new Set(this.snapshot ? [] : [...this.runningNodes.values()]
      .filter(target => target.pipeline_id === this.selectedPipeline).map(target => target.node_id));
    const historical = this.isHistoricalRun();
    if (!historical && this.pendingRun?.pipeline_id === pipe.id) {
      running.add(this.pendingRun.node_id);
    }
    return repeat(
      layout.visibleNodeIds,
      (id) => id,
      (id) => {
        const node = pipe.nodes[id];
        if (!node) return nothing;
        const record = run?.nodes[id];
        const draft = historical ? undefined : this.drafts.get(this.selectedPipeline, id);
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
          .changed=${historical && recordedChange(record)}
          .status=${running.has(id) ? 'running' : cardStatus(record, this.nodeAttempt(node, run))}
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
    if (!pipe || this.pendingRun || this.snapshot || this.syncError) return;
    const { dirty, missing } = this.lineage(pipe, node.id);
    if (dirty.length || missing.length) return;
    const target = { pipeline_id: this.selectedPipeline, node_id: node.id };
    const paid = node.execution_class === 'provider';
    const prompt = this.promptFor(node);
    if (paid && (!this.secretAvailable(node) || prompt === undefined)) return;
    if (paid && this.lastAttempt(node)?.outcome === 'dispatched') return;
    this.dispatching = false;
    const send: SendRun = async (command) => {
      if (command.prep_id) this.dispatching = true;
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
    clearTimeout(this.refreshTimer);
    this.submitting = true;
    this.elapsed = 0;
    this.started.set('pending', Date.now());
    this.pendingRun = target;
    this.runFeedback = undefined;
    try {
      const run = await submitRun(
        send,
        target,
        paid ? { model: String(node.params.model ?? ''), prompt: prompt! } : undefined
      );
      if (selected()) {
        this.runFeedback = run.status === 'succeeded'
          ? {} : { error: run.nodes[node.id]?.error ?? run.status };
      }
    } catch (error) {
      if (selected()) this.runFeedback = { error: String(error) };
    } finally {
      this.submitting = false;
      this.diskChanged();
    }
  }

  private lastAttempt(node: ResolvedNode) {
    return this.attempts.find(a => a.pipeline_id === this.selectedPipeline && a.node_id === node.id);
  }

  private nodeAttempt(node: ResolvedNode, run: RunRecord | null) {
    if (node.execution_class !== 'provider') return undefined;
    return this.snapshot && run ? recordedAttempt(this.attempts, run, node.id) : this.lastAttempt(node);
  }

  private renderRun(pipe: ResolvedPipeline, node: ResolvedNode, attempt?: AttemptRecord) {
    if (this.snapshot) return nothing;
    const { dirty, missing } = this.lineage(pipe, node.id);
    const paid = node.execution_class === 'provider';
    const hasSecret = this.secretAvailable(node);
    const running = [...this.runningNodes.values()].some(target => sameNode(target, pipe.id, node.id));
    const waiting = sameNode(this.pendingRun, pipe.id, node.id);
    const busy = waiting || running;
    const unknown = attempt?.outcome === 'unknown';
    const pending = attempt?.outcome === 'dispatched';
    const noPrompt = paid && this.promptFor(node) === undefined;
    const disabled = !!this.syncError || dirty.length > 0 || missing.length > 0 || pending ||
      !!this.pendingRun || running || !hasSecret || noPrompt;
    const action = !paid ? 'Run node' : unknown ? 'Send another request'
      : this.previews[node.id] ? 'Generate again' : 'Generate';
    const progress = !paid ? 'Running' : waiting && !this.dispatching ? 'Preparing' : 'Generating';
    const success = attempt?.outcome === 'succeeded';
    const showResult = !busy && !unknown && !pending && (this.runFeedback || success);
    const blocker = (id: string) => html`<button class="link" @click=${() => this.jump(pipe.id, id)}>
      ${pipe.nodes[id].title}<span aria-hidden="true">↗</span>
    </button>`;
    return html`<div class="run-action ${paid ? 'ai-action' : 'local-action'}">
      ${paid ? generationIdentity(node, this.project?.node_cost_estimates?.[pipe.id]?.[node.id]) : nothing}
      ${!busy && (unknown || pending) ? html`<div class="paid-warning" role="alert">
        <strong>${unknown ? 'Request outcome unknown' : 'Awaiting confirmation'}</strong>
        <p>The provider may have billed this request. ${unknown
          ? 'Sending another could incur a second charge.' : 'Wait for confirmation before sending another.'}</p>
        <button class="link" @click=${() => this.showHistory(attempt.attempt_id)}>View in history</button>
      </div>` : nothing}
      ${dirty.length ? html`<div class="run-blocker">Save or discard unsaved changes
        <div>${dirty.map(blocker)}</div>
      </div>` : nothing}
      ${missing.length ? html`<div class="run-blocker">Generate the missing input first
        <div>${missing.map(blocker)}</div>
      </div>` : nothing}
      ${!hasSecret ? html`<div class="run-blocker">
        <strong>API key required</strong>
        <div>Start the viewer with <code>--secret ${node.secret_name ?? 'provider'}=&lt;file&gt;</code></div>
      </div>` : noPrompt ? html`<div class="run-blocker">Prompt unavailable. Check the connected text node.</div>` : nothing}
      <div class="run-controls">
        ${paid ? html`<span>Billable request</span>` : html`<span>Runs locally</span>`}
        <button class="primary run-node ${unknown ? 'resend' : ''}" ?disabled=${disabled}
          aria-describedby=${paid ? 'generation-info' : nothing}
          @click=${() => this.executeNode(node)}>
          ${busy ? html`<span class="running-dot"></span>` : paid ? html`
            <svg aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="currentColor">
              <path d="M10 3Q11.5 12 20 13Q11.5 14 10 23Q8.5 14 0 13Q8.5 12 10 3M19 0Q20 4 24 5Q20 6 19 10Q18 6 14 5Q18 4 19 0"/>
            </svg>` : html`<svg aria-hidden="true" width="14" height="14" viewBox="0 0 16 16" fill="currentColor">
              <path d="M3 2Q3 1 4 1.5L14 7.5Q15 8 14 8.5L4 14.5Q3 15 3 14Z"/>
            </svg>`}
          ${busy ? `${progress}… ${this.elapsed}s` : action}
        </button>
      </div>
      ${showResult ? html`<div role="status" class="run-result ${this.runFeedback?.error ? 'error' : ''}">
        ${this.runFeedback?.error || (success ? html`
          <span>${this.runFeedback ? 'Generation complete' : 'Last generation'}</span>
          <strong>${attemptCost(attempt)}</strong>`
          : 'Run complete')}
      </div>` : nothing}
    </div>`;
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
    if (id) {
      this.returnFocus = this.querySelector<HTMLElement>(`[data-node="${CSS.escape(id)}"] .node-activate`) ?? undefined;
    }
    if (window.location.pathname.startsWith('/attempts/')) window.history.replaceState({}, '', '/');
    this.selectedNodeId = id;
    this.sidebarTab = 'inspector';
    this.runFeedback = undefined;
    this.previewScale = 'fit';
    this.versionId = '';
    void this.updateComplete.then(() => {
      const panel = this.querySelector('.panel-body');
      if (panel) panel.scrollTop = 0;
      if (id) this.transferMobileFocusIfCanvasHidden();
      this.viewport.select(id ? this.layout?.nodes[id] : undefined);
      if (!id) this.returnFocus?.focus({ preventScroll: true });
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
    version: Version,
    current: string | null,
    bgClass: string,
    bgStyle: string
  ) {
    const { record } = version;
    if (record.preview_png_sha256) {
      const currentRecord = this.snapshot ? this.activeRun()?.nodes[node.id] : this.previews[node.id] ?? this.live[node.id];
      const currentRun = this.runs.find(r => r.pipeline_id === this.selectedPipeline &&
        currentRecord && r.nodes[node.id] === currentRecord);
      const prior = '/api/v1/blobs/' + record.preview_png_sha256 + '/png';
      return html`<image-comparison
        .heading=${node.title}
        .beforeDate=${version.run.started_at}
        .afterDate=${currentRun?.started_at ?? ''}
        .historical=${!!this.snapshot}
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
          ${open ? this.renderVersionDetail(node, v, url, bgClass, bgStyle) : nothing}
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
    const attempt = this.nodeAttempt(node, run);
    const status = cardStatus(rec, attempt);
    const previewUrl = this.nodePreviewUrl(node, rec);
    const stale = this.stale.has(node.id) && this.previews[node.id];
    const { cls: bgClass, style: bgStyle } = resolvePreviewBg(this.previewBg, swatches);
    const imgStyle =
      this.previewScale === 'fit'
        ? 'max-width:100%; max-height:min(340px,36dvh); object-fit:contain;'
        : `zoom:${parseInt(this.previewScale, 10)}; image-rendering:pixelated;`;
    return html`
      <div class="section">
        ${this.snapshot && !rec ? html`<p class="unexecuted-note">Not executed in this run</p>` : nothing}
        ${this.snapshot && Object.keys(node.params).length && node.execution_class !== 'loader'
          ? html`<h3>Recorded parameters</h3><pre class="code-block">${JSON.stringify(node.params, null, 2)}</pre>` : nothing}
        ${node.execution_class !== 'provider'
          ? this.renderSource(node, pipe, rec, swatches)
          : nothing}
        ${previewUrl
          ? html`
              <div
                title=${stale ? 'Inputs changed since this preview was rendered.' : nothing}
                @pointerdown=${panImage}
                class="preview-box ${this.previewScale === 'fit' ? '' : 'pan'} ${bgClass} ${stale ? 'stale' : ''}"
                style=${bgStyle}
              >
                <img src="${previewUrl}" style="${imgStyle}" alt="${node.title}" draggable="false" @load=${showDimensions} />
              </div>
              <div class="preview-meta">
                <span class="dimensions"></span>
                ${stale ? html`<span class="output-badge">Inputs changed</span>
                  ${status !== 'unknown' && status !== 'dispatched' && !this.pendingRun
                    ? html`<span>${node.execution_class === 'provider' ? 'Generate' : 'Run'} again to refresh</span>`
                    : nothing}` : nothing}
              </div>
              <div class="preview-controls">
                ${(['fit', '1x', '2x', '4x', '8x'] as const).map(
                  (s) => html`
                    <button
                      aria-pressed=${this.previewScale === s}
                      class=${this.previewScale === s ? 'active' : ''}
                      @click=${() => (this.previewScale = s)}
                    >
                      ${s}
                    </button>
                  `
                )}
                <span class="spacer"></span>
                <div class="preview-backgrounds">
                  ${backgrounds(bgClass, bg => this.previewBg = bg.slice(3) as PreviewBackground)}
                  ${swatches.length > 0
                    ? html`<span class="bg-divider"></span>${swatches.map((s) => {
                        const active =
                          typeof this.previewBg === 'object' && this.previewBg.node === s.id;
                        return html`<button
                          title="${s.label} (${s.hex})"
                          aria-label="${s.label} background"
                          aria-pressed=${active}
                          class="bg-choice ${active ? 'active' : ''}"
                          style="background:${s.hex}"
                          @click=${() => (this.previewBg = { node: s.id })}
                        ></button>`;
                      })}`
                    : nothing}
                </div>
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
        ${this.renderRun(pipe, node, attempt)}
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
      ${rec?.error && (this.snapshot || (!this.runFeedback && attempt?.outcome !== 'unknown'))
        ? html`
            <div class="section" style="border-color:var(--err);">
              <h3>Error</h3>
              <div class="code-block">${rec.error}</div>
            </div>
          `
        : nothing}
      ${this.renderVersions(node, rec, previewUrl, run, bgClass, bgStyle)}
      <details class="section metadata">
        <summary>Metadata</summary>
        <div class="record-info">
          ${status !== 'idle' ? html`<span class="status-chip ${status}">${status.replace('_', ' ')}</span>` : nothing}
          <code>${node.uses}</code>
          ${rec ? html`<span>${rec.elapsed_ms} ms</span>` : nothing}
        </div>
        ${attempt ? generationUsage(attempt) : nothing}
        <details class="raw-record">
          <summary>Raw data</summary>
          <pre class="code-block">${JSON.stringify({
            parameters: node.params,
            metrics: rec?.metrics,
            changes: rec?.change_reasons,
            returned_model: attempt?.returned_model,
            usage: attempt?.usage,
            cost_estimate: attempt?.cost_estimate,
          }, null, 2)}</pre>
        </details>
      </details>
    `;
  }

  private showHistory(attemptId = '') {
    this.viewport.select();
    this.attemptId = attemptId;
    this.selectedNodeId = null;
    this.sidebarTab = 'history';
    this.returnFocus = this.querySelector<HTMLElement>('.history-toggle') ?? undefined;
    void this.updateComplete.then(() => {
      if (!attemptId) this.querySelector<HTMLElement>('run-history select')?.focus();
    });
  }

  private async jump(pipeline: string, id: string) {
    this.querySelector<HTMLElement>('#drafts:popover-open')?.hidePopover();
    if (this.snapshot || pipeline !== this.selectedPipeline) await this.selectLive(pipeline);
    if (this.activePipelineGraph()?.nodes[id]?.hidden && !this.showHidden) {
      this.showHidden = true;
      await this.recomputeLayout();
    }
    this.selectNode(id);
  }

  private renderDrafts() {
    const drafts = this.drafts.dirtyNodesFor();
    if (!drafts.length) return nothing;
    const count = `${drafts.length} unsaved ${drafts.length === 1 ? 'draft' : 'drafts'}`;
    return html`<button class="draft-toggle" popovertarget="drafts" aria-label=${count}>
      <i></i>${drafts.length}<span><em>unsaved </em>${drafts.length === 1 ? 'draft' : 'drafts'}</span>
    </button>
    <div id="drafts" popover>
      <strong>${count}${this.snapshot ? ' in live pipelines' : ''}</strong>
      ${repeat(drafts, d => d.key, d => {
        const node = this.project?.pipelines[d.pipelineId]?.nodes[d.nodeId];
        return html`<section>
          <div class="run-item-row">
            <strong>${node?.title ?? d.nodeId}</strong>
            <span class="status-chip">${d.disk ? 'Conflict' : d.error ? 'Invalid' : 'Modified'}</span>
          </div>
          <div class="run-meta">${d.pipelineId !== this.selectedPipeline ? `Other pipeline · ${d.pipelineId} / ` : ''}${d.source?.file}</div>
          ${draftActions(this.drafts, d, html`<button class="link jump" ?disabled=${!node}
            @click=${() => this.jump(d.pipelineId, d.nodeId)}>${this.snapshot ? 'Jump to live' : 'Jump'}</button>`)}
        </section>`;
      })}
    </div>`;
  }

  protected updated() {
    const start = this.started.get('pending') ?? this.started.values().next().value;
    if (start !== undefined && !this.timer) {
      this.timer = window.setInterval(() => {
        const time = this.started.get('pending') ?? this.started.values().next().value;
        if (time !== undefined) this.elapsed = Math.floor((Date.now() - time) / 1000);
      }, 1000);
    } else if (start === undefined && this.timer) {
      clearInterval(this.timer);
      this.timer = undefined;
      this.elapsed = 0;
    }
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
    const draft = !historical && selected
      ? this.drafts.get(this.selectedPipeline, selected.id)
      : undefined;
    const running = this.pendingRun ?? this.runningNodes.values().next().value;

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
                    void this.selectLive((e.target as HTMLSelectElement).value);
                  }}
                >
                  ${Object.keys(this.project.pipelines).map(
                    (id) => html`<option value="${id}">${id}</option>`
                  )}
                </select>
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
                aria-pressed=${this.showHidden}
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
          ${this.renderDrafts()}
          <button class="history-toggle" aria-label="History" aria-pressed=${this.sidebarTab === 'history'}
            @click=${() => this.sidebarTab === 'history' ? this.selectNode(null) : this.showHistory()}>
            <svg
              width="16"
              height="16"
              fill="none"
              viewBox="0 0 24 24"
              stroke="currentColor"
              stroke-width="1.7"
            >
              <path d="M3 11a9 9 0 1 1 2 7M3 4v7h6m3-5v6l4 2" /></svg
            ><span>History</span>
          </button>
        </header>
        <div class="context">
          ${historical ? html`<div class="historical">
            <span>${this.snapshotError || (run ? `Snapshot · ${new Date(run.started_at).toLocaleString()}` : 'Snapshot unavailable')}</span>
            ${this.snapshotError ? html`<button @click=${() => run ? this.selectRun(run) : this.loadAll()}>Retry</button>` : nothing}
            <button @click=${() => this.selectLive()}>Back to live</button>
          </div>` : nothing}
          ${running ? html`<button class="run-progress" title="Jump to running node" @click=${() => this.jump(running.pipeline_id, running.node_id)}>
            Running ${this.project?.pipelines[running.pipeline_id]?.nodes[running.node_id]?.title ?? running.node_id} · ${this.elapsed}s
          </button>` : nothing}
          ${this.syncError || !this.sseConnected ? html`<div class="sync-warning" role="alert">
            ${this.syncError || 'Reconnecting…'}
          </div>` : nothing}
          ${this.notice ? html`<div class="notice" role="status">${this.notice}</div>` : nothing}
        </div>

        <div
          class="workspace ${studio ? 'with-studio' : ''} ${this.selectedNodeId ||
          this.sidebarTab === 'history'
            ? 'has-panel'
            : ''}"
        >
          <div
            class="canvas-wrap"
            @focusin=${(e: FocusEvent) => {
              const target = e.target as HTMLElement;
              const id = target.closest<HTMLElement>('.node-card')?.dataset.node;
              const rect = id && this.layout?.nodes[id];
              if (rect && target.matches(':focus-visible')) this.viewport.reveal(rect);
            }}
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
                          data-group=${g.id}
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
            ${(pipe && layout) || this.snapshotError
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
              ${selected ? html`<button class="focus-selected" title="Focus selected" aria-label="Focus selected"
                @click=${this.viewport.focusSelected}>
                <svg width="16" height="16" viewBox="0 0 20 20" stroke="currentColor" stroke-width="1.6" fill="none">
                  <circle cx="10" cy="10" r="6"/><path d="M10 0v6m0 8v6M0 10h6m8 0h6"/>
                </svg>
              </button>` : nothing}
            </div>
          </div>

          <aside class="sidebar">
            <div class="panel-top">
              <strong>${this.sidebarTab === 'history' ? 'History' : selected && selected.title}</strong>
              <button aria-label="Close panel" @click=${() => this.selectNode(null)}>
                <span>Back to graph</span>
                <svg width="16" height="16" viewBox="0 0 16 16" stroke="currentColor" stroke-width="1.6">
                  <path d="M3 3l10 10M13 3 3 13"/>
                </svg>
              </button>
            </div>
            <div class="panel-body">
              ${this.sidebarTab === 'inspector'
                ? this.renderInspector(pipe, run, swatches)
                : html`<run-history .project=${this.project} .pipeline=${this.selectedPipeline}
                    .runs=${this.runs} .attempts=${this.attempts} .spend=${this.spend} .activeId=${this.activeRunId}
                    .historical=${historical} .attemptId=${this.attemptId}
                    @view-run=${(e: CustomEvent<RunRecord>) => this.selectRun(e.detail)}
                  ></run-history>`}
            </div>
            ${draft?.dirty ? html`<footer class="save-footer">${draftActions(this.drafts, draft)}</footer>` : nothing}
          </aside>
        </div>
      </div>
    `;
  }
}
