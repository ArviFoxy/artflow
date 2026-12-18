import { defineConfig } from '@playwright/test';

const runningE2eOnly =
  process.argv.includes('--project=e2e') ||
  (process.argv.includes('--project') &&
    process.argv[process.argv.indexOf('--project') + 1] === 'e2e');

export default defineConfig({
  testDir: './tests',
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  workers: process.env.CI ? 2 : undefined,
  reporter: [['list'], ['html', { open: 'never', outputFolder: 'playwright-report' }]],
  outputDir: 'test-results/artifacts',
  use: {
    browserName: 'chromium',
    headless: true,
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
  },
  projects: [
    {
      name: 'components',
      testDir: './tests/components',
      use: {
        baseURL: 'http://127.0.0.1:4177',
        viewport: { width: 1440, height: 960 },
      },
    },
    {
      name: 'e2e',
      testDir: './tests/e2e',
      use: {
        viewport: { width: 1440, height: 900 },
      },
    },
  ],
  ...(runningE2eOnly
    ? {}
    : {
        webServer: {
          command: 'npx vite --host 127.0.0.1 --port 4177 --strictPort',
          url: 'http://127.0.0.1:4177/harness.html',
          reuseExistingServer: !process.env.CI,
          timeout: 15_000,
        },
      }),
});
