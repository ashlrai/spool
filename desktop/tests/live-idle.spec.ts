import { join } from 'node:path'
import { expect, test, visit } from './app'
import { calm, demo, snapshot } from './demo'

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

test('Live says that nobody runs the queue, and counts no place of an account that is busy',async({page})=>{
  const {local}=snapshot.workers
  const now={...snapshot,queue:{...snapshot.queue}}
  await demo(page,{get snapshot(){return now}})
  await visit(page,'Live')
  const row=(name:string)=>idle(page).getByRole('listitem').filter({hasText:name})
  const says=async(text:string)=>{
    await page.reload()
    await visit(page,'Live')
    await expect(row('Gemma 12B')).toContainText(text)
  }
  Object.assign(now.queue,{consumer_active:false,kept:null})
  await says('Nobody runs the queue')
  // What keeps an agent from any job still comes first.
  await expect(row('GPT-6.3-Astra')).toContainText('Its allowance is used up')
  Object.assign(now.queue,{kept:{error:'It ended at once.'}})
  await says('Nobody runs the queue')
  Object.assign(now.queue,{kept:{error:null,waits:'The standby finishes what it began. Then this computer goes on.'}})
  await says('Another computer works on the queue')
  Object.assign(now.queue,{consumer_active:true,kept:{error:null},stopping:true})
  await says('The queue starts no more jobs for now')
  now.queue.stopping=false
  await says('No waiting job may go there')
  // Another agent of its account has all of its places. That is no idle place.
  now.workers={...now.workers,local:{...local,blocked:'no free slots in group cedar',funding:{...local.funding,free_slots:0}}}
  await page.reload()
  await visit(page,'Live')
  await expect(row('GPT-6.3-Astra')).toHaveCount(1)
  await expect(row('Gemma 12B')).toHaveCount(0)
})
