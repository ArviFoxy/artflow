import {LitElement, html, nothing} from 'lit';
import {customElement, property} from 'lit/decorators.js';

@customElement('image-comparison')
export class ImageComparison extends LitElement {
  protected createRenderRoot() { return this; }

  @property() heading = '';
  @property() beforeUrl = '';
  @property() afterUrl = '';
  @property() bgClass = 'bg-checker';
  @property() bgStyle = '';
  @property({type: Boolean}) stale = false;

  private pair() {
    return html`
      <span class="comparison-item">
        <img class=${this.bgClass} style=${this.bgStyle} src=${this.beforeUrl} alt="Earlier version">
        <span>Earlier</span>
      </span>
      ${this.afterUrl ? html`<span class="comparison-item">
        <img class=${this.bgClass} style=${this.bgStyle} src=${this.afterUrl} alt="Current version">
        <span>${this.stale ? 'Last rendered' : 'Current'}</span>
      </span>` : nothing}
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
            <form method="dialog"><button aria-label="Close comparison">&times;</button></form>
          </header>
          <div class="comparison-pair">${this.pair()}</div>
        </section>
      </dialog>
    `;
  }
}
