import { test } from 'node:test';
import assert from 'node:assert/strict';
import { errorSummary, historyEntries, recordedAttempt } from '../src/history.ts';

function run(run_id, minute) {
  return {
    run_id, pipeline_id: 'p', target: 'node:paint', graph: { targets: {} },
    started_at: `2026-12-16T10:0${minute}:00Z`,
  };
}

test('history joins receipts by id and interleaves independent runs in dispatch order', () => {
  const prep = run('prep', 1);
  const local = run('local', 2);
  const execution = run('image', 3);
  const offline = run('offline', 5);
  const queued = run('pending', 6);
  const entries = historyEntries([local, prep, offline, queued, execution], [
    { attempt_id: 'a', run_id: 'image', preparation_run_id: 'prep', dispatched_at: execution.started_at },
    { attempt_id: 'b', run_id: 'unfinished', preparation_run_id: 'pending', dispatched_at: queued.started_at },
  ]);
  assert.deepEqual(entries.map(e => e.key), ['b', 'offline', 'a', 'local']);
  assert.equal(entries[0].run, undefined);
  assert.equal(entries[0].preparation, queued);
  assert.equal(entries[2].run, execution);
  assert.equal(entries[2].preparation, prep);
});

test('timeline errors keep the provider response status and redacted message', () => {
  const prefix = 'API HTTP 429: ';
  const message = 'Limit exceeded for [REDACTED]';
  assert.equal(errorSummary(prefix + JSON.stringify({ error: { message } })), prefix + message);
  assert.equal(errorSummary(prefix + '{'), prefix + '{');
});

test('recorded generation metadata follows execution or replay, never a newer attempt', () => {
  const attempts = ['latest', 'original'].map(id => ({
    attempt_id: id, run_id: 'run-' + id, pipeline_id: 'p', node_id: 'paint',
  }));
  const record = { ...run('run-original', 1), nodes: { paint: { metrics: {} } } };
  assert.equal(recordedAttempt(attempts, record, 'paint'), attempts[1]);
  record.run_id = 'local';
  assert.equal(recordedAttempt(attempts, record, 'paint'), undefined);
  for (const key of ['pinned_attempt', 'preview_attempt']) {
    record.nodes.paint.metrics = { [key]: 'original' };
    assert.equal(recordedAttempt(attempts, record, 'paint'), attempts[1]);
  }
});
