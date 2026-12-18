import { LitElement, html, nothing } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import { classMap } from 'lit/directives/class-map.js';
import type { PositionedNode } from './layout';
import type {
  ColorSwatch,
  ContentPreview,
  ResolvedNode,
  SocketSpec,
} from './types';
import { isNodeEditable, type NodeDraftState, type NodeDraftStore } from './drafts';
import {
  fileLabel, getNodeUi, modelLabel, modelRowHeight, nodeKind, nodeProvider, nodeSize,
  type CardStatus, type NodeCardContext,
} from './node-ui';
import { nodeIcon } from './node-icons';
import './source-editor';

export { nodeSize };

export function socketColor(vt: unknown): string {
  if (vt === 'image') return '#38bdf8';
  if (vt === 'text') return '#fbbf24';
  if (vt === 'scalar') return '#f472b6';
  if (vt === 'params') return '#a78bfa';
  if (vt === 'asset' || vt === 'bytes') return '#2dd4bf';
  if (typeof vt === 'object' && vt !== null) {
    if ('list' in vt) return '#34d399';
    if ('struct' in vt) return '#a78bfa';
  }
  return '#94a3b8';
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

// Light DOM keeps the graph and inspector on the same theme and socket geometry.
abstract class NodePart extends LitElement {
  protected createRenderRoot() {
    return this;
  }
}

@customElement('node-value')
export class NodeValue extends NodePart {
  @property({ attribute: false }) value?: ContentPreview;

  private scrollText(event: WheelEvent) {
    const el = event.currentTarget as HTMLElement;
    if (!event.ctrlKey && el.scrollHeight > el.clientHeight) event.stopPropagation();
  }

  render() {
    const value = this.value;
    if (!value) return nothing;
    if (value.kind === 'color') {
      return html`<div class="swatch-bar" style="background:${value.hex}">
        <span>${value.hex}</span>
      </div>`;
    }
    if (value.kind === 'scalar') {
      return html`<div class="node-scalar">${value.value}</div>`;
    }
    if (value.kind === 'asset') {
      return html`<div class="node-asset">
        <span>${value.media_type}</span>
        <span>${formatBytes(value.bytes)}</span>
      </div>`;
    }
    if (!value.text.trim()) return html`<div class="empty-text">Empty</div>`;
    return html`<pre class="node-content ${value.kind}" tabindex="0" @wheel=${this.scrollText}>${value.text}</pre>`;
  }
}

@customElement('node-sockets')
export class NodeSockets extends NodePart {
  @property({ attribute: false }) inputs: SocketSpec[] = [];
  @property({ attribute: false }) outputs: SocketSpec[] = [];

  private column(sockets: SocketSpec[], right = false) {
    return html`<div class="sock-col ${right ? 'right' : ''}">
      ${sockets.map(
        (socket) => html`<div class="sock">
          <span class="sock-dot" style="background:${socketColor(socket.value_type)}"></span>
          <span>${socket.name}</span>
        </div>`
      )}
    </div>`;
  }

  render() {
    return html`<div class="sockets">
      ${this.column(this.inputs)}${this.column(this.outputs, true)}
    </div>`;
  }
}

@customElement('node-image')
export class NodeImage extends NodePart {
  @property() url = '';
  @property() label = '';
  @property({ type: Number }) height = 0;

  render() {
    return html`<div class="node-thumb-wrap" style="height:${this.height}px">
      <img class="node-thumb" src=${this.url} alt=${this.label} />
    </div>`;
  }
}

@customElement('graph-node')
export class GraphNode extends NodePart {
  @property() pipelineId = '';
  @property({ attribute: false }) node!: ResolvedNode;
  @property({ attribute: false }) rect!: PositionedNode;
  @property({ attribute: false }) contentPreview?: ContentPreview;
  @property({ attribute: false }) imageUrl?: string;
  @property({ attribute: false }) drafts?: NodeDraftStore;
  @property({ attribute: false }) draft?: NodeDraftState;
  @property({ type: Number }) draftVersion = 0;
  @property({ type: Number }) draftEditSeq = 0;
  @property({ type: Boolean }) draftDirty = false;
  @property({ attribute: false }) swatches: ColorSwatch[] = [];
  @property({ type: Boolean }) historical = false;
  @property() status: CardStatus = 'idle';
  @property({ type: Boolean }) selected = false;
  @property({ type: Boolean }) stale = false;
  @property({ type: Boolean }) changed = false;

  private customBody?: { key: string; el: HTMLElement };

  private select() {
    this.dispatchEvent(new CustomEvent('select-node', { detail: this.node.id }));
  }

  private statusLabel(draft?: NodeDraftState) {
    const labels: string[] = [];
    if (this.status === 'unknown') labels.push('Request outcome unknown. You may have been billed.');
    else if (this.status === 'dispatched') labels.push('Awaiting confirmation. You may have been billed.');
    else if (this.status !== 'idle') labels.push(this.status.replace('_', ' '));
    else if (this.historical) labels.push('Not executed in this run');
    if (draft?.disk) labels.push('Draft conflict. Source changed on disk.');
    else if (draft?.error) labels.push(`Invalid draft. ${draft.error}`);
    else if (draft) labels.push(draft.message || 'Unsaved draft');
    if (this.stale) labels.push('Stale render. Inputs have changed.');
    if (this.changed) labels.push('Changed in this run');
    return labels.join(' · ');
  }

  private activate(event: MouseEvent) {
    const target = event.target as Element;
    if (target.closest('button, input, select, textarea, [contenteditable], a, direction-dial[editable]')) {
      // Touch editors open the full inspector when there is no room beside the graph.
      if (target.closest('.node-activate') ||
          (event.detail && target.closest('input, textarea, direction-dial') && matchMedia('(width < 700px)').matches)) {
        this.select();
      }
      return;
    }
    this.select();
  }

  private renderBody() {
    const { node } = this;
    const nodeUi = getNodeUi(node);
    if (nodeUi?.createCardBody && this.drafts) {
      const ctx: NodeCardContext = {
        pipelineId: this.pipelineId,
        node,
        content: this.contentPreview,
        imageUrl: this.imageUrl,
        draft: this.historical ? undefined : this.draft,
        drafts: this.drafts,
        swatches: this.swatches,
        historical: this.historical,
      };
      const key = `${this.pipelineId}::${node.id}::${node.uses}::${node.ui ?? ''}::${this.historical ? 'h' : 'l'}`;
      if (this.customBody?.key === key) {
        nodeUi.updateCardBody?.(this.customBody.el, ctx);
        return this.customBody.el;
      }
      const created = nodeUi.createCardBody(ctx);
      this.customBody = created ? { key, el: created } : undefined;
      if (created) return created;
    } else {
      this.customBody = undefined;
    }

    if (
      !this.historical &&
      this.drafts &&
      node.execution_class === 'loader' &&
      isNodeEditable(node)
    ) {
      return html`<source-editor
        .pipelineId=${this.pipelineId}
        .node=${node}
        .drafts=${this.drafts}
        .swatches=${this.swatches}
        .fallbackPreview=${this.contentPreview}
        mode="card"
      ></source-editor>`;
    }

    return html`<node-value .value=${this.contentPreview}></node-value>`;
  }

  render() {
    const { node, rect, status, draft } = this;
    const kind = nodeKind(node);
    const provider = kind === 'provider' ? nodeProvider(node) : undefined;
    const isDirty = !this.historical && !!draft?.dirty;
    const description = this.statusLabel(isDirty ? draft : undefined);
    const classes = classMap({
      selected: this.selected,
      stale: this.stale,
      dirty: isDirty,
      invalid: isDirty && !!(draft?.error || draft?.disk),
      changed: this.changed,
      unexecuted: this.historical && status === 'idle',
      'hidden-node-revealed': !!node.hidden,
      ['status-' + status]: true,
    });
    return html`<div
      title=${description || nothing}
      class="node-card ${classes}"
      data-node=${node.id}
      data-kind=${kind}
      data-provider=${provider ?? nothing}
      data-group=${node.group ?? nothing}
      style="left:${rect.x}px; top:${rect.y}px; width:${rect.w}px; height:${rect.h}px;"
      @click=${this.activate}
    >
      <div class="node-head cat-${node.category.toLowerCase()}">
        <button class="node-activate" aria-label=${node.title} aria-pressed=${this.selected}
          aria-description=${description || nothing}>
          ${nodeIcon(node)}
          <span class="node-title">${node.title}</span>
        </button>
        ${kind === 'loader' ? html`<span class="kind-label"
          title=${node.display_file ?? String(node.params.file ?? '')}>${fileLabel(node)}</span>` : nothing}
        ${provider ? html`<span class="kind-label">AI</span>` : nothing}
      </div>
      <node-sockets .inputs=${node.inputs} .outputs=${node.outputs}></node-sockets>
      ${this.renderBody()}
      ${provider ? html`<div class="model-row" style="height:${modelRowHeight}px">
        <code class="model-name">${modelLabel(provider, node.params.model)}</code>
      </div>` : nothing}
      ${this.imageUrl
        ? html`<node-image
            .url=${this.imageUrl}
            .label=${node.title}
            .height=${rect.thumbH}
          ></node-image>`
        : nothing}
    </div>`;
  }
}
