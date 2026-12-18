import { expect, test } from '@playwright/test';
import { assertUiInvariants, attachErrorCollector, saveSheet } from '../helpers/invariants.ts';
import { startFixtureServer, type FixtureServer } from '../helpers/server.ts';

test('offline paid viewer disables paid execution without secrets', async ({ page }) => {
  const srv = await startFixtureServer({ fixture: 'paid-workflow', server: 'ui_test_server' });
  try {
    const errors = attachErrorCollector(page);
    await page.goto(srv.url);
    await page.locator('[data-node="study"]').click();
    await expect(page.getByText('Run node')).toBeDisabled();
    await expect(page.locator('.billing')).toContainText('Google Paint');
    await page.getByText('Open upstream provider').click();
    await expect(page.locator('.sidebar .billing')).toContainText('--secret google=');
    await expect(
      page.getByRole('button', { name: 'Generate', exact: true })
    ).toBeDisabled();
    const attempts = await (await page.request.get(`${srv.url}/api/v1/attempts`)).json();
    expect(attempts.attempts).toHaveLength(0);
    errors.assertNoErrors();
  } finally {
    await srv.stop();
  }
});

test('armed paid workflow exercises wiremock Google/OpenAI success, replay, stale, history diff, and errors', async ({
  page,
}) => {
  const srv: FixtureServer = await startFixtureServer({
    fixture: 'paid-workflow',
    server: 'ui_test_server',
    extraArgs: ['--arm-mock-secrets'],
  });
  try {
    const errors = attachErrorCollector(page, {
      allowHttpStatus: (url, status) => url.endsWith('/api/v1/run') && status === 400,
    });
    await page.goto(srv.url);
    await expect(page.locator('.node-card')).toHaveCount(10);

    const getAttempts = async () =>
      ((await (await page.request.get(`${srv.url}/api/v1/attempts`)).json()).attempts ?? []) as Array<{
        node_id: string;
        outcome: string;
        provider: string;
        provider_request_id: string | null;
        error: string | null;
        output_png_sha256: string | null;
      }>;

    // 1. One-click run on Google paid node dispatches via wiremock and renders PNG.
    const paintOk = page.locator('[data-node="paint_ok"]');
    await paintOk.click();
    const runBtn = page.locator('.run-node');
    await expect(runBtn).toHaveText('Generate · 1 paid request');
    await expect(page.locator('.cost-hint')).toContainText('Pricing unavailable for mock-ok');
    await expect(runBtn).toBeEnabled();
    let refreshes = 0;
    page.on('request', r => {
      if (r.url().endsWith('/api/v1/project')) refreshes++;
    });
    await runBtn.click();
    await expect(paintOk.locator('img.node-thumb')).toBeVisible({ timeout: 10_000 });

    await expect(runBtn).toHaveText('Generate again · 1 paid request');
    await expect(page.locator('.sidebar [role="status"]')).toContainText('$0.136');
    expect(refreshes).toBe(1);
    let attempts = await getAttempts();
    expect(attempts.filter((a) => a.node_id === 'paint_ok')).toHaveLength(1);
    expect(attempts[0].outcome).toBe('succeeded');

    // 2. Running downstream node reuses paint_ok with 0 extra paid attempts.
    await page.locator('[data-node="study"]').click();
    await runBtn.click();
    await expect(page.locator('[data-node="study"] img.node-thumb')).toBeVisible({
      timeout: 10_000,
    });
    attempts = await getAttempts();
    expect(attempts.filter((a) => a.node_id === 'paint_ok')).toHaveLength(1);

    // 3. Clicking Run on paint_ok a second time forces a second sample & populates Previous versions.
    await paintOk.click();
    await runBtn.click();
    await expect
      .poll(async () => (await getAttempts()).filter((a) => a.node_id === 'paint_ok').length)
      .toBe(2);
    const prevVersionBtn = page.locator('.sidebar .versions .version > button').first();
    await expect(prevVersionBtn).toBeVisible();
    await prevVersionBtn.click();
    await page.getByRole('button', { name: 'Enlarge comparison' }).click();
    const dialog = page.getByRole('dialog');
    await expect(dialog.locator('time')).toHaveCount(2);
    await expect(dialog.locator('.dimensions')).toHaveText(['48 × 48 px', '48 × 48 px']);
    await dialog.getByText('4×').click();
    await dialog.getByText('Pixelated').click();
    await dialog.getByLabel('light background').click();
    await expect(dialog.locator('.comparison-image.bg-light.pan')).toHaveCount(2);
    await expect(dialog.locator('img').first()).toHaveCSS('image-rendering', 'pixelated');
    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(page.locator('.sidebar')).toBeVisible();

    // 4. OpenAI text-only generation (JSON, priced model) and image-attached edit (multipart, unpriced model).
    await page.locator('[data-node="paint_oai_gen"]').click();
    await expect(page.locator('.cost-hint')).toContainText('Est. ~$0.032 / request');
    await runBtn.click();
    await expect(page.locator('[data-node="paint_oai_gen"] img.node-thumb')).toBeVisible({
      timeout: 10_000,
    });
    await expect(page.locator('.sidebar [role="status"]')).toContainText('$0.032');

    await page.getByTitle('Fit graph').click();
    await page.locator('[data-node="paint_oai_edit"]').click();
    await runBtn.click();
    await expect(page.locator('[data-node="paint_oai_edit"] img.node-thumb')).toBeVisible({
      timeout: 10_000,
    });

    // 5. Upstream prompt edit marks paint_ok stale while keeping its last good image visible.
    const promptCard = page.locator('[data-node="prompt_ok"]');
    await promptCard.locator('textarea.card-inline-text').fill('Updated badge prompt.');
    await page.locator('.draft-toggle').click();
    await page.locator('#drafts').getByRole('button', { name: 'Save & commit' }).click();
    await expect(paintOk).toHaveClass(/\bstale\b/);
    await expect(paintOk.locator('img.node-thumb')).toBeVisible();

    // 6. Error paths: Google 429 (redacted), OpenAI 500 (redacted), Bad PNG (rejected), Drop (unknown, 1 call).
    for (const errNode of ['paint_429', 'paint_oai_500', 'paint_bad', 'paint_drop']) {
      await page.getByTitle('Fit graph').click();
      await page.locator(`[data-node="${errNode}"]`).click();
      await runBtn.click();
      await expect
        .poll(async () => (await getAttempts()).some((a) => a.node_id === errNode))
        .toBe(true);
    }

    attempts = await getAttempts();
    const byNode = (id: string) => attempts.filter((a) => a.node_id === id);

    expect(byNode('paint_oai_gen')[0].provider_request_id).toMatch(/^oai-mock-/);
    expect(byNode('paint_oai_edit')[0].provider_request_id).toMatch(/^oai-mock-/);

    const a429 = byNode('paint_429')[0];
    expect(a429.outcome).toBe('rejected');
    expect(a429.error).toContain('[REDACTED]');
    expect(a429.error).not.toContain('test-google-secret-key');

    const a500 = byNode('paint_oai_500')[0];
    expect(a500.outcome).toBe('rejected');
    expect(a500.error).toContain('[REDACTED]');
    expect(a500.error).not.toContain('test-openai-secret-key');

    expect(byNode('paint_bad')[0].outcome).toBe('rejected');
    expect(byNode('paint_drop')).toHaveLength(1);
    expect(byNode('paint_drop')[0].outcome).toBe('unknown');

    await expect(page.getByRole('alert')).toContainText('provider may have billed');
    await expect(runBtn).toHaveText('Send another paid request');
    await page.getByRole('button', { name: 'View attempt' }).click();
    await expect(page.locator('.spend-summary')).toContainText('Est. spend:');
    await expect(page.locator('.spend-summary')).toContainText('1 maybe billed');
    await expect(page.locator('.spend-summary')).toContainText('1 unpriced');
    await expect(page.locator('.attempt.active')).toContainText('unknown');
    await expect(page.locator('.attempt.active')).toContainText('Maybe billed');
    await expect(page.locator('.attempt.active')).toBeFocused();
    await expect(page.locator('.attempt', { hasText: 'OpenAI Generate' })).toContainText('~$0.032');
    await expect(page.locator('.attempt', { hasText: 'OpenAI Edit' })).toContainText('Cost unknown');
    await saveSheet(page, 'e2e-paid-attempts-costs', false);
    await page.getByRole('button', { name: 'Runs', exact: true }).click();
    await expect(page.getByLabel('History filter')).toHaveValue('current');
    await expect(page.locator('.run-summary')).toHaveCount(attempts.length + 1);
    await expect(page.getByText('View preparation')).toHaveCount(attempts.length);
    await expect(page.locator('.run-item.active .provenance code')).toHaveText(/^[a-f0-9]{7}$/);
    await expect(page.locator('.run-item.active .provenance')).toContainText('Live');
    await page.keyboard.press('Escape');
    await assertUiInvariants(page, { checkOverlaps: true, checkGroups: true, checkClipping: true });
    await saveSheet(page, 'e2e-paid-workflow', false);
    errors.assertNoErrors();
  } finally {
    await srv.stop();
  }
});
