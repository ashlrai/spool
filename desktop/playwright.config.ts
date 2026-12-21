import { defineConfig } from '@playwright/test'

export default defineConfig({
  testDir: './tests',
  forbidOnly: !!process.env.CI,
  timeout: 60_000,
  expect: {timeout: 12_000},
  workers: 2,
  reporter: 'list',
  use: {
    baseURL: 'http://127.0.0.1:1421',
    viewport: {width:1440,height:930},
    colorScheme: 'light',
    reducedMotion: 'reduce',
    launchOptions: {executablePath:process.env.SPOOL_TEST_CHROME},
    screenshot: 'only-on-failure',
    trace: 'retain-on-failure',
  },
  webServer: {
    command: 'npm run preview',
    url: 'http://127.0.0.1:1421',
    reuseExistingServer: false,
  },
})
