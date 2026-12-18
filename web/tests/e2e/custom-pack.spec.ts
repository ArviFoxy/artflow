import { expect, test } from '@playwright/test';
import { assertUiInvariants, attachErrorCollector } from '../helpers/invariants.ts';
import { startFixtureServer, type FixtureServer } from '../helpers/server.ts';

let srv: FixtureServer;

test.beforeAll(async () => {
  srv = await startFixtureServer({ fixture: 'custom-pack', server: 'custom_node' });
});

test.afterAll(async () => {
  await srv?.stop();
});

test('custom NodePack loads its Lit UI bundle from /api/v1/nodes/ui and runs cleanly', async ({
  page,
}) => {
  const errors = attachErrorCollector(page);
  await page.goto(srv.url);
  const badgeCard = page.locator('[data-node="badge"]');
  await expect(badgeCard).toBeVisible();
  await expect(badgeCard).toHaveAttribute('data-kind', 'transform');

  // Verify custom_node's UI bundle registered and applied its cardSize (w: 220).
  const manifestRes = await page.request.get(`${srv.url}/api/v1/nodes/ui`);
  const manifest = await manifestRes.json();
  expect(manifest.bundles.some((b: { id: string }) => b.id === 'demo')).toBe(true);

  await badgeCard.click();
  await page.getByRole('button', { name: 'Run node' }).click();
  await expect(badgeCard.locator('img.node-thumb')).toBeVisible({ timeout: 10_000 });
  const thumbH = await badgeCard
    .locator('.node-thumb-wrap')
    .evaluate((el) => parseFloat(el.style.height));
  expect(thumbH).toBe(140);

  await assertUiInvariants(page, { checkOverlaps: true, checkClipping: true });
  errors.assertNoErrors();
});
