import { defineConfig } from '@playwright/test'

const chrome = process.env.SPOOL_TEST_CHROME

export default defineConfig({
  testDir: './tests',
  globalSetup: './tests/browser.ts',
  forbidOnly: !!process.env.CI,
  timeout: 60_000,
  expect: {timeout: 12_000},
  fullyParallel: true,
  workers: Number(process.env.SPOOL_TEST_WORKERS) || '50%',
  reporter: 'list',
  use: {
    // Answered from `dist` by tests/app.ts. Nothing listens there.
    baseURL: 'http://127.0.0.1:1421',
    viewport: {width:1440,height:930},
    colorScheme: 'light',
    reducedMotion: 'reduce',
    launchOptions: {executablePath:chrome},
    permissions: ['clipboard-read', 'clipboard-write'],
    // Safari's engine on a Mac and Chrome's elsewhere, as in the app itself.
    browserName: chrome || process.platform !== 'darwin' ? 'chromium' : 'webkit',
    screenshot: 'only-on-failure',
    trace: 'off',
  },
})
