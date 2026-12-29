import { defineConfig } from '@playwright/test'

const chrome = process.env.SPOOL_TEST_CHROME
// Safari's engine on a Mac and Chrome's elsewhere, as in the app itself.
const webkit = !chrome && process.platform === 'darwin'

export default defineConfig({
  testDir: './tests',
  globalSetup: './tests/browser.ts',
  forbidOnly: !!process.env.CI,
  timeout: 60_000,
  expect: {timeout: 12_000},
  fullyParallel: true,
  workers: Number(process.env.SPOOL_TEST_WORKERS) || '50%',
  reporter: [['list'],['./tests/check-evidence.ts']],
  use: {
    // Answered from `dist` by tests/app.ts. Nothing listens there.
    baseURL: 'http://127.0.0.1:1421',
    viewport: {width:1440,height:930},
    colorScheme: 'light',
    reducedMotion: 'reduce',
    launchOptions: {executablePath:chrome},
    // WebKit does not know these permissions and copies without them.
    permissions: webkit ? [] : ['clipboard-read', 'clipboard-write'],
    browserName: webkit ? 'webkit' : 'chromium',
    screenshot: 'only-on-failure',
    trace: 'off',
  },
})
