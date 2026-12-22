// Look for the browser once. Without it, every test would fail for a reason of
// its own, and the way to get it would be lost among them.
import * as playwright from '@playwright/test'

export default async ({projects}: playwright.FullConfig) => {
  const {browserName = 'chromium'} = projects[0].use
  // It names a Chromium. The tests start after this and read it again.
  if (browserName !== 'chromium') delete process.env.SPOOL_TEST_CHROME
  try {
    await (await playwright[browserName].launch({executablePath: process.env.SPOOL_TEST_CHROME || undefined})).close()
  } catch (error) {
    throw new Error('These tests need a browser that starts. Install one with: cd desktop && ' +
      `npx playwright install --with-deps ${browserName}. ` +
      (browserName === 'chromium' ? 'Or name yours in SPOOL_TEST_CHROME. ' : '') + String(error).split('\n')[0])
  }
}
