import { LitElement, html, nothing } from 'lit';
import { customElement, property } from 'lit/decorators.js';

export interface ScalarParams {
  value: number;
  min?: number;
  max?: number;
  step?: number;
  unit?: string;
}

@customElement('scalar-control')
export class ScalarControl extends LitElement {
  protected createRenderRoot() {
    return this;
  }

  @property({ attribute: false }) params: ScalarParams = { value: 0 };
  @property({ type: Boolean, reflect: true }) compact = false;
  @property({ type: Boolean, reflect: true }) disabled = false;

  private emitValue(next: number) {
    if (!Number.isFinite(next)) return;
    const min = this.params.min;
    const max = this.params.max;
    const clamped =
      min != null && max != null ? Math.max(min, Math.min(max, next)) : next;
    this.dispatchEvent(
      new CustomEvent('scalar-change', {
        detail: { ...this.params, value: clamped },
      })
    );
  }

  private onKeyDown(e: KeyboardEvent) {
    if (e.key === 'Enter' || e.key === 'Escape') {
      e.stopPropagation();
      if (e.key === 'Escape') (e.currentTarget as HTMLElement).blur();
    }
  }

  render() {
    const val = Number.isFinite(this.params.value) ? this.params.value : 0;
    const min = this.params.min ?? 0;
    const max = this.params.max ?? Math.max(1, Math.abs(val) * 2);
    const step = this.params.step ?? (max - min <= 2 ? 0.01 : 0.1);
    const hasRange = max > min;
    const pct = hasRange
      ? Math.max(0, Math.min(100, ((val - min) / (max - min)) * 100))
      : 0;
    return html`<div class="scalar-control ${this.compact ? 'compact' : ''}">
      ${hasRange
        ? html`<input
            type="range"
            aria-label="Scalar value"
            min=${min}
            max=${max}
            step=${step}
            ?disabled=${this.disabled}
            style="--progress:${pct}%"
            .value=${String(val)}
            @input=${(e: Event) =>
              this.emitValue((e.currentTarget as HTMLInputElement).valueAsNumber)}
            @keydown=${this.onKeyDown}
          />`
        : nothing}
      <label class="scalar-num">
        <input
          type="number"
          aria-label="Numeric value"
          step="any"
          min=${this.params.min ?? nothing}
          max=${this.params.max ?? nothing}
          ?disabled=${this.disabled}
          .value=${String(val)}
          @input=${(e: Event) => {
            const el = e.currentTarget as HTMLInputElement;
            if (Number.isFinite(el.valueAsNumber)) this.emitValue(el.valueAsNumber);
          }}
          @keydown=${this.onKeyDown}
        />
        ${this.params.unit ? html`<span>${this.params.unit}</span>` : nothing}
      </label>
    </div>`;
  }
}
