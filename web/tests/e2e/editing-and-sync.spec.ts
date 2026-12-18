import { execFileSync } from 'node:child_process';
import { cpSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from '@playwright/test';
import { assertUiInvariants, attachErrorCollector } from '../helpers/invariants.ts';
import { startFixtureServer, type FixtureServer } from '../helpers/server.ts';

let srv: FixtureServer;

test.beforeEach(async () => {
  srv = await startFixtureServer({ fixture: 'editing-and-sync', buildTarget: 'edit:sheet' });
});

test.afterEach(async () => {
  await srv?.stop();
});

test('inline and inspector drafts sync live, commit to Git, isolate siblings, and survive SSE disk edits', async ({
  page,
}) => {
  const errors = attachErrorCollector(page);
  await page.goto(srv.url);
  await expect(page.locator('.node-card')).toHaveCount(9);

  // Click note node so BOTH inline card textarea and inspector textarea are open.
  const noteCard = page.locator('[data-node="note"]');
  await noteCard.locator('.node-activate').click();
  const cardTa = noteCard.locator('textarea.card-inline-text');
  const inspectorTa = page.locator('.sidebar textarea');
  await expect(cardTa).toBeVisible();
  await expect(inspectorTa).toBeVisible();

  // Typing on card updates inspector live; Discard restores both.
  await cardTa.fill('Updated prompt with {{color}}.');
  await expect(inspectorTa).toHaveValue('Updated prompt with {{color}}.');
  await page.locator('.save-footer').getByRole('button', { name: 'Discard' }).click();
  await expect(cardTa).toHaveValue('Initial note tinted {{color}}.\n');
  await expect(inspectorTa).toHaveValue('Initial note tinted {{color}}.\n');

  // Edit color_a inline, Save & commit -> real Git commit created, tint_a becomes stale, tint_b stays fresh!
  const colorA = page.locator('[data-node="color_a"]');
  await colorA.locator('input.card-hex-input').fill('#ef4444');
  await page.locator('.draft-toggle').click();
  await page.locator('#drafts').getByRole('button', { name: 'Save & commit' }).click();
  await expect(colorA).not.toHaveClass(/\bdirty\b/);
  await expect(page.locator('[data-node="tint_a"]')).toHaveClass(/\bstale\b/);
  await expect(page.locator('[data-node="tint_b"]')).not.toHaveClass(/\bstale\b/);

  const commitCount = execFileSync('git', ['rev-list', '--count', 'HEAD'], {
    cwd: srv.repoDir,
    encoding: 'utf8',
  }).trim();
  expect(Number(commitCount)).toBeGreaterThanOrEqual(2);

  // Start an unsaved draft on note, then modify palette.yml externally on disk -> SSE reloads clean color_b
  // while keeping note's unsaved draft untouched.
  await cardTa.fill('Keep my unsaved draft safe!');
  await expect(noteCard).toHaveClass(/\bdirty\b/);
  writeFileSync(join(srv.repoDir, 'edit/palette.yml'), 'a: "#ef4444"\nb: "#a855f7"\n', 'utf8');
  await expect(page.locator('[data-node="color_b"] input.card-hex-input')).toHaveValue('#a855f7', {
    timeout: 10_000,
  });
  await expect(cardTa).toHaveValue('Keep my unsaved draft safe!');
  await expect(noteCard).toHaveClass(/\bdirty\b/);

  await assertUiInvariants(page, { checkOverlaps: true, checkClipping: true });
  errors.assertNoErrors();
});

test('failing local validation node surfaces failed status and error text in UI', async ({
  page,
}) => {
  const errors = attachErrorCollector(page, {
    allowHttpStatus: (url, status) => url.endsWith('/api/v1/run') && status === 400,
  });
  await page.goto(srv.url);
  await page.locator('[data-node="strict_val"]').click();
  await page.getByRole('button', { name: 'Run node' }).click();
  await expect(page.locator('[data-node="strict_val"]')).toHaveClass(/\bstatus-failed\b/, {
    timeout: 10_000,
  });
  await expect(page.locator('.sidebar [role="status"]')).toContainText(/coverage|failed/i);
  errors.assertNoErrors();
});

test('disk updates during History refresh clean sources and expose conflicts without losing drafts', async ({ page }) => {
  const errors = attachErrorCollector(page);
  await page.goto(srv.url);
  const note = page.locator('[data-node="note"] textarea');
  const color = page.locator('[data-node="color_a"] input');
  await note.fill('Local draft');
  await page.locator('.history-toggle').click();
  await page.locator('.run-summary').first().click();
  await expect(page.locator('.historical')).toBeVisible();
  writeFileSync(join(srv.repoDir, 'edit/note.txt'), 'Updated note on disk');
  writeFileSync(join(srv.repoDir, 'edit/palette.yml'), 'a: "#cc6677"\nb: "#334455"\n');
  await page.getByText('Back to live').click();
  await expect(color).toHaveValue('#cc6677');
  await expect(note).toHaveValue('Local draft');
  await page.locator('[data-node="note"] .node-activate').click();
  await page.locator('.save-footer').getByText('Review disk changes', { exact: true }).click();
  await expect(page.locator('.save-footer .conflict')).toContainText('Updated note on disk');
  await expect(page.locator('.save-footer .primary')).toHaveCount(0);
  await page.getByRole('button', { name: 'Reload from disk' }).click();
  await expect(note).toHaveValue('Updated note on disk');
  await color.focus();
  writeFileSync(join(srv.repoDir, 'edit/palette.yml'), 'a: "#55aaff"\nb: "#334455"\n');
  await expect(color).toHaveValue('#55aaff', { timeout: 10_000 });
  await expect(color).toBeFocused();
  errors.assertNoErrors();
});

test('switching pipelines keeps drafts discoverable and History scoped to the current pipeline', async ({ page }) => {
  const errors = attachErrorCollector(page);
  const manifest = join(srv.repoDir, 'artflow.yml');
  const other = join(srv.repoDir, 'other');
  cpSync(join(srv.repoDir, 'edit'), other, { recursive: true });
  const pipeline = join(other, 'pipeline.yml');
  writeFileSync(pipeline, readFileSync(pipeline, 'utf8').replace('id: edit', 'id: other'));
  writeFileSync(manifest, readFileSync(manifest, 'utf8').replace('pipelines:', 'pipelines:\n  other: other/pipeline.yml'));
  await page.goto(srv.url);
  await page.locator('[data-node="note"] textarea').fill('Stay with the original');
  await page.getByLabel('Pipeline', { exact: true }).selectOption('other');
  await expect(page.locator('[data-node="note"] textarea')).toHaveValue(/Initial note/);
  await page.locator('.history-toggle').click();
  await expect(page.locator('.run-summary')).toHaveCount(0);
  await page.getByLabel('History filter').selectOption('all');
  await expect(page.locator('.run-summary')).toHaveCount(1);
  await page.locator('.draft-toggle').click();
  await expect(page.locator('#drafts')).toContainText('Other pipeline');
  await page.locator('#drafts .jump').click();
  await expect(page.getByLabel('Pipeline', { exact: true })).toHaveValue('edit');
  await expect(page.locator('.sidebar textarea')).toHaveValue('Stay with the original');
  errors.assertNoErrors();
});
