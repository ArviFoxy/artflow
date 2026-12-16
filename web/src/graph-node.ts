import './direction-dial';
import {LitElement, html, nothing} from 'lit';
import {customElement, property} from 'lit/decorators.js';
import {classMap} from 'lit/directives/class-map.js';
import type {NodeSize, PositionedNode} from './layout';
import type {ContentPreview, NodeStatus, ResolvedNode, SocketSpec} from './types';

export function socketColor(vt: unknown): string {
  if (vt === 'image') return '#38bdf8';
  if (vt === 'text') return '#fbbf24';
  if (vt === 'scalar') return '#f472b6';
  if (typeof vt === 'object' && vt !== null) {
    if ('list' in vt) return '#34d399';
    if ('struct' in vt) return '#a78bfa';
  }
  return '#94a3b8';
}

const wideImages = new Set(['image.grid@1', 'image.scale_sheet@1', 'image.diff@1']);

/** Reserve the same space for each card part in ELK and in the DOM. */
export function nodeSize(node: ResolvedNode, content: ContentPreview | undefined, hasImage: boolean): NodeSize {
  const wide = wideImages.has(node.uses);
  const reference = node.uses === 'core.load_png@1';
  const text = content?.kind === 'text' || content?.kind === 'error';
  const angle = node.uses === 'math.direction3@1';
  const w = angle ? 256 : wide ? 390 : reference ? 172 : text ? 300 : 220;
  const thumbH = !hasImage ? 0 : wide ? 248 : reference ? 106 : node.uses === 'image.resize@1' ? 104 : 150;
  const rows = Math.max(node.inputs.length, node.outputs.length, 1);
  let h = 38 + rows * 19;
  if (angle) h += 210;
  if (hasImage) h += thumbH + 8;
  if (content?.kind === 'color') h += 30;
  if (text) h += content.text.trim() ? 168 : 36;
  if (content?.kind === 'yaml') h += content.text.split('\n').length * 19 + 16;
  if (node.execution_class === 'provider') h += 36;
  return {w, h, thumbH};
}

// Light DOM keeps the graph and inspector on the same theme and socket geometry.
abstract class NodePart extends LitElement {
  protected createRenderRoot() { return this; }
}

@customElement('node-value')
export class NodeValue extends NodePart {
  @property({attribute: false}) value?: ContentPreview;

  private scrollText(event: WheelEvent) {
    const el = event.currentTarget as HTMLElement;
    if (!event.ctrlKey && el.scrollHeight > el.clientHeight) event.stopPropagation();
  }

  render() {
    const value = this.value;
    if (!value) return nothing;
    if (value.kind === 'color') {
      return html`<div class="swatch-bar" style="background:${value.hex}"><span>${value.hex}</span></div>`;
    }
    if (!value.text.trim()) return html`<div class="empty-text">Empty</div>`;
    return html`<pre class="node-content ${value.kind}" tabindex="0"
      @wheel=${this.scrollText}>${value.text}</pre>`;
  }
}

@customElement('node-sockets')
export class NodeSockets extends NodePart {
  @property({attribute: false}) inputs: SocketSpec[] = [];
  @property({attribute: false}) outputs: SocketSpec[] = [];

  private column(sockets: SocketSpec[], right = false) {
    return html`<div class="sock-col ${right ? 'right' : ''}">
      ${sockets.map(socket => html`<div class="sock">
        <span class="sock-dot" style="background:${socketColor(socket.value_type)}"></span>
        <span>${socket.name}</span>
      </div>`)}
    </div>`;
  }

  render() {
    return html`<div class="sockets">${this.column(this.inputs)}${this.column(this.outputs, true)}</div>`;
  }
}

@customElement('node-image')
export class NodeImage extends NodePart {
  @property() url = '';
  @property() label = '';
  @property({type: Number}) height = 0;

  render() {
    return html`<div class="node-thumb-wrap" style="height:${this.height}px">
      <img class="node-thumb" src=${this.url} alt=${this.label} />
    </div>`;
  }
}

@customElement('graph-node')
export class GraphNode extends NodePart {
  @property({attribute: false}) node!: ResolvedNode;
  @property({attribute: false}) rect!: PositionedNode;
  @property({attribute: false}) contentPreview?: ContentPreview;
  @property({attribute: false}) imageUrl?: string;
  @property() status: NodeStatus | 'idle' = 'idle';
  @property({type: Boolean}) selected = false;
  @property({type: Boolean}) stale = false;

  private select() {
    this.dispatchEvent(new CustomEvent('select-node', {detail: this.node.id}));
  }

  private keyDown(event: KeyboardEvent) {
    if (event.key === 'Enter') this.select();
  }

  render() {
    const {node, rect, status} = this;
    const classes = classMap({
      selected: this.selected,
      stale: this.stale,
      'hidden-node-revealed': !!node.hidden,
      ['status-' + status]: true,
    });
    return html`<div
      title=${this.stale ? 'Last rendered image. Inputs have changed.' : nothing}
      class="node-card ${classes}"
      tabindex="0" role="button" aria-label=${node.title}
      data-node=${node.id} style="left:${rect.x}px; top:${rect.y}px; width:${rect.w}px; height:${rect.h}px;"
      @click=${this.select} @keydown=${this.keyDown}
    >
      <div class="node-head cat-${node.category.toLowerCase()}">
        <span class="node-title" title=${node.title}>${node.title}</span>
        <span class="status-dot ${status}" title=${status.replace('_', ' ')}></span>
      </div>
      <node-sockets .inputs=${node.inputs} .outputs=${node.outputs}></node-sockets>
      ${node.uses === 'math.direction3@1'
        ? html`<direction-dial .angles=${node.params}></direction-dial>` : nothing}
      <node-value .value=${this.contentPreview}></node-value>
      ${node.execution_class === 'provider' ? html`<div class="model-name">${node.params.model}</div>` : nothing}
      ${this.imageUrl ? html`<node-image .url=${this.imageUrl} .label=${node.title} .height=${rect.thumbH}></node-image>` : nothing}
    </div>`;
  }
}
