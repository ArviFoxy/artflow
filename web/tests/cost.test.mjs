import test from 'node:test';
import assert from 'node:assert/strict';
import { attemptCost, formatUsd, formatUsageSummary, summarizeAttemptsSpend } from '../src/cost.ts';

test('formatUsd adapts precision cleanly across cents and dollars', () => {
  assert.equal(formatUsd(0), '$0.00');
  assert.equal(formatUsd(0.0042), '$0.0042');
  assert.equal(formatUsd(0.03188), '$0.032');
  assert.equal(formatUsd(0.1356), '$0.136');
  assert.equal(formatUsd(1.842), '$1.84');
});

test('formatUsageSummary renders modality token breakdowns concisely', () => {
  assert.equal(
    formatUsageSummary({
      input_text_tokens: 50,
      input_image_tokens: 560,
      output_image_tokens: 1120,
      thoughts_tokens: 200,
    }),
    '50 text + 560 img in · 1,120 img out · 200 text/thinking out'
  );
  assert.equal(formatUsageSummary(null), '');
});

test('summarizeAttemptsSpend separates priced, unpriced, and maybe-billed attempts', () => {
  const now = new Date().toISOString();
  const old = new Date(Date.now() - 48 * 60 * 60 * 1000).toISOString();
  const s = summarizeAttemptsSpend([
    {
      dispatched_at: now,
      outcome: 'succeeded',
      cost_estimate: { estimated_usd: 0.135 },
    },
    {
      dispatched_at: old,
      outcome: 'succeeded',
      cost_estimate: { estimated_usd: 0.032 },
    },
    {
      dispatched_at: now,
      outcome: 'succeeded',
      cost_estimate: null,
    },
    {
      dispatched_at: now,
      outcome: 'unknown',
      cost_estimate: null,
    },
    {
      dispatched_at: now,
      outcome: 'rejected',
      cost_estimate: null,
    },
  ]);
  assert.equal(s.total_calls, 3);
  assert.equal(s.last_24h_calls, 2);
  assert.ok(Math.abs(s.last_24h_usd - 0.135) < 1e-6);
  assert.ok(Math.abs(s.total_usd - 0.167) < 1e-6);
  assert.equal(s.unknown_cost_calls, 1);
  assert.equal(s.maybe_billed_calls, 1);
});

test('uncertain costs never become confirmed spend or free calls', () => {
  const preflight_cost_estimate = { estimated_usd: 0.035 };
  assert.equal(attemptCost({ outcome: 'unknown', preflight_cost_estimate }), 'Maybe billed (~$0.035)');
  assert.equal(attemptCost({ outcome: 'dispatched' }), 'Maybe billed');
  assert.equal(attemptCost({ outcome: 'succeeded', preflight_cost_estimate }), 'Unpriced');
  assert.equal(attemptCost({ outcome: 'rejected', preflight_cost_estimate }), '');
  assert.equal(formatUsd(0.000001), '<$0.0001');
});
