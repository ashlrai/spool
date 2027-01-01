import { expect, test } from './app'
import { calm, demo } from './demo'
import type { Account, Activity } from '../src/types'

const {snapshot:s}=calm,now=s.as_of
const receipt={source:'owner_local' as const,at:now-100,until:now+20}
const dot:Account={id:'dot',name:'OpenAI Dot',kind:'Persistent agent',mark:'chatgpt-dot',state:'no_limit',groups:[],workers:[],limits:[],
  teammate:{kind:'chatgpt-dot',state:'unseen',open:[],activity:receipt}}
const quiet={...s.queue,consumer_active:false,counts:{},jobs:[],away:[]}
const activity:Activity={as_of:now,since:now-3600,unreadable:0,truncated:false,hands_stopped:false,runs:[]}

test('View all keeps a fresh persistent report separate from calls until it expires',async({page})=>{
  await page.setViewportSize({width:585,height:820})
  await page.clock.install({time:(now-60)*1000})
  await page.clock.pauseAt(now*1000)
  const accounts=[dot,dot,{...dot,id:'unknown',name:'Unknown',teammate:{...dot.teammate!,activity:undefined}},
    {...dot,id:'old',name:'Expired',teammate:{...dot.teammate!,activity:{...receipt,at:now-120,until:now}}}]
  await demo(page,{snapshot:{...s,accounts,queue:quiet},activity})
  const home=page.getByRole('region',{name:'Working now'})
  await expect(home).toContainText('No work entries observed in this snapshot')
  const label=await home.getByRole('listitem').innerText()
  expect(label).toContain('Owner-local activity report (provider session unverified)')
  expect(label).toContain('Live session, model and entitlement unconfirmed')
  await home.getByRole('button',{name:'View all in Live'}).press('Enter')
  const lead=page.locator('.liveView .lead')
  await expect(lead).toHaveText('No Spool calls at work')
  const reports=page.getByRole('region',{name:'Outside Spool activity'})
  const row=reports.getByRole('listitem')
  await expect(row).toHaveText([label])
  await expect(row.locator('img')).toHaveAttribute('data-brand','chatgpt-dot')
  expect(await row.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true)
  await page.clock.setFixedTime(receipt.until*1000)
  await page.clock.fastForward(10_000)
  await expect(reports).toHaveCount(0)
  await expect(lead).toHaveText('All at rest')
})

test('Live keeps persistent and cloud reports distinct from the worker already on a job',async({page})=>{
  const job=s.queue.jobs[0],worker=job.writer!
  // A coincidental account ID is not a link to a worker.
  const accounts=[{...dot,id:worker},{...dot,id:'linked',name:'Already working',workers:[worker]}]
  const cloud={id:'codex:'+'a'.repeat(64),tool:'Codex',mark:'codex',source:'owner_local',observed_at:receipt.at,until:receipt.until,working:true}
  const runs=[{run:job.run,job:job.id,status:'running',units:1,marks:[],calls:[{worker,role:'writer',step:1,start:now-30,end:null,elapsed_ms:null,notes:0,outcome:'working'}]}]
  await demo(page,{snapshot:{...s,accounts,queue:{...quiet,consumer_active:true,jobs:[job],counts:{running:1}}},
    outside:{on:true,sessions:[],reported_cloud:[cloud]},activity:{...activity,runs}})
  await expect(page.getByRole('heading',{name:'1 work entry',level:1})).toBeVisible()
  await page.getByRole('button',{name:'View all in Live'}).click()
  await expect(page.locator('.liveView .lead')).toHaveText('1 agent at work')
  const reports=page.getByRole('region',{name:'Outside Spool activity'})
  await expect(reports.getByRole('listitem')).toHaveCount(2)
  await expect(reports).toContainText('OpenAI Dot')
  await expect(reports).toContainText('Codex, owner-local external cloud activity report')
  await expect(reports).not.toContainText('Already working')
})

test('only a current queue reading can stand in for a linked report between calls',async({page})=>{
  await page.clock.install({time:(now-60)*1000})
  await page.clock.pauseAt(now*1000)
  const job={...s.queue.jobs[0],calling:null}
  const accounts=[{...dot,workers:[job.writer!],teammate:{...dot.teammate!,activity:{...receipt,at:now-60,until:now+60}}}]
  await demo(page,{snapshot:{...s,accounts,queue:{...quiet,consumer_active:true,jobs:[job],counts:{running:1}}},activity})
  await expect(page.getByRole('heading',{name:'1 work entry',level:1})).toBeVisible()
  await page.getByRole('button',{name:'View all in Live'}).press('Enter')
  const reports=page.getByRole('region',{name:'Outside Spool activity'})
  await expect(page.locator('.liveView .lead')).toHaveText('No Spool calls at work')
  await expect(reports).toHaveCount(0)
  await page.clock.setFixedTime((now+30)*1000)
  await page.clock.fastForward(30_000)
  await expect(reports).toContainText('OpenAI Dot')
})
