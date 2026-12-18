import type { AttemptRecord, ProviderUsage } from './types';

export function formatUsd(usd: number): string {
  if (!Number.isFinite(usd) || usd <= 0) return '$0.00';
  if (usd < 0.0001) return '<$0.0001';
  if (usd >= 1) return `$${usd.toFixed(2)}`;
  if (usd >= 0.01) return `$${usd.toFixed(3)}`;
  return `$${usd.toFixed(4)}`;
}

function approximateUsd(usd: number) {
  const value = formatUsd(usd);
  return value.startsWith('<') ? value : '~' + value;
}

export function attemptCost(attempt: AttemptRecord) {
  if (attempt.outcome === 'succeeded') {
    return attempt.cost_estimate ? approximateUsd(attempt.cost_estimate.estimated_usd) : 'Unpriced';
  }
  if (attempt.outcome === 'unknown' || attempt.outcome === 'dispatched') {
    const estimate = attempt.preflight_cost_estimate;
    return estimate ? `Maybe billed (${approximateUsd(estimate.estimated_usd)})` : 'Maybe billed';
  }
  return '';
}

export function formatUsageSummary(usage?: ProviderUsage | null): string {
  if (!usage) return '';
  const parts: string[] = [];
  const inText = usage.input_text_tokens ?? 0;
  const inImg = usage.input_image_tokens ?? 0;
  if (inText > 0 && inImg > 0) {
    parts.push(`${inText.toLocaleString()} text + ${inImg.toLocaleString()} img in`);
  } else if (inImg > 0) {
    parts.push(`${inImg.toLocaleString()} img in`);
  } else if (inText > 0) {
    parts.push(`${inText.toLocaleString()} text in`);
  }
  if ((usage.output_image_tokens ?? 0) > 0) {
    parts.push(`${usage.output_image_tokens!.toLocaleString()} img out`);
  }
  const outText = (usage.output_text_tokens ?? 0) + (usage.thoughts_tokens ?? 0);
  if (outText > 0) {
    parts.push(`${outText.toLocaleString()} text/thinking out`);
  }
  if (!parts.length && (usage.total_tokens ?? 0) > 0) {
    parts.push(`${usage.total_tokens!.toLocaleString()} tokens`);
  }
  return parts.join(' · ');
}

export function summarizeAttemptsSpend(attempts: AttemptRecord[]) {
  const cutoff24h = Date.now() - 24 * 60 * 60 * 1000;
  let last24hUsd = 0;
  let last24hCalls = 0;
  let totalUsd = 0;
  let totalCalls = 0;
  let unknownCostCalls = 0;
  let maybeBilledCalls = 0;
  for (const a of attempts) {
    const in24h = Date.parse(a.dispatched_at) >= cutoff24h;
    if (a.outcome === 'succeeded') {
      totalCalls++;
      if (in24h) last24hCalls++;
      if (a.cost_estimate) {
        totalUsd += a.cost_estimate.estimated_usd;
        if (in24h) last24hUsd += a.cost_estimate.estimated_usd;
      } else {
        unknownCostCalls++;
      }
    } else if (a.outcome === 'unknown' || a.outcome === 'dispatched') {
      maybeBilledCalls++;
    }
  }
  return {
    last_24h_usd: last24hUsd,
    last_24h_calls: last24hCalls,
    total_usd: totalUsd,
    total_calls: totalCalls,
    unknown_cost_calls: unknownCostCalls,
    maybe_billed_calls: maybeBilledCalls,
  };
}
