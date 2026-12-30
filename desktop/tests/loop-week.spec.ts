import type { Page } from '@playwright/test'
import { expect, home, test, visit } from './app'
import { calm, demo } from './demo'

const now=calm.snapshot.as_of, hour=3600, day=86400
/** A change that landed so many seconds ago, and how long that took from its request. */
const landing=(ago:number,took:number)=>({job:'improve-main-search-'+ago,area:'search',angle:'tests',at:now-ago,asked_at:now-ago-took,state:'landed',title:'Name the row',by:'opus'})
/** A change that takes another one back. Nobody was asked for it. */
const undo=(ago:number)=>({job:'undo-main-search-'+ago,area:'search',angle:'undo',at:now-ago,state:'landed',title:'Take back: Name the row'})
const report=(landings:object[],landed=landings.length)=>({version:1,pool_sha256:calm.snapshot.pool_sha256,as_of:now,running:true,landed,landings})
const week=(page:Page)=>page.getByRole('region',{name:'The week of the loop'})

test('the loop shows how many changes landed in seven days, how many were taken back and the median time to land',async({page})=>{
  await demo(page,{...calm,improve:report([
    // Older than a week, so none of the three counts it.
    landing(8*day,90*hour),undo(7*day+hour),
    landing(6*day,2*hour),undo(5*day),landing(2*day,7*hour),landing(hour,20*60),
  ])})
  await expect(week(page)).toContainText('The improvement loop in the last 7 days')
  await expect(week(page).locator('dl>div')).toHaveText(['Landed3','Taken back1','Median time to land2h 0m'])
})

test('a week in which the loop landed nothing says so',async({page})=>{
  await demo(page,{...calm,improve:report([landing(8*day,hour),undo(7*day+1)])})
  await expect(week(page)).toHaveText('The improvement loop landed nothing in the last 7 days.')
})

test('a record that begins within the week says how far back its numbers go',async({page})=>{
  await demo(page,{...calm,improve:report([landing(2*day,hour),landing(day,2*hour)],148)})
  await expect(week(page)).toContainText('The improvement loop in the last 2d 0h, as far back as its record goes')
  await expect(week(page).locator('dl>div')).toHaveText(['Landed2','Taken back0','Median time to land1h 30m'])
})

test('a factory whose queue never had a job of the loop does not ask about it',async({page})=>{
  const {snapshot}=calm, queue={...snapshot.queue,away:[],jobs:snapshot.queue.jobs.filter(job=>job.id==='fix-the-rounding-of-totals')}
  let asked=0
  await demo(page,{snapshot:{...snapshot,queue},get improve(){asked++;return report([])}})
  await expect(home(page)).toBeVisible()
  await expect(page.getByTitle('fix-the-rounding-of-totals')).toBeVisible()
  await expect(week(page)).toHaveCount(0)
  // By then whatever Home asks for has been asked.
  await visit(page,'Live')
  await expect(home(page)).toHaveCount(0)
  expect(asked).toBe(0)
})
