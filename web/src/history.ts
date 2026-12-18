import type { AttemptRecord, RunRecord } from './types';

export interface HistoryEntry {
  key: string;
  time: string;
  pipeline: string;
  nodeId: string;
  status: string;
  run?: RunRecord;
  attempt?: AttemptRecord;
  preparation?: RunRecord;
}

/** A dispatch is durable before its run is written. Keep it visible even if the
 * process never finished, and keep standalone offline preparations as runs. */
export function historyEntries(runs: RunRecord[], attempts: AttemptRecord[]): HistoryEntry[] {
  const byId = new Map(runs.map(run => [run.run_id, run]));
  const grouped = new Set<string>();
  const entries: HistoryEntry[] = attempts.map(attempt => {
    const run = byId.get(attempt.run_id);
    const prepId = attempt.preparation_run_id;
    const preparation = prepId && prepId !== attempt.run_id ? byId.get(prepId) : undefined;
    if (run) grouped.add(run.run_id);
    if (preparation) grouped.add(preparation.run_id);
    return {
      key: attempt.attempt_id, time: attempt.dispatched_at, pipeline: attempt.pipeline_id,
      nodeId: attempt.node_id, status: attempt.outcome, run, attempt, preparation,
    };
  });
  for (const run of runs) {
    if (grouped.has(run.run_id)) continue;
    entries.push({
      key: run.run_id, time: run.started_at, pipeline: run.pipeline_id, status: run.status,
      nodeId: run.graph.targets[run.target]?.node ?? run.target.replace(/^node:/, ''), run,
    });
  }
  return entries.sort((a, b) => Date.parse(b.time) - Date.parse(a.time));
}

/** Keep the archived error intact in Details, with a readable message in the timeline. */
export function errorSummary(error: string) {
  const withoutDigest = error.replace(/ \(archived as [0-9a-f]{64}\)/, '');
  const start = error.indexOf('{');
  if (start < 0) return withoutDigest;
  try {
    const message = JSON.parse(error.slice(start))?.error?.message;
    if (typeof message === 'string' && message) return error.slice(0, start) + message;
  } catch {
    // Some providers send plain text or a truncated body.
  }
  return error;
}

export function recordedAttempt(attempts: AttemptRecord[], run: RunRecord, nodeId: string) {
  const metrics = run.nodes[nodeId]?.metrics;
  const source = metrics?.pinned_attempt ?? metrics?.preview_attempt;
  return attempts.find(a => a.pipeline_id === run.pipeline_id && a.node_id === nodeId &&
    (a.run_id === run.run_id || a.attempt_id === source || a.attempt_id === metrics?.attempt_id));
}
