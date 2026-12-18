import { LitElement, html, nothing } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { repeat } from 'lit/directives/repeat.js';
import { formatUsageSummary, formatUsd, summarizeAttemptsSpend } from './cost';
import type { AttemptRecord, ProjectPayload, RunRecord } from './types';

@customElement('run-history')
export class RunHistory extends LitElement {
  protected createRenderRoot() {
    return this;
  }

  @property({ attribute: false }) project?: ProjectPayload;
  @property({ attribute: false }) runs: RunRecord[] = [];
  @property({ attribute: false }) attempts: AttemptRecord[] = [];
  @property() pipeline = '';
  @property() attemptId = '';
  @property() activeId?: string;
  @property({ type: Boolean }) historical = false;
  @state() private all = false;
  @state() private paid = false;

  protected willUpdate(changes: Map<string, unknown>) {
    if (changes.has('attemptId') && this.attemptId) this.paid = true;
  }

  protected updated(changes: Map<string, unknown>) {
    if (changes.has('attemptId') && this.attemptId) {
      this.querySelector<HTMLElement>('.attempt.active')?.focus();
    }
  }

  private view(run: RunRecord) {
    this.dispatchEvent(new CustomEvent('view-run', { detail: run }));
  }

  private renderRun(run: RunRecord, prep?: RunRecord) {
    const id = run.graph.targets[run.target]?.node ?? run.target.replace(/^node:/, '');
    const title = run.graph.nodes[id]?.title ?? run.target;
    const thumbnail = run.nodes[id]?.preview_png_sha256;
    const git = run.provenance;
    const active = this.activeId === run.run_id;
    const viewingPrep = this.activeId === prep?.run_id && !!prep;
    return html`<article class="run-item ${active || viewingPrep ? 'active' : ''}">
      <button class="run-summary" aria-current=${active} @click=${() => this.view(run)}>
        ${thumbnail ? html`<img loading="lazy" src="/api/v1/blobs/${thumbnail}/png" alt="">` : nothing}
        <span class="run-info">
          <span class="run-item-row">
            <strong>${title}</strong>
            <span class="status-chip ${run.status}">${run.status}</span>
          </span>
          <span class="run-meta">${new Date(run.started_at).toLocaleString()}</span>
          <span class="provenance">
            ${this.all ? html`<span>${run.pipeline_id}</span>` : nothing}
            ${active ? html`<b>${this.historical ? 'Viewing' : 'Live'}</b>` : nothing}
            <span>${git.branch || 'Detached'}</span>
            <code title=${git.commit}>${git.commit?.slice(0, 7)}</code>
            ${git.dirty ? html`<span class="dirty-tree">Dirty</span>` : nothing}
          </span>
        </span>
      </button>
      ${prep ? html`<button class="link" @click=${() => this.view(prep)}>
        ${viewingPrep ? 'Viewing preparation' : 'View preparation'}
      </button>` : nothing}
      ${git.dirty_files?.length ? html`<details>
        <summary>Recorded changes (${git.dirty_files.length})</summary>
        ${git.dirty_files.map(file => html`<p>${file.status} · ${file.path}</p>
          <pre class="code-block">${file.diff_excerpt}</pre>`)}
      </details>` : nothing}
    </article>`;
  }

  private renderAttempt(a: AttemptRecord) {
    const pins = this.project?.lockfiles[a.pipeline_id]?.pins ?? {};
    const pinned = Object.values(pins).some(p => p.attempt_id === a.attempt_id);
    const usageLine = formatUsageSummary(a.usage);
    const costBadge = a.outcome === 'succeeded'
      ? a.cost_estimate
        ? html`<span class="cost-chip" title="Estimated from provider token usage (rates as of ${a.cost_estimate.rate_as_of})">~${formatUsd(a.cost_estimate.estimated_usd)}</span>`
        : html`<span class="cost-chip unknown">Cost unknown</span>`
      : a.outcome === 'unknown' || a.outcome === 'dispatched'
        ? html`<span class="cost-chip warn">Maybe billed${a.preflight_cost_estimate ? ` (~${formatUsd(a.preflight_cost_estimate.estimated_usd)})` : ''}</span>`
        : nothing;
    return html`<article tabindex="-1" class="run-item attempt ${a.attempt_id === this.attemptId ? 'active' : ''}">
      <div class="run-item-row">
        <strong>${this.project?.pipelines[a.pipeline_id]?.nodes[a.node_id]?.title ?? a.target}</strong>
        <span class="attempt-chips">
          ${costBadge}
          ${pinned ? html`<span class="status-chip pinned_replay">Pinned</span>` : nothing}
          <span class="status-chip ${a.outcome === 'succeeded' ? 'succeeded' : 'blocked'}">${a.outcome}</span>
        </span>
      </div>
      <div class="run-meta">${this.all ? `${a.pipeline_id} · ` : ''}${new Date(a.dispatched_at).toLocaleString()}</div>
      <div class="run-meta">${a.model} · ${a.attempt_id}</div>
      ${usageLine ? html`<div class="run-meta">${usageLine}</div>` : nothing}
      ${a.output_png_sha256 ? html`<div class="node-thumb-wrap">
        <img class="node-thumb" src="/api/v1/blobs/${a.output_png_sha256}/png" loading="lazy" alt=${a.target}>
      </div>` : nothing}
      ${a.error ? html`<p class="draft-error">${a.error}</p>` : nothing}
    </article>`;
  }

  private renderSpendSummary(attempts: AttemptRecord[]) {
    if (!attempts.length) return nothing;
    const s = summarizeAttemptsSpend(attempts);
    return html`<div class="spend-summary">
      <span>Est. spend: <strong>${formatUsd(s.last24hUsd)}</strong> (24h) · <strong>${formatUsd(s.totalUsd)}</strong> total (${s.totalCalls} ${s.totalCalls === 1 ? 'call' : 'calls'})</span>
      ${s.maybeBilledCalls > 0 ? html`<span class="cost-chip warn">${s.maybeBilledCalls} maybe billed</span>` : nothing}
      ${s.unknownCostCalls > 0 ? html`<span class="cost-chip unknown">${s.unknownCostCalls} unpriced</span>` : nothing}
    </div>`;
  }

  render() {
    const matches = (r: { pipeline_id: string }) => this.all || r.pipeline_id === this.pipeline;
    const runs = this.runs.filter(matches);
    const attempts = this.attempts.filter(matches);
    const byId = new Map(runs.map(run => [run.run_id, run]));
    const preparations = new Map<string, RunRecord>();
    const grouped = new Set<string>();
    for (const attempt of attempts) {
      const prep = byId.get(attempt.preparation_run_id ?? '');
      if (prep && byId.has(attempt.run_id) && prep.run_id !== attempt.run_id) {
        preparations.set(attempt.run_id, prep);
        grouped.add(prep.run_id);
      }
    }

    return html`
      <div class="history-tabs">
        <button aria-pressed=${!this.paid} class=${!this.paid ? 'active' : ''} @click=${() => this.paid = false}>Runs</button>
        <button aria-pressed=${this.paid} class=${this.paid ? 'active' : ''} @click=${() => this.paid = true}>Paid attempts</button>
      </div>
      <select aria-label="History filter" @change=${(e: Event) => this.all = (e.target as HTMLSelectElement).value === 'all'}>
        <option value="current">Current pipeline · ${this.pipeline}</option>
        <option value="all">All pipelines</option>
      </select>
      ${this.paid
        ? attempts.length
          ? html`${this.renderSpendSummary(attempts)}${repeat(attempts, a => a.attempt_id, a => this.renderAttempt(a))}`
          : html`<p>No paid dispatches archived.</p>`
        : runs.length ? repeat(runs.filter(r => !grouped.has(r.run_id)), r => r.run_id,
            r => this.renderRun(r, preparations.get(r.run_id))) : html`<p>No runs recorded yet.</p>`}
    `;
  }
}
