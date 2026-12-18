import { expect, test } from '@playwright/test';
import { assertUiInvariants, attachErrorCollector, saveSheet } from '../helpers/invariants.ts';

test.describe('Isolated node card gallery & invariants', () => {
  for (const sheet of ['cards-text', 'cards-controls', 'cards-status'] as const) {
    test(`sheet "${sheet}" renders cleanly with zero overflow, clipping, or socket drift`, async ({
      page,
    }) => {
      const errors = attachErrorCollector(page);
      await page.goto(`/harness.html?sheet=${sheet}`);
      await expect(page.locator('.node-card').first()).toBeVisible();
      if (sheet === 'cards-text') {
        // Wait for async source drafts to hydrate inline textareas.
        await expect(page.locator('[data-fixture="text-empty-editable"] textarea')).toBeVisible();
        await expect(page.locator('[data-fixture="yaml-wrapping-lines"] textarea')).toBeVisible();
        await expect(page.locator('[data-node="literal"]')).toHaveAttribute('data-kind', 'inline');
        await expect(page.locator('[data-node="fmt_full"]')).toHaveAttribute('data-kind', 'transform');
        await expect(page.locator('[data-node="extra_empty"] .kind-label')).toHaveText('TXT');
        await expect(page.locator('[data-fixture="yaml-wrapping-lines"] .kind-label')).toHaveText('YAML');
      }
      if (sheet === 'cards-status') {
        for (const provider of ['google', 'openai', 'studio']) {
          const card = page.locator(`[data-provider="${provider}"]`).first();
          await expect(card.locator('.kind-icon')).toHaveAccessibleName(/AI generator/);
          await expect(card.locator('.model-name')).toBeVisible();
        }
      }
      await assertUiInvariants(page, { checkClipping: true });
      await saveSheet(page, sheet);
      errors.assertNoErrors();
    });
  }

  test('status, selection and reduced motion preserve card labels and socket positions', async ({ page }) => {
    const errors = attachErrorCollector(page);
    await page.goto('/harness.html?sheet=cards-status');
    const card = page.locator('[data-node="paint_run"]');
    await expect(card).toBeVisible();
    const animation = () => card.evaluate(el => getComputedStyle(el, '::before').animationName);
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    expect(await animation()).toBe('running-glow');
    await page.emulateMedia({ reducedMotion: 'reduce' });
    expect(await animation()).toBe('none');

    const states = await card.evaluate(async el => {
      const host = el.closest('graph-node') as import('../../src/graph-node').GraphNode;
      const samples = [];
      for (const status of ['idle', 'running', 'failed', 'unknown', 'blocked', 'succeeded'] as const) {
        host.status = status;
        host.selected = status === 'unknown';
        host.stale = status === 'succeeded';
        await host.updateComplete;
        const style = getComputedStyle(el);
        samples.push({
          status, color: style.borderColor, outline: style.outlineStyle,
          boxes: [el, ...el.querySelectorAll('.node-title,.kind-label,.sock-dot,.model-name')]
            .map(item => item.getBoundingClientRect().toJSON()),
        });
      }
      return samples;
    });
    for (const state of states) expect(state.boxes, state.status).toEqual(states[0].boxes);
    expect(new Set(states.map(state => state.color)).size).toBe(states.length);
    expect(states.find(s => s.status === 'unknown')?.outline).toBe('solid');
    await expect(card.locator('.node-activate')).toHaveAccessibleDescription(/Stale render/);
    await assertUiInvariants(page);
    errors.assertNoErrors();
  });

  test('inline text editing marks dirty, discards cleanly, and saves through NodeDraftStore', async ({
    page,
  }) => {
    const errors = attachErrorCollector(page);
    await page.goto('/harness.html?fixture=text-empty-editable');
    const card = page.locator('.node-card[data-node="extra_empty"]');
    const textarea = card.locator('textarea.card-inline-text');
    await expect(textarea).toHaveAttribute('placeholder', 'Empty');

    const label = card.locator('.kind-label');
    const before = await label.boundingBox();
    await textarea.fill('Add rim lighting');
    await expect(card).toHaveClass(/\bdirty\b/);
    await expect(card.locator('.node-activate')).toHaveAccessibleDescription('Unsaved draft');
    expect(await label.boundingBox()).toEqual(before);

    // Discard restores clean state.
    await page.getByRole('button', { name: 'Discard' }).click();
    await expect(textarea).toHaveValue('');
    await expect(card).not.toHaveClass(/\bdirty\b/);

    // Edit and save pushes through DraftTransport.save().
    await textarea.fill('Crisp silhouette');
    await page.getByRole('button', { name: 'Save & commit' }).click();
    await expect(card).not.toHaveClass(/\bdirty\b/);
    const saved = await page.evaluate(
      () => (window as unknown as { __harnessSaved: Array<{ value: unknown }> }).__harnessSaved
    );
    expect(saved).toHaveLength(1);
    expect(saved[0].value).toBe('Crisp silhouette');

    await assertUiInvariants(page);
    errors.assertNoErrors();
  });

  test('inline color swatch validates hex and blocks saving invalid values', async ({ page }) => {
    const errors = attachErrorCollector(page);
    await page.goto('/harness.html?fixture=color-swatch-valid');
    const card = page.locator('.node-card[data-node="color_primary"]');
    const hexInput = card.locator('input.card-hex-input');
    await expect(hexInput).toHaveValue('#ffd91a');

    await hexInput.fill('#nothex');
    await expect(page.locator('.draft-error')).toContainText('six-digit hex');
    await expect(page.getByRole('button', { name: 'Save & commit' })).toBeDisabled();

    await hexInput.fill('#38bdf8');
    await expect(page.locator('.draft-error')).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Save & commit' })).toBeEnabled();

    await assertUiInvariants(page);
    errors.assertNoErrors();
  });

  test('inline scalar slider updates draft value', async ({ page }) => {
    const errors = attachErrorCollector(page);
    await page.goto('/harness.html?fixture=scalar-bounded');
    const card = page.locator('.node-card[data-node="scalar_a"]');
    const numInput = card.locator('input[type="number"]');
    await expect(numInput).toHaveValue('6.5');

    await numInput.fill('9.5');
    await expect(card).toHaveClass(/\bdirty\b/);
    await page.getByRole('button', { name: 'Save & commit' }).click();
    await expect(card).not.toHaveClass(/\bdirty\b/);
    errors.assertNoErrors();
  });
});

test('unbounded scalar has no slider and an incomplete value cannot commit the previous number', async ({ page }) => {
  const errors = attachErrorCollector(page);
  await page.goto('/harness.html?fixture=scalar-unbounded');
  const number = page.getByLabel('Numeric value');
  await expect(page.getByRole('slider')).toHaveCount(0);
  await number.fill('9');
  await number.fill('');
  await number.blur();
  await expect(number).toHaveAttribute('aria-invalid', 'true');
  await expect(page.getByText('Save & commit')).toBeDisabled();
  await page.getByText('Discard').click();
  await expect(number).toHaveValue('42');
  errors.assertNoErrors();
});
