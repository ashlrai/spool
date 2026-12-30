import { join } from 'node:path'
import { expect, test, visit } from './app'
import { calm, demo } from './demo'

const idle=(page:Parameters<typeof visit>[0])=>page.getByRole('region',{name:'Idle places'})
const shot=(page:Parameters<typeof visit>[0],name:string)=>process.env.SPOOL_TEST_SHOTS?
  page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,name+'.png')}):Promise.resolve()

test('Live marks an idle place with why, and a working place without one',async({page})=>{
  await demo(page)
  await visit(page,'Live')
  await expect(page.locator('h1')).toHaveText('Live')
  // A working place is on the timeline and has no idle reason.
  await expect(page.locator('.laneNames')).toContainText('Opus 5.6 high')
  await expect(idle(page)).not.toContainText('Opus 5.6 high')
  await expect(page.locator('.laneNow')).not.toContainText('Its allowance is used up')
  const row=idle(page).getByRole('listitem').filter({hasText:'GPT-6.3-Astra'})
  await expect(row).toHaveCount(1)
  await expect(row).toContainText('Idle')
  await expect(row).toContainText('Its allowance is used up')
  for(const theme of ['light','dark'] as const){
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    await shot(page,'live-idle-'+theme)
  }
})

test('Live says when no job was waiting but open issues with the loop label were there',async({page})=>{
  await demo(page,{snapshot:{...calm.snapshot,idle_why:{grok:'open_issue'},
    queue:{...calm.snapshot.queue,jobs:[],away:[],counts:{},consumer_active:false}}})
  await visit(page,'Live')
  const row=idle(page).getByRole('listitem').filter({hasText:'Grok 4.7'})
  await expect(row).toHaveCount(1)
  await expect(row).toContainText('Idle')
  await expect(row).toContainText('No job was waiting, but open issues with the loop\'s label were there')
})
