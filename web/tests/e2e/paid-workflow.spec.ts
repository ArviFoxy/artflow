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
    await expect(page.locator('.run-blocker')).toContainText('Google Paint');
    await page.locator('.run-blocker').getByRole('button', { name: 'Google Paint' }).click();
    await expect(page.locator('.sidebar .run-blocker')).toContainText('--secret google=');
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
    await expect(runBtn).toHaveText('Generate');
    await expect(page.locator('.generation img')).toHaveAttribute('src', '/providers/gemini.svg');
    await expect(page.locator('.estimate')).toHaveText('Cost estimate unavailable');
    await expect(runBtn).toBeEnabled();
    let refreshes = 0;
    page.on('request', r => {
      if (r.url().endsWith('/api/v1/project')) refreshes++;
    });
    await runBtn.click();
    await expect(paintOk.locator('img.node-thumb')).toBeVisible({ timeout: 10_000 });

    await expect(runBtn).toHaveText('Generate again');
    await expect(page.locator('.sidebar [role="status"]')).toContainText('$0.136');
    await page.getByText('Metadata', { exact: true }).click();
    await expect(page.locator('.token-usage tbody tr')).toHaveCount(3);
    await expect(page.locator('.token-usage tfoot td')).toHaveText(['1,730', '$0.136']);
    await page.getByText('Metadata', { exact: true }).click();
    expect(refreshes).toBe(1);
    let attempts = await getAttempts();
    expect(attempts.filter((a) => a.node_id === 'paint_ok')).toHaveLength(1);
    expect(attempts[0].outcome).toBe('succeeded');

    // 2. Running downstream node reuses paint_ok with 0 extra paid attempts.
    await page.getByTitle('Fit graph').click();
    await page.locator('[data-node="study"]').click();
    await runBtn.click();
    await expect(page.locator('[data-node="study"] img.node-thumb')).toBeVisible({
      timeout: 10_000,
    });
    await expect(page.locator('.run-result')).toHaveText('Run complete');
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
    await page.getByTitle('Fit graph').click();
    await page.locator('[data-node="paint_oai_gen"]').click();
    await expect(page.locator('.generation img')).toHaveAttribute('src', '/providers/chatgpt.svg');
    await expect(page.locator('.generation-model')).toHaveText('gpt-image-2.6-sunburst');
    await expect(page.locator('.estimate strong')).toHaveText('$0.032');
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
    await paintOk.locator('.node-activate').click();
    await expect(page.locator('.preview-meta')).toContainText('Inputs changed');
    await expect(page.locator('.preview-meta')).toContainText('Generate again to refresh');
    await expect(page.locator('.preview-box')).toHaveCSS('outline-color',
      await paintOk.evaluate(el => getComputedStyle(el).borderColor));
    await page.getByTitle('Fit graph').click();
    await saveSheet(page, 'e2e-stale-preview', false);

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
    await expect(page.locator('[data-node="paint_drop"]')).toHaveClass(/status-unknown/);
    await expect(page.locator('[data-node="paint_429"]')).toHaveClass(/status-failed/);
    await expect(runBtn).toHaveText('Send another request');
    await page.getByRole('button', { name: 'View in history' }).click();
    await expect(page.locator('.spend-totals strong')).toHaveText(['$0.303', '$0.303', '4']);
    await expect(page.locator('.spend-summary')).toContainText('1 maybe billed');
    await expect(page.locator('.spend-summary')).toContainText('1 unpriced');
    await expect(page.locator('.attempt.active')).toContainText('unknown');
    await expect(page.locator('.attempt.active')).toContainText('Maybe billed');
    await expect(page.locator('.attempt.active')).toBeFocused();
    await expect(page.locator('.attempt', { hasText: 'OpenAI Generate' })).toContainText('~$0.032');
    await expect(page.locator('.attempt', { hasText: 'OpenAI Edit' })).toContainText('Unpriced');
    await expect(page.locator('.attempt', { hasText: 'Google 429' })).toContainText('[REDACTED]');
    await expect(page.locator('.attempt', { hasText: 'Google Bad PNG' }).locator('.run-summary > img')).toHaveCount(0);
    await assertUiInvariants(page, { checkOverlaps: true, checkGroups: true });
    await saveSheet(page, 'e2e-paid-attempts-costs', false);
    await expect(page.locator('.run-item:not(.attempt)')).toHaveCount(1);
    await expect(page.locator('.attempt')).toHaveCount(attempts.length);
    await expect(page.getByLabel('History filter')).toHaveValue('current');
    await expect(page.locator('.run-summary')).toHaveCount(attempts.length + 1);
    await expect(page.getByText('View preparation')).toHaveCount(attempts.length);
    await expect(page.locator('.run-item.active .provenance code')).toHaveText(/^[a-f0-9]{7}$/);
    await expect(page.locator('.run-item.active .provenance')).toContainText('Live');
    await page.locator('.attempt.active').getByText('View preparation').click();
    await expect(page.locator('.attempt.active')).toContainText('Viewing preparation');
    await expect(page.locator('[data-node="paint_drop"]')).toHaveClass(/status-prepared/);
    await page.getByText('Back to live').click();
    await expect(page.locator('.node-card')).toHaveCount(10);
    await assertUiInvariants(page, { checkOverlaps: true, checkGroups: true, checkClipping: true });
    await saveSheet(page, 'e2e-paid-workflow', false);
    errors.assertNoErrors();
  } finally {
    await srv.stop();
  }
});

test('one dispatch shows elapsed time and its mobile history link selects the exact attempt', async ({ page }) => {
  const srv = await startFixtureServer({
    fixture: 'paid-workflow', server: 'ui_test_server', extraArgs: ['--arm-mock-secrets'],
  });
  let release!: () => void;
  const holdDispatch = new Promise<void>(resolve => { release = resolve; });
  try {
    const errors = attachErrorCollector(page);
    let dispatches = 0;
    await page.route('**/api/v1/run', async route => {
      if (route.request().postDataJSON().prep_id) {
        dispatches++;
        await holdDispatch;
      }
      await route.continue();
    });
    await page.goto(srv.url);
    await page.locator('[data-node="paint_oai_gen"]').click();
    const action = page.locator('.run-node');
    await action.click();
    await expect(action).toBeDisabled();
    await expect(action).toHaveText(/Generating… [1-9]\d*s/);
    const generator = page.locator('[data-node="paint_oai_gen"]');
    await expect(generator).toHaveClass(/status-running/);
    release();
    await expect(action).toHaveText('Generate again');
    await expect(generator).toHaveClass(/status-succeeded/);
    expect(dispatches).toBe(1);
    const archive = await (await page.request.get(`${srv.url}/api/v1/attempts`)).json();
    const id = archive.attempts[0].attempt_id;
    await page.getByTitle('Fit graph').click();
    await page.locator('[data-node="study"]').click();
    await expect(page.locator('.run-blocker')).toHaveText(/Google Paint/);
    await page.locator('.run-blocker button').click();
    await action.click();
    await expect(action).toHaveText('Generate again');

    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`${srv.url}/attempts/${id}`);
    const focused = page.locator('.attempt.active');
    await expect(focused).toBeFocused();
    await expect(focused).toHaveAttribute('data-attempt', id);
    await expect(focused).toBeInViewport({ ratio: 1 });
    await expect(focused.locator('.kind-icon')).toHaveAccessibleName('OpenAI ChatGPT AI generator');
    await expect(page.locator('.spend-exclusions')).toHaveCount(0);
    await expect(page.locator('.attempt')).toHaveCount(2);
    await expect(page.locator('.run-item').first()).toContainText('Google Paint');
    expect(await page.locator('.panel-body').evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
    await focused.locator('.run-summary').click();
    await expect(page.locator('.run-item.active')).toContainText('Viewing');
    await page.getByLabel('Close panel').click();
    await page.locator('[data-node="paint_oai_gen"] .node-activate').click();
    await page.getByText('Metadata', { exact: true }).click();
    await expect(page.locator('.token-usage tfoot')).toContainText('$0.032');
    await expect(page.locator('.run-node')).toHaveCount(0);
    errors.assertNoErrors();
  } finally {
    release();
    await srv.stop();
  }
});

test('History scopes spend and keeps a dispatched attempt visible without a finished run', async ({ page }) => {
  const srv = await startFixtureServer({
    fixture: 'paid-workflow', server: 'ui_test_server', extraArgs: ['--arm-mock-secrets'],
  });
  try {
    const errors = attachErrorCollector(page);
    await page.goto(srv.url);
    await page.locator('[data-node="paint_oai_gen"]').click();
    await page.locator('.run-node').click();
    await expect(page.locator('.run-result')).toContainText('Generation complete');

    // Exercise an interrupted dispatch and a second pipeline without sending more requests.
    const { attempts: [image], spend_summary } = await (await page.request.get(`${srv.url}/api/v1/attempts`)).json();
    const interrupted = {
      attempt_id: 'interrupted', pipeline_id: image.pipeline_id, node_id: image.node_id,
      run_id: 'unfinished', provider: image.provider, model: image.model, outcome: 'dispatched',
      dispatched_at: new Date(Date.parse(image.dispatched_at) + 1000).toISOString(),
      preflight_cost_estimate: image.preflight_cost_estimate,
    };
    const other = {
      ...image, pipeline_id: 'other', attempt_id: 'other-image', run_id: 'other-run',
      preparation_run_id: null, cost_estimate: null,
    };
    await page.route('**/api/v1/attempts', route => route.fulfill({ json: {
      attempts: [interrupted, image, other],
      spend_summary: { ...spend_summary, total_calls: 2, unknown_cost_calls: 1, maybe_billed_calls: 1 },
    } }));
    await page.route('**/api/v1/project', async route => {
      const response = await route.fetch();
      const project = await response.json();
      project.lockfiles[image.pipeline_id] = { pins: { output: { attempt_id: image.attempt_id } } };
      await route.fulfill({ response, json: project });
    });
    await page.reload();
    await page.locator('[data-node="paint_oai_gen"]').click();
    await expect(page.locator('.run-node')).toBeDisabled();
    await expect(page.locator('[data-node="paint_oai_gen"]')).toHaveClass(/status-dispatched/);
    await page.getByRole('button', { name: 'View in history' }).click();
    const active = page.locator('.attempt.active');
    await expect(active).toBeFocused();
    await expect(active).toHaveAttribute('data-attempt', 'interrupted');
    await expect(active).toContainText('Maybe billed');
    await expect(active.locator('button.run-summary')).toHaveCount(0);
    await expect(page.locator('.attempt')).toHaveCount(2);
    await expect(page.locator('.pinned_replay')).toHaveText('Pinned');
    await expect(page.locator('.spend-totals strong')).toHaveText(['$0.032', '$0.032', '1']);
    await expect(page.locator('.spend-summary')).not.toContainText('unpriced');
    await page.getByLabel('History filter').selectOption('all');
    await expect(page.locator('.attempt')).toHaveCount(3);
    await expect(page.locator('.spend-totals strong')).toHaveText(['$0.032', '$0.032', '2']);
    await expect(page.locator('.spend-summary')).toContainText('1 unpriced');
    errors.assertNoErrors();
  } finally {
    await srv.stop();
  }
});
