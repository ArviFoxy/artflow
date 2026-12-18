import { expect, test } from '@playwright/test';
import { attachErrorCollector, saveSheet } from '../helpers/invariants.ts';
import { touchDrag } from '../helpers/touch.ts';

test.describe('Standalone widgets gallery & interactions', () => {
  test('renders all standalone widgets cleanly on desktop and mobile', async ({ page }) => {
    const errors = attachErrorCollector(page);
    await page.goto('/harness.html?sheet=widgets');
    await expect(page.locator('direction-dial svg')).toBeVisible();
    await expect(page.locator('color-studio')).toBeVisible();
    await expect(page.locator('.cm-editor')).toBeVisible();
    await expect(page.locator('image-comparison')).toBeVisible();
    await saveSheet(page, 'widgets-desktop');

    // Narrow mobile viewport (Color Studio collapses to 1 column via @container).
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(page.locator('color-studio')).toBeVisible();
    const horizontalOverflow = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth
    );
    expect(horizontalOverflow).toBeLessThanOrEqual(2);
    await saveSheet(page, 'widgets-mobile');
    errors.assertNoErrors();
  });

  test('direction-dial handles both mouse drag and real CDP touch drag', async ({ page }) => {
    const errors = attachErrorCollector(page);
    await page.goto('/harness.html?fixture=widget-direction-dial');
    const azInput = page.getByLabel('Azimuth degrees');
    await expect(azInput).toHaveValue('132');

    const azHandle = page.locator('direction-dial svg g[data-axis="azimuth"]').first();
    const box = await azHandle.boundingBox();
    expect(box).not.toBeNull();
    const startX = box!.x + box!.width / 2;
    const startY = box!.y + box!.height / 2;

    // Mouse drag changes azimuth.
    await page.mouse.move(startX, startY);
    await page.mouse.down();
    await page.mouse.move(startX + 45, startY - 25, { steps: 6 });
    await page.mouse.up();
    const afterMouse = Number(await azInput.inputValue());
    expect(afterMouse).not.toBe(132);

    // Real touch drag changes azimuth again.
    const box2 = await azHandle.boundingBox();
    await touchDrag(
      page,
      { x: box2!.x + box2!.width / 2, y: box2!.y + box2!.height / 2 },
      { x: box2!.x + box2!.width / 2 - 50, y: box2!.y + box2!.height / 2 + 20 },
      8
    );
    const afterTouch = Number(await azInput.inputValue());
    expect(afterTouch).not.toBe(afterMouse);
    errors.assertNoErrors();
  });

  test('color-studio switches spaces, picks pipeline swatches, and shows harmonies', async ({
    page,
  }) => {
    const errors = attachErrorCollector(page);
    await page.goto('/harness.html?fixture=widget-color-studio');
    const hexField = page.locator('color-studio .hex-field');
    await expect(hexField).toHaveValue('#ffd91a');

    // Click a pipeline palette swatch.
    await page.locator('color-studio .palette button[title*="Accent"]').click();
    await expect(hexField).toHaveValue('#229b9c');

    // Switch color space to RGB and verify channels update.
    await page.getByLabel('Color space').selectOption('srgb');
    await expect(page.locator('color-studio .channel').first()).toContainText('Red');
    await page.getByRole('button', { name: 'Analogous' }).click();
    await expect(page.locator('color-studio .ramp button')).toHaveCount(11);
    errors.assertNoErrors();
  });

  test('image-comparison opens and closes its full comparison modal', async ({ page }) => {
    const errors = attachErrorCollector(page);
    await page.goto('/harness.html?fixture=widget-image-comparison');
    await page.locator('image-comparison .comparison-open').click();
    const dialog = page.locator('image-comparison dialog.comparison');
    await expect(dialog).toBeVisible();
    await dialog.getByRole('button', { name: 'Close comparison' }).click();
    await expect(dialog).not.toBeVisible();
    errors.assertNoErrors();
  });
});
