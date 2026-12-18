import {LitElement, html, nothing} from 'lit';
import {customElement, property, state} from 'lit/decorators.js';

export function panImage(event: PointerEvent) {
  const box = event.currentTarget as HTMLElement;
  if (!box.classList.contains('pan') || event.button !== 0) return;
  event.preventDefault();
  const { scrollLeft, scrollTop } = box;
  box.setPointerCapture(event.pointerId);
  box.onpointermove = move => {
    if (move.pointerId !== event.pointerId) return;
    box.scrollTo(scrollLeft + event.clientX - move.clientX, scrollTop + event.clientY - move.clientY);
  };
  box.onlostpointercapture = () => (box.onpointermove = null);
}

export function showDimensions(event: Event) {
  const img = event.target as HTMLImageElement;
  const label = img.parentElement?.nextElementSibling?.querySelector('.dimensions');
  if (label) label.textContent = `${img.naturalWidth} × ${img.naturalHeight} px`;
}

export function backgrounds(current: string, choose: (bg: string) => void) {
  return ['checker', 'dark', 'light'].map(bg => html`
    <button title="${bg} background" aria-label="${bg} background" aria-pressed=${current === 'bg-' + bg}
      class="bg-choice bg-${bg} ${current === 'bg-' + bg ? 'active' : ''}"
      @click=${() => choose('bg-' + bg)}></button>`);
}

@customElement('image-comparison')
export class ImageComparison extends LitElement {
  protected createRenderRoot() { return this; }

  @property() heading = '';
  @property() beforeUrl = '';
  @property() afterUrl = '';
  @property() bgClass = 'bg-checker';
  @property() bgStyle = '';
  @property({type: Boolean}) stale = false;

  @property() beforeDate = '';
  @property() afterDate = '';
  @property({type: Boolean}) historical = false;
  @state() private zoom = 0;
  @state() private background?: string;
  @state() private pixelated = false;

  private item(url: string, label: string, date: string, large: boolean) {
    const bg = large ? this.background : undefined;
    const zoom = large && this.zoom;
    return html`<span class="comparison-item">
      <span class="comparison-image ${bg ?? this.bgClass} ${zoom ? 'pan' : ''}"
        style=${bg ? '' : this.bgStyle} @pointerdown=${panImage}>
        <img src=${url} alt=${label} draggable="false" @load=${showDimensions}
          style=${zoom ? `zoom:${zoom};image-rendering:${this.pixelated ? 'pixelated' : 'auto'}` : ''}>
      </span>
      <span class="comparison-caption">
        <strong>${label}</strong>
        ${large ? html`<span class="dimensions"></span>
          ${date ? html`<time datetime=${date}>${new Date(date).toLocaleString()}</time>` : nothing}` : nothing}
      </span>
    </span>`;
  }

  private pair(large = false) {
    const current = this.historical ? 'Snapshot' : this.stale ? 'Last rendered' : 'Current';
    return html`
      ${this.item(this.beforeUrl, 'Earlier', this.beforeDate, large)}
      ${this.afterUrl ? this.item(this.afterUrl, current, this.afterDate, large) : nothing}
    `;
  }

  render() {
    return html`
      <button class="comparison-open" aria-label="Enlarge comparison" aria-haspopup="dialog"
        @click=${() => this.querySelector('dialog')!.showModal()}>${this.pair()}</button>
      <dialog class="comparison" aria-label=${this.heading}
        @keydown=${(e: KeyboardEvent) => { if (e.key === 'Escape') e.stopPropagation(); }}
        @click=${(e: MouseEvent) => {
          if (e.target === e.currentTarget) (e.currentTarget as HTMLDialogElement).close();
        }}>
        <section>
          <header>
            <strong>${this.heading}</strong>
            <form method="dialog"><button aria-label="Close comparison">
              <svg width="16" height="16" viewBox="0 0 16 16" stroke="currentColor" stroke-width="1.6">
                <path d="M3 3l10 10M13 3 3 13"/>
              </svg>
            </button></form>
          </header>
          <div class="preview-controls">
            ${[0, 1, 2, 4].map(zoom => html`<button class=${this.zoom === zoom ? 'active' : ''}
              aria-pressed=${this.zoom === zoom} @click=${() => this.zoom = zoom}>
              ${zoom ? `${zoom}×` : 'Fit'}
            </button>`)}
            <button class=${this.pixelated ? 'active' : ''} aria-pressed=${this.pixelated}
              @click=${() => this.pixelated = !this.pixelated}>Pixelated</button>
            <span class="spacer"></span>
            ${backgrounds(this.background ?? this.bgClass, bg => this.background = bg)}
          </div>
          <div class="comparison-pair">${this.pair(true)}</div>
        </section>
      </dialog>
    `;
  }
}
