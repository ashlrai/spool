// The built page, straight from disk. No server to start, no port to share, so
// any number of test files can run side by side.
import { test as base } from '@playwright/test'
import { join } from 'node:path'

export { expect } from '@playwright/test'
export const test = base.extend({
  context: async ({context, baseURL}, use) => {
    await context.route(baseURL+'/**', route => {
      const {pathname} = new URL(route.request().url())
      return route.fulfill({path: join('dist', pathname === '/' ? 'index.html' : decodeURIComponent(pathname))})
    })
    await use(context)
  },
})
