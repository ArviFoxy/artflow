import { html, nothing } from 'lit';
import { attemptCost, formatUsd } from './cost';
import { providerIcon } from './node-icons';
import { modelLabel, nodeProvider } from './node-ui';
import type { AttemptRecord, CostEstimate, ResolvedNode } from './types';

export function generationIdentity(node: ResolvedNode, estimate?: CostEstimate) {
  const provider = nodeProvider(node);
  return html`<div class="generation" data-provider=${provider} id="generation-info">
    ${providerIcon(provider)}
    <div class="generation-model">
      <strong>${modelLabel(provider, node.params.model)}</strong>
    </div>
    <div class="estimate">
      ${estimate ? html`<span>Est. per request</span>
        <strong title="Rates as of ${estimate.rate_as_of}">${formatUsd(estimate.estimated_usd)}</strong>`
        : html`<span>Cost estimate unavailable</span>`}
    </div>
  </div>`;
}

export function generationUsage(attempt: AttemptRecord) {
  const { usage, cost_estimate: cost } = attempt;
  if (!usage) {
    const label = attemptCost(attempt);
    return label ? html`<p>${label}</p>` : nothing;
  }
  const row = (label: string, tokens?: number, usd?: number) =>
    tokens ? html`<tr><th scope="row">${label}</th><td>${tokens.toLocaleString()}</td>
      ${cost ? html`<td>${usd == null ? '—' : formatUsd(usd)}</td>` : nothing}</tr>` : nothing;
  return html`
    <table class="token-usage">
      <thead><tr><th scope="col">Usage</th><th scope="col">Tokens</th>
        ${cost ? html`<th scope="col">Est. USD</th>` : nothing}</tr></thead>
      <tbody>
        ${row('Text input', usage.input_text_tokens, cost?.input_text_usd)}
        ${row('Image input', usage.input_image_tokens, cost?.input_image_usd)}
        ${row(usage.thoughts_tokens ? 'Text + thinking' : 'Text output',
          (usage.output_text_tokens ?? 0) + (usage.thoughts_tokens ?? 0), cost?.output_text_usd)}
        ${row('Image output', usage.output_image_tokens, cost?.output_image_usd)}
      </tbody>
      <tfoot><tr><th scope="row">Total</th><td>${usage.total_tokens?.toLocaleString() ?? '—'}</td>
        ${cost ? html`<td>${formatUsd(cost.estimated_usd)}</td>` : nothing}</tr></tfoot>
    </table>
    <p class="rate-source">${cost ? `${cost.matched_model} rates · ${cost.rate_as_of}` : 'Cost estimate unavailable'}</p>`;
}
