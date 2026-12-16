import {keyed} from 'lit/directives/keyed.js';
import {diffLines} from 'diff';
import {liveOutputs, priorVersions, type Version} from './live';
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
  ContentPreview,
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
  @state() private snapshot: Record<string,ContentPreview> | null = null;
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
  private followFit = true;
  private resize = new ResizeObserver(()=>{if(this.followFit)this.fitGraph();});
  firstUpdated(){this.resize.observe(this.querySelector('.canvas-wrap')!);}

  @state() private previewScale: 'fit' | '1x' | '2x' | '4x' | '8x' = 'fit';
  @state() private previewBg: 'checker' | 'dark' | 'light' | 'game' = 'checker';
  @state() private versionId = '';
  @state() private versionContent?: ContentPreview;
  @state() private versionError = '';

  private sse: EventSource | null = null;
  private onKeyDownBound = (e: KeyboardEvent) => {
    if (e.key === 'Escape' && !e.defaultPrevented) {
      this.selectNode(null);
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
    this.resize.disconnect();
  }

  private stale = new Set<string>();
  private previews:Record<string,NodeRunRecord>={};
  private live:Record<string,NodeRunRecord>={};
  private refreshId = 0;
  private async loadAll() {
    const id = ++this.refreshId;
    const [projRes, runsRes, attRes] = await Promise.all([
      fetch('/api/v1/project'),
      fetch('/api/v1/runs'),
      fetch('/api/v1/attempts'),
    ]);
    if (id !== this.refreshId) return;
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
    const path = window.location.pathname;
    const runMatch = path.match(/^\/runs\/([^/]+)/);
    if (runMatch && !this.activeRunId) {
      const found = this.runs.find((r) => r.run_id.startsWith(runMatch[1]));
      if (found) {
        await this.selectRun(found);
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
    if (!this.snapshot && this.project) {
      const runs=this.runs.filter(r=>r.pipeline_id===this.selectedPipeline && r.provenance.worktree===this.project?.provenance.worktree);
      const live=liveOutputs(pipe,runs,this.project.source_keys[this.selectedPipeline] ?? {});
      this.live=live.nodes;
      this.previews=live.previews;
      this.stale=live.stale;
      this.activeRunId=runs[0]?.run_id ?? null;
    } else {this.stale=new Set();this.previews={};}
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
      if (autoFit || this.followFit) {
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
    if (ev.pipeline_id !== this.selectedPipeline) return;
    if(ev.kind==='source_saved' && !this.snapshot) {
      this.confirmation=null;
      if (!this.dirty && ev.node_id===this.selectedNodeId) this.resetDraft();
    }
    if (ev.kind === 'node_started' && ev.node_id) {
      const next = new Set(this.runningNodes);
      next.add(ev.node_id);
      this.runningNodes = next;
    } else if (ev.kind === 'node_finished' && ev.node_id) {
      const next = new Set(this.runningNodes);
      next.delete(ev.node_id);
      this.runningNodes = next;
    } else if (
      ev.kind === 'run_finished' || ev.kind === 'run_failed' || ev.kind === 'source_saved' ||
      ev.kind === 'prep_created' ||
      ev.kind === 'attempt_finalized' ||
      ev.kind === 'pin_updated'
    ) {
      this.runningNodes = new Set();
      if (!this.isHistoricalRun() && ev.kind === 'run_finished' && ev.run_id) {
        this.activeRunId = ev.run_id;
      }
      void this.loadAll();
    }
  }

  private activeRun(): RunRecord | null {
    if (!this.activeRunId) return null;
    const run=this.runs.find((r) => r.run_id === this.activeRunId);
    if(!run) return null;
    return this.snapshot ? run : {...run,nodes:this.live};
  }

  private isHistoricalRun(): boolean {
    return this.snapshot !== null;
  }

  private activePipelineGraph(): ResolvedPipeline | null {
    if (this.snapshot) return this.activeRun()?.graph ?? null;
    return this.project?.pipelines[this.selectedPipeline] ?? null;
  }

  private async selectRun(run: RunRecord, live = false) {
    this.layout = null;
    this.activeRunId = run.run_id;
    this.selectedPipeline = run.pipeline_id;
    this.selectedNodeId = null;
    this.confirmation = null;
    this.versionId='';
    window.history.replaceState({}, '', live ? '/' : `/runs/${run.run_id}`);
    if (!live) {
      const detail = await fetch(`/api/v1/runs/${encodeURIComponent(run.run_id)}`).then(r=>r.json());
      if (this.activeRunId !== run.run_id || !this.snapshot) return;
      this.snapshot = detail.node_previews ?? {};
    }
    await this.recomputeLayout(true);
  }

  private nodePreviewUrl(node: ResolvedNode, rec: NodeRunRecord | undefined): string | null {
    if (!this.snapshot && node.uses === 'core.load_png@1') {
      return `/api/v1/pipelines/${encodeURIComponent(this.selectedPipeline)}/nodes/${encodeURIComponent(node.id)}/source-png`;
    }
    const image=rec?.preview_png_sha256 ?? this.previews[node.id]?.preview_png_sha256;
    if(image)return `/api/v1/blobs/${image}/png`;
    return null;
  }

  private content(node: ResolvedNode) {
    if (this.snapshot) return this.snapshot[node.id];
    return this.project?.node_previews?.[this.selectedPipeline]?.[node.id];
  }

  private renderContent(node: ResolvedNode) {
    const preview = this.content(node);
    if (!preview) return nothing;
    if (preview.kind === 'color') {
      return html`<div class="swatch-bar" style="background:${preview.hex}"><span>${preview.hex}</span></div>`;
    }
    return html`<pre class="node-content ${preview.kind}" tabindex="0"
      @wheel=${(event: WheelEvent) => {
        const el = event.currentTarget as HTMLElement;
        if (el.scrollHeight > el.clientHeight && !event.ctrlKey) event.stopPropagation();
      }}>${preview.text}</pre>`;
  }

  private estimateNodeSize(node: ResolvedNode, run: RunRecord | null): NodeSize {
    const rec = run?.nodes[node.id];
    const hasImg = this.nodePreviewUrl(node, rec) !== null;
    const content = this.content(node);
    const isWide =
      node.uses === 'image.grid@1' ||
      node.uses === 'image.scale_sheet@1' ||
      node.uses === 'image.diff@1';
    const isRef = node.uses === 'core.load_png@1';
    const w = isWide ? WIDE_CARD_W : isRef ? 172 : content?.kind === 'text' ? 300 : BASE_CARD_W;
    const sockRows = Math.max(node.inputs.length, node.outputs.length, 1);
    const headerAndSocks = 28 + 10 + sockRows * 19;
    let thumbH = 0;
    if (hasImg) {
      if (isWide) {
        thumbH = 248;
      } else if (isRef) {
        thumbH = 106;
      } else if (node.uses === 'image.resize@1') {
        thumbH = 104;
      } else {
        thumbH = 150;
      }
    }
    let extra = 0;
    if (hasImg) extra += thumbH + 8;
    if (content?.kind === 'color') extra += 30;
    if (content?.kind === 'text') extra += 168;
    if (content?.kind === 'yaml') extra += content.text.split('\n').length * 19 + 16;
    if (node.execution_class === 'provider') extra += 36;
    return { w, h: headerAndSocks + extra, thumbH };
  }

  private zoomAround(nextZoomRaw: number, anchorX: number, anchorY: number) {
    this.followFit=false;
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
    if ((e.target as HTMLElement).closest('.node-card, .canvas-hud')) return;
    this.dragging = true;
    this.pointerDownX = e.clientX;
    this.pointerDownY = e.clientY;
    this.dragStartX = e.clientX - this.panX;
    this.dragStartY = e.clientY - this.panY;
  }

  private onCanvasMouseMove(e: MouseEvent) {
    if (!this.dragging) return;
    if(Math.hypot(e.clientX-this.pointerDownX,e.clientY-this.pointerDownY)>4)this.followFit=false;
    this.panX = e.clientX - this.dragStartX;
    this.panY = e.clientY - this.dragStartY;
  }

  private onCanvasMouseUp(e: MouseEvent) {
    if (!this.dragging) return;
    this.dragging = false;
    const moved = Math.hypot(e.clientX - this.pointerDownX, e.clientY - this.pointerDownY);
    if (moved < 5 && !(e.target as HTMLElement).closest('.node-card') && !(e.target as HTMLElement).closest('.canvas-hud')) {
      this.selectNode(null);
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
    this.followFit=true;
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
          const changed = (id:string) => run?.nodes[id]?.change_reasons.some(reason =>
            reason.startsWith('changed') || reason.startsWith('upstream changed'));
          const fromRec = run?.nodes[edge.from_node];
          const hiddenChanged = viaHidden.some(changed);
          const hiddenFailed = viaHidden.some((h) => run?.nodes[h]?.status === 'failed');
          const edgeChanged = this.stale.has(edge.from_node) || viaHidden.some(id=>this.stale.has(id)) || changed(edge.from_node) || hiddenChanged;
          const color = hiddenFailed || fromRec?.status === 'failed'
            ? '#ef4444'
            : edgeChanged
              ? '#facc15'
              : socketColor(edge.value_type);

          const isRelated =
            !this.selectedNodeId ||
            edge.from_node === this.selectedNodeId ||
            edge.to_node === this.selectedNodeId;
          const strokeWidth =
            this.selectedNodeId && isRelated ? 3.6 : composed ? 3 : 2;
          const strokeOpacity = isRelated ? (edgeChanged ? 0.95 : 0.65) : 0.14;
          const dash = composed ? '1 7' : 'none';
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
    const status = isRunning && !this.snapshot ? 'running' : rec?.status ?? 'idle';
    const selected = this.selectedNodeId === node.id;
    const isChangedRoot =
      rec?.status === 'succeeded' &&
      node.execution_class === 'loader' &&
      (rec.change_reasons ?? []).some((r) => r.startsWith('changed'));
    const catClass = `cat-${node.category.toLowerCase()}`;
    const previewUrl = this.nodePreviewUrl(node, rec);
    const stale=this.stale.has(node.id) && this.previews[node.id];


    return html`
      <div
        title=${stale?"Last rendered image. Inputs have changed.":nothing}
        class="node-card ${stale?'stale':''} status-${status} ${selected ? 'selected' : ''} ${isChangedRoot ? 'changed-root' : ''} ${node.hidden ? 'hidden-node-revealed' : ''}"
        tabindex="0" role="button" aria-label=${node.title}
        @keydown=${(e:KeyboardEvent)=>{if(e.key==='Enter')this.selectNode(node.id);}}
        data-node=${node.id} style="left:${rect.x}px; top:${rect.y}px; width:${rect.w}px; height:${rect.h}px;"
        @click=${(e: MouseEvent) => {
          e.stopPropagation();
          this.selectNode(node.id);
        }}
      >
        <div class="node-head ${catClass}">
          <span class="node-title" title="${node.title}">${node.title}</span>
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

        ${this.renderContent(node)}
        ${node.execution_class === 'provider' ? html`<div class="model-name">${node.params.model}</div>` : nothing}
        ${previewUrl
          ? html`
              <div class="node-thumb-wrap" style="height:${rect.thumbH}px;">
                <img class="node-thumb" src="${previewUrl}" alt="${node.title}" />
              </div>
            `
          : nothing}

      </div>
    `;
  }

  @state() private busy = false;
  @state() private runMessage = '';
  @state() private confirmation: {node:string; mode:string; prep:PrepRecord; prompt:string} | null = null;

  private async executeNode(node: ResolvedNode, mode: string, confirm = false) {
    if (this.busy || this.dirty || this.snapshot) return;
    const pending = this.confirmation;
    this.busy = true;
    this.confirmation = null;
    this.runMessage = '';
    try {
      const res = await fetch('/api/v1/run',{
        method:'POST',
        headers:{'Content-Type':'application/json','X-Artflow-Session':document.querySelector<HTMLMetaElement>('meta[name="artflow-session"]')?.content ?? ''},
        body:JSON.stringify({pipeline_id:this.selectedPipeline,node_id:node.id,mode,
          ...(confirm && pending ? {prep_id:pending.prep.prep_id, request_digest:pending.prep.request_digest} : {})}),
      });
      const data = res.headers.get("content-type")?.includes("application/json") ? await res.json() : {error:await res.text()};
      if (!res.ok) throw Error(data.error ?? 'Could not run this node');
      this.activeRunId = data.run.run_id;
      await this.loadAll();
      if (this.selectedNodeId !== node.id) return;
      if (data.preparation) {
        const prep: PrepRecord = data.preparation;
        const response = await fetch(`/api/v1/blobs/${prep.prompt_sha256}/text`);
        if (!response.ok) throw Error('Could not load the prompt for review');
        const {text} = await response.json();
        if (this.selectedNodeId === node.id && !this.snapshot && prep.pipeline_id === this.selectedPipeline) {
          this.confirmation = {node:node.id,mode,prep,prompt:text};
        }
      } else {
        this.runMessage = data.run.status==='succeeded' ? 'Run complete' : data.run.nodes[node.id]?.error ?? data.run.status;
      }
    } catch(err) { this.runningNodes = new Set(); this.runMessage=String(err); }
    finally { this.busy=false; }
  }

  private renderRun(node: ResolvedNode) {
    if(this.isHistoricalRun()) return nothing;
    const paid=node.execution_class==='provider';
    const pending=this.confirmation;
    if(pending?.node===node.id) return html`<div class="confirm">
      <p>Review one billable request to Google using ${pending.prep.model}.</p>
      <div class="prep-thumbs">
        ${pending.prep.input_image_sha256s.map((sha,i)=>html`<img src="/api/v1/blobs/${sha}/png" alt="Input ${i+1}" />`)}
      </div>
      <pre class="node-content text">${pending.prompt}</pre>
      ${pending.prep.matching_attempts.length ? html`<p>History already contains ${pending.prep.matching_attempts.length} attempts with these inputs.</p>` : nothing}
      <div class="actions"><button @click=${()=>this.confirmation=null}>Cancel</button>
        <button class="primary" @click=${()=>this.executeNode(node,pending.mode,true)}>Confirm paid run</button></div></div>`;
    if (this.dirty) return nothing;
    const disabled = this.busy || (paid && !this.project?.paid_enabled);
    return html`<div class="actions">
      <button class="primary" ?disabled=${disabled} @click=${()=>this.executeNode(node,'single')}>Run</button>
      <button ?disabled=${disabled} @click=${()=>this.executeNode(node,'with_dependencies')}>Run with all dependencies</button>
    </div>
    ${paid ? html`<p>${this.project?.paid_enabled?'You will review the request before spending.':'Launch with a Gemini key to enable paid runs.'}</p>`:nothing}
    ${this.busy || this.runMessage ? html`<p role="status">${this.busy?'Running...':this.runMessage}</p>`:nothing}`;
  }

  private dirty = false;
  private saving = false;
  @state() private editorVersion = 0;
  private resetDraft() {
    this.dirty=false;
    this.saving=false;
    this.editorVersion++;
  }
  private canLeave(){
    if (this.saving || (this.dirty && !window.confirm('Discard your unsaved changes?'))) return false;
    this.resetDraft();
    return true;
  }
  private selectNode(id:string|null) {
    if(id===this.selectedNodeId && this.sidebarTab==='inspector')return;
    if(!this.canLeave())return;
    this.selectedNodeId=id;
    this.sidebarTab='inspector';
    this.runMessage='';
    this.confirmation=null;
    this.previewScale='fit';
    this.versionId='';
    void this.updateComplete.then(()=>{
      const panel=this.querySelector('.panel-body');
      if(panel)panel.scrollTop=0;
      const n=id && this.layout?.nodes[id];
      const wrap=this.querySelector('.canvas-wrap');
      if(n&&wrap&&!this.followFit){
        const dx=wrap.clientWidth-30-this.panX-(n.x+n.w)*this.zoom;
        this.panX+=Math.max(24-this.panX-n.x*this.zoom,Math.min(0,dx));
      }
    });
  }

  private editorModule?: Promise<unknown>;
  private renderSource(node:ResolvedNode,pipe:ResolvedPipeline){
    if(this.snapshot)return this.renderContent(node);
    if(node.uses==='text.concat@1')return html`
      <div class="source-links">${node.bindings.parts.map(({node:id})=>html`
        <button @click=${()=>this.selectNode(id)}>${pipe.nodes[id].title} &nearr;</button>`)}</div>
      ${this.renderContent(node)}`;
    const editable=node.execution_class==='loader'
      ? ['core.load_text@1','core.load_yaml@1'].includes(node.uses)
      : Object.keys(node.params).length>0;
    if(!editable)return nothing;
    this.editorModule ??= import('./source-editor');
    const url=`/api/v1/pipelines/${encodeURIComponent(this.selectedPipeline)}/nodes/${encodeURIComponent(node.id)}/source`;
    const editor=keyed(url+this.editorVersion,html`<source-editor
      .endpoint=${url} .heading=${node.title}
      .swatches=${Object.entries(this.project?.node_previews[this.selectedPipeline]??{}).flatMap(([id,c])=>
        c.kind==='color'?[{hex:c.hex,label:pipe.nodes[id]?.title??id}]:[])}
      @dirty=${(e:CustomEvent)=>{
        if(!(e.currentTarget as HTMLElement).isConnected)return;
        if(this.dirty!==e.detail.dirty){
          this.dirty=e.detail.dirty;
          if(this.dirty){this.runMessage='';this.confirmation=null;}
          this.requestUpdate();
        }
        this.saving=e.detail.saving;
      }}
      @reset-draft=${()=>this.resetDraft()}
      @saved=${()=>{
        this.resetDraft();
        this.runMessage='Saved and committed';
        this.confirmation=null;
        void this.loadAll();
      }}
    ></source-editor>`);
    return node.execution_class==='loader' ? editor : html`<details class="params" ><summary>Parameters</summary>${editor}</details>`;
  }

  private async expandVersion(node:ResolvedNode, {run,record}:Version) {
    if(this.versionId===run.run_id){this.versionId='';return;}
    this.versionId=run.run_id;
    this.versionContent=undefined;
    this.versionError='';
    await this.updateComplete;
    const reveal=()=>this.querySelector('.version.open')?.scrollIntoView({block:'nearest'});
    if(record.preview_png_sha256){reveal();return;}
    try{
      const response=await fetch('/api/v1/runs/'+encodeURIComponent(run.run_id));
      if(!response.ok)throw Error('Archived version unavailable');
      const data=await response.json();
      let content=data.node_previews?.[node.id];
      if(!content){
        const output=Object.values(record.outputs).find(out=>out.kind==='struct');
        if(output?.json_sha256){
          const raw=await fetch('/api/v1/blobs/'+output.json_sha256+'/text');
          if(raw.ok) content={kind:'yaml',text:JSON.stringify(JSON.parse((await raw.json()).text),null,2)};
        }
      }
      if(this.versionId===run.run_id && this.selectedNodeId===node.id){
        if(content)this.versionContent=content;
        else this.versionError='This version has no preview.';
        await this.updateComplete;
        reveal();
      }
    } catch(e){if(this.versionId===run.run_id)this.versionError=String(e);}
  }

  private renderVersionDetail(node:ResolvedNode,record:NodeRunRecord,current:string|null){
    if(record.preview_png_sha256){
      const prior='/api/v1/blobs/'+record.preview_png_sha256+'/png';
      return html`<div class="past-images">
        <figure><img class="bg-${this.previewBg}" src=${prior} alt="Earlier version" /><figcaption>Earlier</figcaption></figure>
        ${current?html`<figure><img class="bg-${this.previewBg}" src=${current} alt="Current version" /><figcaption>${this.stale.has(node.id)?"Last rendered":"Current"}</figcaption></figure>`:nothing}
      </div>`;
    }
    const previous=this.versionContent;
    const now=this.content(node);
    if(!previous)return html`<p>${this.versionError||'Loading...'}</p>`;
    if(previous.kind==='color')return html`<div class="color-history">
      <div style="background:${previous.hex}"><span>${previous.hex}</span></div>
      ${now?.kind==='color'?html`<div style="background:${now.hex}"><span>${now.hex}</span></div>`:nothing}
    </div>`;
    return html`<pre class="code-block past-text">${previous.text}</pre>
      ${now && now.kind!=='color' && now.text!==previous.text?html`<details>
        <summary>Changes to current</summary>
        <pre class="edit-diff">${diffLines(previous.text,now.text).map(p=>html`<span class=${p.added?'add':p.removed?'del':''}>${p.value}</span>`)}</pre>
      </details>`:nothing}`;
  }

  private renderVersions(node:ResolvedNode,rec:NodeRunRecord|undefined,url:string|null,run:RunRecord|null){
    const versions=priorVersions(this.runs,this.selectedPipeline,node.id,this.previews[node.id]??rec,this.snapshot?run?.started_at:undefined);
    if(!versions.length)return nothing;
    return html`<section class="section versions"><h3>Previous versions</h3>
      ${versions.map((v)=>{
        const open=this.versionId===v.run.run_id;
        const when=new Date(v.run.started_at);
        const thumb=v.record.preview_png_sha256;
        return html`<div class="version ${open?'open':''}">
          <button aria-expanded=${open} @click=${()=>this.expandVersion(node,v)}>
            ${thumb?html`<img src="/api/v1/blobs/${thumb}/png" loading="lazy" alt=""/>`:html`<span class="timeline-dot"></span>`}
            <time title=${when.toLocaleString()}>${when.toLocaleDateString(undefined,{day:'numeric',month:'short',year:'numeric'})}</time>
            <span class="spacer"></span>
            <span class="run-meta">${when.toLocaleTimeString()}</span>
            <svg width="15" height="15" stroke="currentColor" fill="none" viewBox="0 0 16 16"><path d="m5 3 5 5-5 5"/></svg>
          </button>
          ${open?this.renderVersionDetail(node,v.record,url):nothing}
        </div>`;
      })}
    </section>`;
  }

  private renderInspector(pipe: ResolvedPipeline | null, run: RunRecord | null) {
    if (!pipe) return html`<div class="section">No pipeline loaded.</div>`;
    const node = this.selectedNodeId ? pipe.nodes[this.selectedNodeId] : null;
    if (!node) return nothing;
    const rec = run?.nodes[node.id];
    const previewUrl = this.nodePreviewUrl(node, rec);
    const stale=this.stale.has(node.id) && this.previews[node.id];
    const imgStyle = this.previewScale==='fit'
      ? 'max-width:100%; max-height:min(340px,36dvh); object-fit:contain;'
      : `zoom:${parseInt(this.previewScale,10)}; image-rendering:pixelated;`;
    return html`
      <div class="section">
        ${node.execution_class!=='provider'?this.renderSource(node,pipe):nothing}
        ${previewUrl
          ? html`
              <div title=${stale?"Last rendered image. Inputs have changed.":nothing}
                class="preview-box bg-${this.previewBg} ${stale?'stale':''}">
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
                ${(['checker','dark','light','game'] as const).map(bg=>html`
                  <button title=${bg+' background'} aria-label=${bg+' background'}
                    class="bg-choice bg-${bg} ${this.previewBg===bg?'active':''}"
                    @click=${()=>this.previewBg=bg}></button>`)}
              </div>
            ` : nothing}
        ${node.execution_class==='provider'?this.renderSource(node,pipe):nothing}
        ${this.renderRun(node)}
      </div>

      ${rec?.diagnostics.length
        ? html`
            <div class="section">
              <h3>Diagnostics</h3>
              ${rec.diagnostics.map(
                (d) => html`
                  <div style="margin-bottom:6px;">
                    <span>${d.code==="PAID_UNPINNED"?"No pinned result for these inputs.":d.message}</span>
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

      ${this.renderVersions(node,rec,previewUrl,run)}
      <details class="section">
        <summary>Metadata</summary>
        ${rec?html`<span class="status-chip ${rec.status}">${rec.status.replace("_"," ")}</span>`:nothing}
        <p>${node.uses} ${rec ? `· ${rec.elapsed_ms} ms` : ''}</p>
        <pre class="code-block">${JSON.stringify({parameters:node.params,metrics:rec?.metrics,changes:rec?.change_reasons},null,2)}</pre>
      </details>
    `;
  }

  @state() private historyView:'runs'|'paid'='runs';

  private renderHistory() {
    const pins = this.project?.lockfiles[this.selectedPipeline]?.pins ?? {};
    const pinnedAttemptIds = new Set(Object.values(pins).map((p) => p.attempt_id));

    return html`
      <div class="history-tabs">
        <button class=${this.historyView==='runs'?'active':''} @click=${()=>this.historyView='runs'}>Runs</button>
        <button class=${this.historyView==='paid'?'active':''} @click=${()=>this.historyView='paid'}>Paid attempts</button>
      </div>
      ${this.historyView==='runs'?html`<div>
        ${this.runs.length === 0
          ? html`<div style="color:var(--muted);">No runs recorded yet. Run <code>artflow build</code>.</div>`
          : this.runs.map(
              (r) => html`
                <button
                  class="run-item ${this.activeRunId === r.run_id ? 'active' : ''}"
                  @click=${() => this.selectRun(r)}
                >
                  <div class="run-item-row">
                    <strong>${r.graph.nodes[r.graph.targets[r.target]?.node ?? r.target.replace(/^node:/,'')]?.title ?? r.target}</strong>
                    <span class="status-chip ${r.status}">${r.status}</span>
                  </div>
                  <div class="run-meta">
                    ${new Date(r.started_at).toLocaleString()}
                  </div>
                </button>
              `
            )}
      </div>`:html`<div>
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
                      <span class="status-chip ${a.outcome === 'succeeded' ? 'succeeded' : 'blocked'}">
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
    const selected=this.selectedNodeId && pipe?.nodes[this.selectedNodeId];
    const studio=selected && !historical && this.content(selected)?.kind==='color';
    return html`
      <div class="app">
        <header class="topbar">
          <span class="brand"><svg width="26" height="26" viewBox="0 0 26 26" fill="none" aria-hidden="true">
            <path d="M3 17 11 4Q13 1 15 4L23 17Q24 19 21 19H16L13 14 10 19H5Q2 19 3 17" fill="currentColor"/>
            <path d="m13 17 3.5 5h-7z" fill="#8ca7ff"/>
          </svg>Artflow</span>


          ${this.project
            ? html`
                <select aria-label="Pipeline"
                  .value=${this.selectedPipeline}
                  @change=${(e: Event) => {
                    if(!this.canLeave()){(e.target as HTMLSelectElement).value=this.selectedPipeline;return;}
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
                <span class="pill historical">Viewing ${new Date(run!.started_at).toLocaleString()}</span>
                <button
                  @click=${() => {
                    const latest = this.runs.find((r) => r.pipeline_id === this.selectedPipeline);
                    if (latest) void this.selectRun(latest,true);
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
                  if(this.showHidden && this.selectedNodeId && pipe?.nodes[this.selectedNodeId]?.hidden && !this.canLeave())return;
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

          ${!this.sseConnected ? html`<span>Reconnecting...</span>` : nothing}
          <button @click=${()=>{if(this.canLeave()){this.selectedNodeId=null;this.sidebarTab=this.sidebarTab==='history'?'inspector':'history';}}}><svg width="16" height="16" fill="none" viewBox="0 0 24 24" stroke="currentColor" stroke-width="1.7"><path d="M3 11a9 9 0 1 1 2 7M3 4v7h6m3-5v6l4 2"/></svg>History</button>
        </header>

        <div class="workspace ${studio?'with-studio':''} ${this.selectedNodeId || this.sidebarTab === 'history' ? 'has-panel' : ''}">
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
                          style="left:${g.x}px; top:${g.y}px; width:${g.w}px; height:${g.h}px; border-color:${hexToRgba(g.color, 0.29)}; background:${hexToRgba(g.color, 0.04)};"
                        >
                          <div
                            class="group-label"
                            style="color:${g.color};"
                          >
                            ${g.title}
                          </div>
                        </div>
                      `
                    )}
                    ${this.renderWires(layout, run)}
                    ${layout.visibleNodeIds.map((id) =>
                      pipe.nodes[id] ? this.renderNodeCard(pipe.nodes[id], layout.nodes[id], run) : nothing
                    )}
                  </div>
                `
              : this.layoutError
                ? html`<div style="padding:32px; color:#fca5a5;">Layout error: ${this.layoutError}</div>`
                : html`<div style="padding:32px; color:var(--muted);">Loading pipeline...</div>`}

            <div class="canvas-hud">
              <button @click=${this.fitGraph} title="Fit graph"><svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6"><path d="M1 6V1h5m4 0h5v5m0 4v5h-5m-4 0H1v-5"/></svg>Fit</button>
              <button class="step" aria-label="Zoom out" @click=${()=>this.zoomCenter(1/1.18)}>&minus;</button>
              <button title="Actual size" @click=${()=>this.zoomCenter(1/this.zoom)}>${Math.round(this.zoom*100)}%</button>
              <button class="step" aria-label="Zoom in" @click=${()=>this.zoomCenter(1.18)}>+</button>
            </div>
          </div>

          <aside class="sidebar">
            <div class="panel-top">
              <strong>${this.sidebarTab==='history'?'History':selected && selected.title}</strong>
              <button aria-label="Close panel" @click=${()=>this.selectNode(null)}>&times;</button>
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
