import { LitElement, html, nothing } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { repeat } from 'lit/directives/repeat.js';
import { attemptCost, formatUsageSummary, formatUsd, summarizeAttemptsSpend } from './cost';
import { errorSummary, historyEntries, type HistoryEntry } from './history';
import { providerIcon } from './node-icons';
import { modelLabel } from './node-ui';
import type { AttemptRecord, ProjectPayload, RunRecord, SpendSummary } from './types';

const dateTime = new Intl.DateTimeFormat(undefined, {
  month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit',
});

@customElement('run-history')
export class RunHistory extends LitElement {
  protected createRenderRoot() {
    return this;
  }

  @property({ attribute: false }) project?: ProjectPayload;
  @property({ attribute: false }) runs: RunRecord[] = [];
  @property({ attribute: false }) attempts: AttemptRecord[] = [];
  @property({ attribute: false }) spend?: SpendSummary;
  @property() pipeline = '';
  @property() attemptId = '';
  @property() activeId?: string;
  @property({ type: Boolean }) historical = false;
  @state() private all = false;

  protected willUpdate(changes: Map<string, unknown>) {
    if (changes.has('attemptId') && this.attemptId) {
      const target = this.attempts.find(a => a.attempt_id === this.attemptId);
      if (target && target.pipeline_id !== this.pipeline) this.all = true;
    }
  }

  protected updated(changes: Map<string, unknown>) {
    if (changes.has('attemptId') && this.attemptId) {
      const target = this.querySelector<HTMLElement>('.attempt.active');
      target?.focus({ preventScroll: true });
      target?.scrollIntoView({ block: 'nearest' });
    }
  }

  private view(run: RunRecord) {
    this.dispatchEvent(new CustomEvent('view-run', { detail: run }));
  }

  private renderCost(attempt: AttemptRecord) {
    const label = attemptCost(attempt);
    if (!label) return nothing;
    const estimate = attempt.outcome === 'succeeded' && attempt.cost_estimate;
    const tone = estimate ? '' : attempt.outcome === 'succeeded' ? 'unknown' : 'warn';
    return html`<span class="cost-chip ${tone}"
      title=${estimate ? `Estimated from usage at ${estimate.rate_as_of} rates` : nothing}
    >${label}</span>`;
  }

  private renderEntry(entry: HistoryEntry) {
    const { run, preparation, attempt, time, pipeline, nodeId: id, status } = entry;
    const title = run?.graph.nodes[id]?.title ?? this.project?.pipelines[pipeline]?.nodes[id]?.title ?? id;
    // A rejected response can have an archived blob that failed PNG decoding.
    const thumbnail = attempt
      ? attempt.outcome === 'succeeded' && attempt.output_png_sha256
      : run?.nodes[id]?.preview_png_sha256;
    const git = run?.provenance ?? attempt?.provenance;
    const pins = this.project?.lockfiles[pipeline]?.pins ?? {};
    const pinned = attempt && Object.values(pins).some(p => p.attempt_id === attempt.attempt_id);
    const current = !!run && this.activeId === run.run_id;
    const viewingPrep = !!preparation && this.activeId === preparation.run_id;
    const active = this.attemptId ? this.attemptId === attempt?.attempt_id : current || viewingPrep;
    const error = attempt?.error ?? run?.nodes[id]?.error;
    const message = attempt && error ? errorSummary(error) : error;
    const summary = html`
      ${thumbnail ? html`<img loading="lazy" src="/api/v1/blobs/${thumbnail}/png" alt="">` : nothing}
      <span class="run-info">
        <span class="run-item-row">
          <strong>${attempt ? providerIcon(attempt.provider) : nothing}${title}</strong>
          <span class="status-chip ${status}">${status}</span>
        </span>
        ${attempt ? html`<span class="run-item-row run-model">
          <span>${modelLabel(attempt.provider, attempt.model)}</span>${this.renderCost(attempt)}
        </span>` : nothing}
        <span class="run-meta">
          <time datetime=${time} title=${new Date(time).toLocaleString()}>${dateTime.format(new Date(time))}</time>
          ${this.all ? html`<span>${pipeline}</span>` : nothing}
          ${pinned ? html`<span class="status-chip pinned_replay">Pinned</span>` : nothing}
          ${git ? html`<span class="provenance">
            ${current ? html`<b>${this.historical ? 'Viewing' : 'Live'}</b>` : nothing}
            <span>${git.branch || 'Detached'}</span>
            <code title=${git.commit}>${git.commit?.slice(0, 7)}</code>
            ${git.dirty ? html`<span class="dirty-tree">Dirty</span>` : nothing}
          </span>` : nothing}
        </span>
      </span>`;
    return html`<article class="run-item ${attempt ? 'attempt' : ''} ${active ? 'active' : ''}"
      tabindex="-1" data-attempt=${attempt?.attempt_id ?? nothing} data-provider=${attempt?.provider ?? nothing}>
      ${run ? html`<button class="run-summary" aria-current=${current} @click=${() => this.view(run)}>
        ${summary}
      </button>` : html`<div class="run-summary">${summary}</div>`}
      ${message ? html`<p class="run-error">${message}</p>` : nothing}
      ${preparation ? html`<button class="link" @click=${() => this.view(preparation)}>
        ${viewingPrep ? 'Viewing preparation' : 'View preparation'}
      </button>` : nothing}
      ${attempt ? html`<details class="attempt-details">
        <summary>Details</summary>
        <p><code>${attempt.attempt_id}</code></p>
        ${attempt.returned_model && attempt.returned_model !== attempt.model
          ? html`<p>Returned model · ${attempt.returned_model}</p>` : nothing}
        ${message !== error ? html`<pre class="code-block">${error}</pre>` : nothing}
        ${attempt.usage ? html`<p>${formatUsageSummary(attempt.usage)}</p>` : nothing}
      </details>` : nothing}
      ${git?.dirty_files?.length ? html`<details>
        <summary>Recorded changes (${git.dirty_files.length})</summary>
        ${git.dirty_files.map(file => html`<p>${file.status} · ${file.path}</p>
          <pre class="code-block">${file.diff_excerpt}</pre>`)}
      </details>` : nothing}
    </article>`;
  }

  private renderSpendSummary(attempts: AttemptRecord[]) {
    if (!attempts.length) return nothing;
    const s = this.spend && attempts.length === this.attempts.length
      ? this.spend : summarizeAttemptsSpend(attempts);
    const hasPrices = s.total_calls > s.unknown_cost_calls;
    return html`<section class="spend-summary" aria-label="Estimated spend">
      <div class="spend-totals">
        <span>Est. last 24h<strong>${hasPrices ? formatUsd(s.last_24h_usd) : '—'}</strong></span>
        <span>Est. total<strong>${hasPrices ? formatUsd(s.total_usd) : '—'}</strong></span>
        <span>Successful calls<strong>${s.total_calls}</strong></span>
      </div>
      ${s.maybe_billed_calls || s.unknown_cost_calls ? html`<div class="spend-exclusions">
        ${s.maybe_billed_calls ? html`<span class="cost-chip warn">${s.maybe_billed_calls} maybe billed</span>` : nothing}
        ${s.unknown_cost_calls ? html`<span class="cost-chip unknown">${s.unknown_cost_calls} unpriced</span>` : nothing}
        <span>Excluded from spend</span>
      </div>` : nothing}
    </section>`;
  }

  render() {
    const matches = (r: { pipeline_id: string }) => this.all || r.pipeline_id === this.pipeline;
    const attempts = this.attempts.filter(matches);
    const entries = historyEntries(this.runs.filter(matches), attempts);
    return html`
      <select aria-label="History filter" .value=${this.all ? 'all' : 'current'}
        @change=${(e: Event) => this.all = (e.target as HTMLSelectElement).value === 'all'}>
        <option value="current">Current pipeline · ${this.pipeline}</option>
        <option value="all">All pipelines</option>
      </select>
      ${this.renderSpendSummary(attempts)}
      ${entries.length ? repeat(entries, e => e.key, e => this.renderEntry(e))
        : html`<p>No runs recorded yet.</p>`}
    `;
  }
}
