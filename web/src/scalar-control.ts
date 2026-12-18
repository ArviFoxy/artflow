import { LitElement, html, nothing } from 'lit';
import { live } from 'lit/directives/live.js';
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

  @property({ attribute: false }) invalidInput?: string;

  private emitValue(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const value = input.valueAsNumber;
    const { min, max } = this.params;
    const error = !Number.isFinite(value) ? 'Enter a number'
      : min != null && value < min ? `Minimum value is ${min}`
      : max != null && value > max ? `Maximum value is ${max}` : '';
    this.dispatchEvent(new CustomEvent('scalar-change', {
      detail: { ...this.params, value, error, raw: input.value },
    }));
  }

  private onKeyDown(e: KeyboardEvent) {
    if (e.key === 'Enter' || e.key === 'Escape') {
      e.stopPropagation();
      if (e.key === 'Escape') (e.currentTarget as HTMLElement).blur();
    }
  }

  render() {
    const val = Number.isFinite(this.params.value) ? this.params.value : 0;
    const { min, max } = this.params;
    const hasRange = min != null && max != null && Number.isFinite(min) && Number.isFinite(max) && max > min;
    const step = this.params.step ?? (hasRange && max - min <= 2 ? 0.01 : 0.1);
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
            @input=${this.emitValue}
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
          required
          aria-invalid=${this.invalidInput !== undefined}
          .value=${live(this.invalidInput ?? String(val))}
          @input=${this.emitValue}
          @blur=${(event: Event) => {
            if (!(event.target as HTMLInputElement).validity.valid) this.emitValue(event);
          }}
          @keydown=${this.onKeyDown}
        />
        ${this.params.unit ? html`<span>${this.params.unit}</span>` : nothing}
      </label>
    </div>`;
  }
}
