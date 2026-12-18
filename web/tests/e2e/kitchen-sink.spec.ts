import { expect, test } from '@playwright/test';
import { assertUiInvariants, attachErrorCollector, saveSheet } from '../helpers/invariants.ts';
import { startFixtureServer, type FixtureServer } from '../helpers/server.ts';
import { touchDrag, touchPinch, touchTap } from '../helpers/touch.ts';

let srv: FixtureServer;

test.beforeAll(async () => {
  srv = await startFixtureServer({ fixture: 'kitchen-sink', buildTarget: 'showcase:sheet' });
});

test.afterAll(async () => {
  await srv?.stop();
});

async function readStageTransform(page: import('@playwright/test').Page) {
  const transform = await page.locator('.canvas-stage').evaluate((el) => el.style.transform);
  const m = transform.match(/translate\(([-\d.]+)px,\s*([-\d.]+)px\)\s*scale\(([-\d.]+)\)/);
  if (!m) throw new Error(`Unexpected stage transform: ${transform}`);
  return { x: Number(m[1]), y: Number(m[2]), scale: Number(m[3]) };
}

test('desktop and split-screen layout, hidden toggle, pan/zoom, and deselect', async ({ page }) => {
  const errors = attachErrorCollector(page);
  await page.goto(srv.url);
  await expect(page.locator('.node-card')).toHaveCount(20);
  await expect(page.locator('[data-node="extra_a"] textarea.card-inline-text')).toBeVisible();
  await expect(page.locator('[data-node="notes"] textarea.card-inline-yaml')).toBeVisible();

  await assertUiInvariants(page, { checkOverlaps: true, checkGroups: true, checkClipping: true });
  await saveSheet(page, 'e2e-kitchen-sink-desktop', false);

  // Toggle hidden nodes on -> 2 hidden alpha-bleed cards appear with dashed borders, still clean.
  const eyeBtn = page.locator('button.eye-toggle');
  await expect(eyeBtn).toContainText('2 hidden');
  await eyeBtn.click();
  await expect(page.locator('.node-card')).toHaveCount(22);
  await expect(page.locator('.node-card.hidden-node-revealed')).toHaveCount(2);
  await assertUiInvariants(page, { checkOverlaps: true, checkGroups: true, checkClipping: true });
  await eyeBtn.click();
  await expect(page.locator('.node-card')).toHaveCount(20);

  // Mouse cursor-anchored wheel zoom keeps the graph point under the cursor stationary.
  const wrapBox = (await page.locator('.canvas-wrap').boundingBox())!;
  const cursorX = wrapBox.x + wrapBox.width * 0.6;
  const cursorY = wrapBox.y + wrapBox.height * 0.4;
  const before = await readStageTransform(page);
  const graphX = (cursorX - wrapBox.x - before.x) / before.scale;
  const graphY = (cursorY - wrapBox.y - before.y) / before.scale;
  await page.mouse.move(cursorX, cursorY);
  await page.mouse.wheel(0, -180);
  await expect
    .poll(async () => (await readStageTransform(page)).scale)
    .toBeGreaterThan(before.scale);
  const after = await readStageTransform(page);
  expect(Math.abs(after.x + graphX * after.scale - (cursorX - wrapBox.x))).toBeLessThan(2);
  expect(Math.abs(after.y + graphY * after.scale - (cursorY - wrapBox.y))).toBeLessThan(2);

  // Select node, verify split-screen layout with inspector, then Escape & background-click deselect.
  await page.locator('[data-node="sheet"]').click();
  await expect(page.locator('.sidebar')).toBeVisible();
  await page.setViewportSize({ width: 960, height: 720 });
  await expect(page.locator('.sidebar .preview-box img')).toBeVisible();
  await expect(page.locator('.run-controls')).toContainText('Runs locally');
  await expect(page.locator('.estimate')).toHaveCount(0);
  await saveSheet(page, 'e2e-kitchen-sink-split', false);

  await page.keyboard.press('Escape');
  await expect(page.locator('.sidebar')).toBeHidden();

  await page.locator('.canvas-hud button[title="Fit graph"]').click();
  await page.locator('[data-node="geom"] .node-activate').click();
  await expect(page.locator('.sidebar')).toBeVisible();
  // Background click deselects.
  await page.mouse.click(wrapBox.x + 12, wrapBox.y + 12);
  await expect(page.locator('.sidebar')).toBeHidden();

  errors.assertNoErrors();
});

test.describe('mobile viewport and real touch gestures', () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test('card-origin touch pan, graph pinch zoom (not page zoom), and mobile focus transfer', async ({
    page,
  }) => {
    const errors = attachErrorCollector(page);
    await page.goto(srv.url);
    await expect(page.locator('.node-card')).toHaveCount(20);
    await expect(page.locator('[data-node="extra_a"] textarea.card-inline-text')).toBeVisible();

    // 1. Touch drag starting on a card pans the graph without selecting the card.
    const startCard = page.locator('[data-node="sheet"]');
    const cardBox = (await startCard.boundingBox())!;
    const beforePan = await readStageTransform(page);
    await touchDrag(
      page,
      { x: cardBox.x + cardBox.width / 2, y: cardBox.y + cardBox.height / 2 },
      { x: cardBox.x + cardBox.width / 2 + 90, y: cardBox.y + cardBox.height / 2 + 60 },
      10
    );
    await expect.poll(async () => (await readStageTransform(page)).x).not.toBe(beforePan.x);
    await expect(page.locator('.sidebar')).toBeHidden();

    // 2. Two-finger pinch zooms the graph canvas while keeping browser page visualViewport.scale at 1.
    const beforePinch = await readStageTransform(page);
    await touchPinch(page, { x: 195, y: 400 }, 35, 110, 12);
    await expect
      .poll(async () => (await readStageTransform(page)).scale)
      .toBeGreaterThan(beforePinch.scale * 1.4);
    const pageScale = await page.evaluate(() => window.visualViewport?.scale ?? 1);
    expect(pageScale).toBeCloseTo(1, 2);

    // 3. Tapping an inline text card opens full-screen inspector and transfers focus out of hidden canvas.
    const fit = (await page.getByTitle('Fit graph').boundingBox())!;
    await touchTap(page, { x: fit.x + fit.width / 2, y: fit.y + fit.height / 2 });
    await expect.poll(async () => (await readStageTransform(page)).scale).toBe(beforePan.scale);
    const extraCard = page.locator('[data-node="extra_a"] textarea.card-inline-text');
    const eb = (await extraCard.boundingBox())!;
    await touchTap(page, { x: eb.x + eb.width / 2, y: eb.y + eb.height / 2 });
    await expect(page.locator('.sidebar')).toBeVisible();
    await expect(page.locator('.sidebar textarea')).toBeVisible();
    const focusInsideCanvas = await page.evaluate(
      () => !!document.activeElement?.closest('.canvas-wrap')
    );
    expect(focusInsideCanvas).toBe(false);
    await saveSheet(page, 'e2e-mobile-inspector', false);

    // 4. Close inspector and open a Color Studio node on mobile.
    await page.getByLabel('Close panel').click();
    await expect(page.locator('.sidebar')).toBeHidden();
    const colorCard = page.locator('[data-node="color_a"]');
    const cb = (await colorCard.boundingBox())!;
    await touchTap(page, { x: cb.x + cb.width / 2, y: cb.y + cb.height / 2 });
    await expect(page.locator('.sidebar color-studio')).toBeVisible();
    await expect(page.locator('.run-node')).toBeInViewport({ ratio: 1 });
    await saveSheet(page, 'e2e-mobile-color-studio', false);
    await page.getByRole('button', { name: 'Expand wheel' }).click();
    await expect(page.getByRole('button', { name: 'Compact wheel' })).toBeVisible();
    expect(await page.locator('.panel-body').evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);

    errors.assertNoErrors();
  });
});

test('draft borders flag invalid edits without moving labels or neighbors', async ({ page }) => {
  const errors = attachErrorCollector(page);
  await page.goto(srv.url);
  const color = page.locator('[data-node="color_a"]');
  const beta = page.locator('[data-node="color_b"]');
  await expect(color.locator('input')).toHaveValue('#ffd91a');
  const before = await color.boundingBox();
  const label = beta.locator('.kind-label');
  const labelBefore = await label.boundingBox();
  await color.locator('input').fill('#ef4444');
  await beta.locator('input').fill('#z');
  await expect(page.locator('.node-card.dirty')).toHaveCount(2);
  await expect(beta).toHaveClass(/\binvalid\b/);
  await expect(beta.locator('.node-activate')).toHaveAccessibleDescription(/Invalid draft/);
  expect(await label.boundingBox()).toEqual(labelBefore);
  expect(await color.boundingBox()).toEqual(before);
  await assertUiInvariants(page, { checkGroups: true, checkOverlaps: true });
  await page.locator('[data-node="sheet"] .node-activate').click();
  await expect(page.locator('.run-node')).toBeDisabled();
  await expect(page.locator('.run-blocker button')).toHaveCount(2);
  await expect(page.locator('.run-blocker')).toContainText('Alpha color');
  await page.locator('.run-blocker').getByRole('button', { name: 'Beta color' }).click();
  await expect(page.locator('.hex-field')).toHaveValue('#z');
  await page.getByLabel('Close panel').click();
  await page.getByRole('button', { name: '2 unsaved drafts' }).click();
  const invalid = page.locator('#drafts section').filter({ hasText: 'Beta color' });
  await expect(invalid.locator('.primary')).toBeDisabled();
  await invalid.getByText('Discard').press('Enter');
  await expect(page.locator('.sidebar')).toBeHidden();
  await page.locator('#drafts .jump').click();
  await expect(page.getByLabel('Hex color', { exact: true })).toHaveValue('#ef4444');
  await page.locator('.save-footer').getByText('Discard').click();
  await page.locator('.hex-field').fill('#z');
  await expect(page.locator('.hex-field')).toHaveAttribute('aria-invalid', 'true');
  await page.locator('.save-footer').getByText('Discard').click();
  await expect(page.locator('.hex-field')).toHaveValue('#ffd91a');
  await expect(page.locator('.hex-field')).toHaveAttribute('aria-invalid', 'false');
  errors.assertNoErrors();
});

test('historical cards isolate live values and recover from an unavailable snapshot', async ({ page }) => {
  const errors = attachErrorCollector(page);
  await page.goto(srv.url);
  const scalar = page.locator('[data-node="scale_factor"] input[type=number]');
  const light = page.locator('[data-node="light"]');
  await scalar.fill('9');
  await light.locator('.node-activate').click();
  await page.getByLabel('Azimuth degrees').fill('24');
  await page.locator('[data-node="color_a"] input').fill('#ef4444');
  await expect(page.locator('.node-card.dirty')).toHaveCount(3);
  await page.getByRole('button', { name: 'History' }).click();
  await page.route('**/api/v1/runs/*', route => route.fulfill({ body: 'invalid' }), { times: 1 });
  await expect(page.locator('.spend-summary')).toHaveCount(0);
  await page.locator('.run-summary').first().click();
  await expect(page.locator('.historical')).toContainText('Could not load');
  await page.getByRole('button', { name: 'Retry' }).click();
  await expect(scalar).toHaveValue('6.5');
  await expect(scalar).toBeDisabled();
  await expect(light.locator('.angle-values')).toContainText('132°');
  await expect(page.locator('[data-node="color_a"]')).toContainText('#ffd91a');
  await expect(page.locator('.node-card.dirty')).toHaveCount(0);
  await light.locator('.node-activate').click();
  await expect(page.locator('.sidebar')).toContainText('Not executed in this run');
  await expect(page.locator('.sidebar')).toContainText('132');
  await page.getByText('Back to live').click();
  await expect(scalar).toHaveValue('9');
  await expect(light.locator('.angle-values')).toContainText('24°');
  await expect(page.locator('.node-card.dirty')).toHaveCount(3);
  errors.assertNoErrors();
});

test('keyboard focus reveals offscreen cards without scrolling the canvas or HUD', async ({ page }) => {
  const errors = attachErrorCollector(page);
  await page.setViewportSize({ width: 850, height: 720 });
  await page.goto(srv.url);
  await expect(page.locator('.node-card')).toHaveCount(20);
  await page.keyboard.press('0');
  await expect(page.locator('.zoom-level')).toHaveText('100%');
  const hud = page.locator('.canvas-hud');
  const start = await hud.boundingBox();
  const backdrop = page.locator('[data-node="backdrop"] .node-activate');
  await expect(backdrop).not.toBeInViewport();
  for (let i = 0; i < 60; i++) {
    await page.keyboard.press('Tab');
    if (await backdrop.evaluate(el => el.matches(':focus'))) break;
  }
  await expect(backdrop).toBeFocused();
  await expect(backdrop).toBeInViewport({ ratio: 1 });
  expect(await hud.boundingBox()).toEqual(start);
  expect(await page.locator('.canvas-wrap').evaluate(el => [el.scrollTop, el.scrollLeft])).toEqual([0, 0]);
  await page.keyboard.press('Space');
  await expect(page.locator('.sidebar')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(backdrop).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.locator('.sidebar')).toBeVisible();
  await page.keyboard.press('Escape');
  await page.keyboard.press('f');
  await expect.poll(async () => (await readStageTransform(page)).scale).toBeLessThan(1);
  errors.assertNoErrors();
});

test('docked and phone layouts keep editing, navigation and history actions visible', async ({ page }) => {
  const errors = attachErrorCollector(page);
  await page.setViewportSize({ width: 760, height: 800 });
  await page.goto(srv.url);
  const color = page.locator('[data-node="color_a"]');
  await expect(color.locator('input')).toHaveValue('#ffd91a');
  const original = await readStageTransform(page);
  await color.locator('.node-activate').click();
  await page.locator('.hex-field').fill('#ef4444');
  await expect(page.locator('.save-footer')).toBeInViewport({ ratio: 1 });
  await expect(page.locator('.palette')).toBeInViewport({ ratio: 1 });
  expect((await readStageTransform(page)).scale).toBe(original.scale);
  await page.getByTitle('Focus selected').click();
  for (const width of [1440, 960, 850, 760, 701, 650, 390]) {
    await page.setViewportSize({ width, height: 720 });
    for (const selector of ['.history-toggle', '.panel-top button', '.save-footer .primary', '.hex-field']) {
      await expect(page.locator(selector)).toBeInViewport({ ratio: 1 });
    }
    if (width >= 700) {
      await expect(color).toBeInViewport({ ratio: 1 });
      await assertUiInvariants(page, { checkGroups: true, checkOverlaps: true });
    } else {
      await expect(color).toBeHidden();
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(width);
  }
  await page.locator('.history-toggle').click();
  await page.locator('.run-summary').first().click();
  await expect(page.getByText('Back to live')).toBeInViewport({ ratio: 1 });
  await expect(page.getByLabel('Close panel')).toBeInViewport({ ratio: 1 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  await page.getByLabel('Close panel').click();
  await expect(page.locator('.history-toggle')).toBeFocused();
  errors.assertNoErrors();
});

test('middle mouse and Space drag across a card pan without activating it', async ({ page }) => {
  const errors = attachErrorCollector(page);
  await page.goto(srv.url);
  const card = page.locator('[data-node="light"] .node-activate');
  await card.focus();
  for (const button of ['middle', 'left'] as const) {
    const box = (await card.boundingBox())!;
    const before = await readStageTransform(page);
    if (button === 'left') await page.keyboard.down('Space');
    await page.mouse.move(box.x + 10, box.y + 5);
    await page.mouse.down({ button });
    await page.mouse.move(box.x + 40, box.y + 25, { steps: 5 });
    await page.mouse.up({ button });
    if (button === 'left') await page.keyboard.up('Space');
    await expect.poll(async () => (await readStageTransform(page)).x).toBeCloseTo(before.x + 30, 0);
    await expect(page.locator('.sidebar')).toBeHidden();
  }
  errors.assertNoErrors();
});

test('YAML uses a single diagnostic for the editor and draft actions', async ({ page }) => {
  const errors = attachErrorCollector(page);
  await page.goto(srv.url);
  await page.locator('[data-node="geom"] .node-activate').click();
  await page.locator('.cm-content').click();
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.insertText('radius: [');
  await expect(page.getByRole('alert')).toHaveCount(1);
  await expect(page.getByRole('alert')).toHaveText(/^Line 1, column \d+/);
  await expect(page.locator('.save-footer .primary')).toBeDisabled();
  await page.getByRole('button', { name: 'Discard' }).click();
  await expect(page.getByRole('alert')).toHaveCount(0);
  errors.assertNoErrors();
});
