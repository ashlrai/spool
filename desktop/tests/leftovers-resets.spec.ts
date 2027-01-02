import { join } from 'node:path'
import { expect, test, visit } from './app'
import { demo, snapshot } from './demo'

const leftovers=(page:Parameters<typeof visit>[0])=>page.locator('section.leftovers')
const plan=(page:Parameters<typeof visit>[0],name:string)=>leftovers(page).locator('.leftAtReset li').filter({hasText:name})
const shot=(page:Parameters<typeof visit>[0],name:string)=>process.env.SPOOL_TEST_SHOTS?
  page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,name+'.png'),animations:'disabled'}):Promise.resolve()

test('each plan on the leftovers page says what it left at its last reset and over four weeks',async({page})=>{
  await demo(page)
  await visit(page,'Usage')
  const claude=plan(page,'Claude subscription'),google=plan(page,'Antigravity'),codex=plan(page,'Codex subscription')
  await expect(claude).toContainText('3% left at its last reset')
  await expect(claude).toContainText('8% on average over four weeks')
  await expect(codex).toContainText('0% left at its last reset')
  await expect(codex).toContainText('4% on average over four weeks')
  await expect(google).toContainText('not read yet')
  await expect(google).not.toContainText('0%')
  await leftovers(page).scrollIntoViewIfNeeded()
  for(const theme of ['light','dark'] as const){
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    await shot(page,'leftovers-resets-'+theme)
  }
})

test('what was read long before a reset is the most that was left',async({page})=>{
  await demo(page,{snapshot:{...snapshot,windows:{...snapshot.windows,'claude-week':{...snapshot.windows['claude-week'],at_resets:{last_bps:900,last_at_most:true,average_bps:550,average_at_most:true,under_goal:false,read:2,unread:0}}}}})
  await visit(page,'Usage')
  const claude=plan(page,'Claude subscription')
  await expect(claude).toContainText('at most 9% left at its last reset, at most 6% on average over four weeks')
})

test('an unread reset is not averaged as zero',async({page})=>{
  await demo(page,{snapshot:{...snapshot,windows:{...snapshot.windows,'claude-week':{...snapshot.windows['claude-week'],at_resets:{last_bps:null,average_bps:800,under_goal:false,read:3,unread:1}}}}})
  await visit(page,'Usage')
  const claude=plan(page,'Claude subscription')
  await expect(claude).toContainText('last reset not read')
  await expect(claude).toContainText('8% on average over four weeks')
  await expect(claude).not.toContainText('0%')
})
