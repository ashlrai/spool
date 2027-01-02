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

for(const width of [320,390,585,1440])test(`Live keeps long idle names clear of the state and reason at ${width}px`,async({page})=>{
  const s=calm.snapshot,grok=s.workers.grok,title='LongWorkerName'.repeat(6)
  await page.setViewportSize({width,height:820})
  await demo(page,{snapshot:{...s,workers:{...s.workers,grok:{...grok,uses:{...grok.uses!,title}}},
    idle_why:{grok:'open_issue',codex:'limit'},queue:{...s.queue,jobs:[],away:[],counts:{},consumer_active:false}},
    activity:{as_of:s.as_of,since:0,unreadable:0,truncated:false,hands_stopped:false,runs:[]}})
  const live=page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Live',exact:true})
  await live.press('Enter')
  await expect(live).toHaveAttribute('aria-current','page')
  const rows=idle(page).getByRole('listitem')
  await expect(rows.getByText('Idle',{exact:true})).toHaveCount(2)
  await expect(rows.filter({hasText:title})).toContainText("No job was waiting, but open issues with the loop's label were there")
  await expect(rows.filter({hasText:'GPT-6.3-Astra'})).toContainText('Its allowance is used up')
  await page.evaluate(()=>document.fonts.ready)
  const broken=await rows.evaluateAll(rows=>rows.filter(row=>{
    const [worker,state,why]=row.children,label=worker.lastElementChild!
    const [name,status,reason]=[label,state,why].map(e=>e.getBoundingClientRect())
    const apart=name.right+4<=status.left&&(status.right+4<=reason.left||Math.max(name.bottom,status.bottom)+4<=reason.top)
    return !apart||[row,worker,label,state,why].some(e=>!e.clientWidth||e.scrollWidth>e.clientWidth||e.scrollHeight>e.clientHeight)
  }).map(row=>row.textContent))
  expect(broken).toEqual([])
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
