import { LitElement, html, nothing } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import { classMap } from 'lit/directives/class-map.js';
import type { NodeSize, PositionedNode } from './layout';
import type {
  ColorSwatch,
  ContentPreview,
  NodeStatus,
  ResolvedNode,
  SocketSpec,
} from './types';
import { isNodeEditable, type NodeDraftState, type NodeDraftStore } from './drafts';
import { getNodeUi, type NodeCardContext } from './node-ui';
import './source-editor';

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

/** Reserve the same space for each card part in ELK and in the DOM. */
export function nodeSize(
  node: ResolvedNode,
  content: ContentPreview | undefined,
  hasImage: boolean
): NodeSize {
  const isImageLoader =
    node.execution_class === 'loader' &&
    node.outputs.some((o) => o.value_type === 'image');
  const text = content?.kind === 'text' || content?.kind === 'error';
  const defaultW = isImageLoader ? 172 : text ? 300 : 220;
  const defaultThumbH = !hasImage ? 0 : isImageLoader ? 106 : 150;
  const rows = Math.max(node.inputs.length, node.outputs.length, 1);
  let defaultH = 38 + rows * 19;
  if (hasImage) defaultH += defaultThumbH + 8;
  if (content?.kind === 'color') defaultH += 34;
  if (content?.kind === 'scalar') defaultH += 42;
  if (content?.kind === 'asset') defaultH += 38;
  if (text) defaultH += content.text.trim() ? 168 : 36;
  if (content?.kind === 'yaml') {
    defaultH += Math.min(content.text.split('\n').length, 10) * 19 + 16;
  }
  if (node.execution_class === 'provider') defaultH += 36;

  const defaultSize: NodeSize = { w: defaultW, h: defaultH, thumbH: defaultThumbH };
  const override = getNodeUi(node)?.cardSize?.({ node, content, hasImage, defaultSize });
  if (!override) return defaultSize;

  const w = override.w ?? defaultSize.w;
  const thumbH = override.thumbH ?? defaultSize.thumbH;
  const h = override.h ?? defaultSize.h + (hasImage ? thumbH - defaultSize.thumbH : 0);
  return { w, h, thumbH };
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
  @property() status: NodeStatus | 'idle' = 'idle';
  @property({ type: Boolean }) selected = false;
  @property({ type: Boolean }) stale = false;

  private customBody?: { key: string; el: HTMLElement };

  private select() {
    this.dispatchEvent(new CustomEvent('select-node', { detail: this.node.id }));
  }

  private keyDown(event: KeyboardEvent) {
    if (event.key === 'Enter') this.select();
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
        draft: this.draft,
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

  private renderDirtyBar() {
    const draft = this.draft;
    if (this.historical || !draft || !this.drafts || (!draft.dirty && !draft.message)) {
      return nothing;
    }
    const changed = draft.initialText !== draft.draftText;
    return html`<div
      class="card-dirty-bar"
      @click=${(e: Event) => e.stopPropagation()}
      @pointerdown=${(e: Event) => e.stopPropagation()}
    >
      ${draft.error || draft.message
        ? html`<div class="card-dirty-err" role="alert">${draft.error || draft.message}</div>`
        : nothing}
      <div class="card-dirty-actions">
        <button
          ?disabled=${draft.saving}
          @click=${() => this.drafts!.discard(this.pipelineId, this.node.id)}
        >
          Discard
        </button>
        <button
          class="primary"
          ?disabled=${!changed || !!draft.error || draft.saving}
          @click=${() => void this.drafts!.save(this.pipelineId, this.node.id)}
        >
          ${draft.saving ? 'Saving...' : 'Save & commit'}
        </button>
      </div>
    </div>`;
  }

  render() {
    const { node, rect, status, draft } = this;
    const isDirty = !this.historical && !!draft?.dirty;
    const classes = classMap({
      selected: this.selected,
      stale: this.stale,
      dirty: isDirty,
      'hidden-node-revealed': !!node.hidden,
      ['status-' + status]: true,
    });
    return html`<div
      title=${this.stale ? 'Last rendered image. Inputs have changed.' : nothing}
      class="node-card ${classes}"
      tabindex="0"
      role="button"
      aria-label=${node.title}
      data-node=${node.id}
      style="left:${rect.x}px; top:${rect.y}px; width:${rect.w}px; height:${rect.h}px;"
      @click=${this.select}
      @keydown=${this.keyDown}
    >
      <div class="node-head cat-${node.category.toLowerCase()}">
        <span class="node-title" title=${node.title}>${node.title}</span>
        <span class="status-dot ${status}" title=${status.replace('_', ' ')}></span>
      </div>
      <node-sockets .inputs=${node.inputs} .outputs=${node.outputs}></node-sockets>
      ${this.renderBody()}
      ${node.execution_class === 'provider'
        ? html`<div class="model-name">${node.params.model}</div>`
        : nothing}
      ${this.imageUrl
        ? html`<node-image
            .url=${this.imageUrl}
            .label=${node.title}
            .height=${rect.thumbH}
          ></node-image>`
        : nothing}
      ${this.renderDirtyBar()}
    </div>`;
  }
}
