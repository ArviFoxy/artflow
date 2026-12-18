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
  await saveSheet(page, 'e2e-kitchen-sink-split', false);

  await page.keyboard.press('Escape');
  await expect(page.locator('.sidebar')).toBeHidden();

  await page.locator('.canvas-hud button[title="Fit graph"]').click();
  await page.locator('[data-node="geom"]').click();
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
    await page.locator('.canvas-hud button[title="Fit graph"]').click();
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
    await saveSheet(page, 'e2e-mobile-color-studio', false);

    errors.assertNoErrors();
  });
});
