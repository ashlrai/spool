// The built page, straight from disk. No server to start, no port to share, so
// any number of test files can run side by side.
import { expect, test as base, type Page } from '@playwright/test'
import { join } from 'node:path'

export { expect }
export const test = base.extend({
  context: async ({context, baseURL}, use) => {
    await context.route(baseURL+'/**', route => {
      const {pathname} = new URL(route.request().url())
      return route.fulfill({path: join('dist', pathname === '/' ? 'index.html' : decodeURIComponent(pathname))})
    })
    await use(context)
  },
})

/** Open any page by name through the command search, which reaches them all. */
export async function visit(page: Page, name: string) {
  await page.getByRole('button', {name: 'Search and commands'}).click()
  await page.getByLabel('Search views, agents and jobs').fill(name)
  await page.keyboard.press('Enter')
}

/** Home, whatever its headline says now. */
export const home=(page:Page)=>page.getByRole('group',{name:'Agents at work'})

// A page looks again after some seconds. This moves its clock there, so a test
// waits only for the change itself. The clock must be installed before the page.
const quick=expect.configure({timeout:400})
export const soon=(page:Page,look:(expect:typeof quick)=>Promise<void>)=>expect(async()=>{
  await page.clock.fastForward(5000)
  await look(quick)
}).toPass({intervals:[50],timeout:20_000})
