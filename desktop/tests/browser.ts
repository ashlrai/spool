// Look for the browser once. Without it, every test would fail for a reason of
// its own, and the way to get it would be lost among them.
import { chromium } from '@playwright/test'

export default async () => {
  const executablePath = process.env.SPOOL_TEST_CHROME || undefined
  try {
    await (await chromium.launch({executablePath})).close()
  } catch (error) {
    throw new Error('These tests need a browser that starts. Install one with: cd desktop && ' +
      'npx playwright install --with-deps chromium. Or name yours in SPOOL_TEST_CHROME. ' +
      String(error).split('\n')[0])
  }
}
