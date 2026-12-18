import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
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
  await noteCard.click();
  const cardTa = noteCard.locator('textarea.card-inline-text');
  const inspectorTa = page.locator('.sidebar textarea');
  await expect(cardTa).toBeVisible();
  await expect(inspectorTa).toBeVisible();

  // Typing on card updates inspector live; Discard restores both.
  await cardTa.fill('Updated prompt with {{color}}.');
  await expect(inspectorTa).toHaveValue('Updated prompt with {{color}}.');
  await noteCard.getByRole('button', { name: 'Discard' }).click();
  await expect(cardTa).toHaveValue('Initial note tinted {{color}}.\n');
  await expect(inspectorTa).toHaveValue('Initial note tinted {{color}}.\n');

  // Edit color_a inline, Save & commit -> real Git commit created, tint_a becomes stale, tint_b stays fresh!
  const colorA = page.locator('[data-node="color_a"]');
  await colorA.locator('input.card-hex-input').fill('#ef4444');
  await colorA.getByRole('button', { name: 'Save & commit' }).click();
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
  await page.getByRole('button', { name: 'Run with all stale dependencies' }).click();
  await expect(page.locator('[data-node="strict_val"]')).toHaveClass(/\bstatus-failed\b/, {
    timeout: 10_000,
  });
  await expect(page.locator('.sidebar [role="status"]')).toContainText(/coverage|failed/i);
  errors.assertNoErrors();
});
