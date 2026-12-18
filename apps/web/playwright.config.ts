import { defineConfig, devices } from '@playwright/test';

// E2E smoke suite (phase 9, issue #13). It runs against the production
// build served by `nuxt preview` on a fixed port, so build first:
// `npm run build && npm run test:e2e`. Specs must not need a real
// backend or database; API calls are mocked with `page.route`.
const PORT = 4173;
const BASE_URL = `http://127.0.0.1:${PORT}`;

export default defineConfig({
  testDir: './e2e',
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 2 : 0,
  reporter: process.env.CI ? [['github'], ['html', { open: 'never' }]] : 'list',
  use: {
    baseURL: BASE_URL,
    trace: 'on-first-retry',
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
  webServer: {
    command: `npm run preview -- --port=${PORT} --host=127.0.0.1`,
    url: BASE_URL,
    reuseExistingServer: !process.env.CI,
    timeout: 120_000,
  },
});
