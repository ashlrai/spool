import { expect } from '@playwright/test'
import { existsSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import type { Page } from '@playwright/test'
import { home, soon } from './app'
import { answer, createFleet, test } from './native'
import type { Activity, ActivityCall, ActivityRun, Snapshot } from '../src/types'

const shot=(page:Page,name:string)=>process.env.SPOOL_TEST_SHOTS?
  page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,name+'.png')}):Promise.resolve()
const live=(page:Page)=>page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Live',exact:true})
const now=()=>Math.floor(Date.now()/1000)
/** One run with one call. Without an end its agent is still at work. */
const run=(name:string,worker:string,start:number,end:number|null=null,more:Partial<ActivityCall>={}):ActivityRun=>({run:'q-'+name,job:name,status:'running',units:1,marks:[],
  calls:[{worker,role:'writer',step:1,start,end,elapsed_ms:end&&(end-start)*1000,notes:0,outcome:end?'replied':'working',...more}]})
const show=(page:Page,runs:ActivityRun[])=>answer(page,'activity',{as_of:now(),since:0,runs,unreadable:0,truncated:false,hands_stopped:false} satisfies Activity)

test('the live view shows a call as it happens, how it ended, and opens the job',async({page,native})=>{
  createFleet(native.root)
  writeFileSync(join(native.root,'hold'),'')
  writeFileSync(join(native.root,'wrong-first'),'')
  native.cli('queue','add','mission.json','--id','held-job')
  const {token}=await native.trust()
  await page.clock.install()
  await native.load(page)
  await live(page).click()
  await expect(page.getByText('No agent calls in the last hour')).toBeVisible()
  const work=native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await expect.poll(()=>existsSync(join(native.root,'holding'))).toBe(true)

  const card=page.getByLabel('Working now').getByRole('listitem')
  await soon(page,expect=>expect(card).toContainText('held-job'))
  await expect(page.getByRole('status').first()).toHaveText('1 agent at work')
  // The window gets every field of every call, not the short report for agents.
  const feed=()=>native.invoke<Activity>({token,request:{op:'activity',minutes:60}})
  expect((await feed()).runs[0].calls[0]).toMatchObject({end:null,elapsed_ms:null})
  const bar=page.locator('.lanePlot .call.working')
  await expect(bar).toHaveCount(1)
  // The bar for a call in progress must reach the line that marks now.
  const [plot,mark]=await Promise.all([page.locator('.lanePlot').boundingBox(),bar.boundingBox()])
  expect(Math.abs(plot!.x+plot!.width-(mark!.x+mark!.width))).toBeLessThan(4)
  // Without reduced motion a light runs over it, from clear white. See --clear.
  await page.emulateMedia({reducedMotion:'no-preference'})
  await expect(bar).toHaveCSS('background-image',/rgba\(255, 255, 255, 0\)/)
  await page.emulateMedia({reducedMotion:'reduce'})
  await bar.hover()
  await expect(page.getByRole('tooltip')).toContainText('Working now')
  await shot(page,'live-working')
  await card.getByRole('button',{name:'Steer held-job'}).click()
  await expect(page.getByRole('dialog').getByLabel('Note to this job’s agents')).toBeFocused()
  await page.keyboard.press('Escape')
  await card.getByRole('button',{name:/^Local model, held-job, \d+:\d\d\. Show its steps$/}).click()
  await expect(page.getByRole('dialog').getByRole('heading',{name:'Attempt 1'})).toBeVisible()
  await page.keyboard.press('Escape')
  // A window that reloads during work must come back to the same factory.
  await page.reload()
  await expect(page.getByLabel('Working now')).toContainText('held-job',{timeout:15_000})
  await live(page).click()
  await expect(bar).toHaveCount(1,{timeout:15_000})

  rmSync(join(native.root,'hold'))
  await work
  await soon(page,expect=>expect(page.locator('.lanePlot .call.failed')).toHaveCount(1))
  await expect(page.locator('.lanePlot .call.passed')).toHaveCount(1)
  await expect(card).toHaveCount(0)
  // Two calls seconds apart must not be drawn over each other.
  const [failed,passed]=await Promise.all(['failed','passed'].map(k=>page.locator('.lanePlot .call.'+k).boundingBox()))
  expect(failed!.y+failed!.height<=passed!.y||failed!.x+failed!.width<=passed!.x).toBe(true)
  const story=page.locator('.story')
  await expect(story.locator('li').first()).toContainText(/held-job.*Passed its checks/)
  await expect(story).toContainText(/held-job.*Failed its checks on attempt 1/)
  // Each result says whose work it was, and no line repeats it.
  await expect(story.locator('li',{hasText:'Local model'})).toHaveCount(2)
  await expect(story.locator('li')).toHaveCount(2)
  await expect(page.locator('.liveView .intro')).toContainText('2 calls in the last hour. 1 passed the checks, 1 failed.')
  await shot(page,'live-done')
  // The feed carries what happened, never what was said.
  const [run]=(await feed()).runs
  expect(run).toMatchObject({job:'held-job',status:'verified'})
  expect(Object.keys(run.calls[0]).sort()).toEqual(['billing','elapsed_ms','end','notes','outcome','role','start','step','worker'])
  await expect(native.invoke({token,request:{op:'activity',minutes:0}})).rejects.toThrow()
})

test('Live adds up what the calls cost, also while an agent works',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  const at=now()-600, plan={billing:'subscription'}
  const open=[run('writes','local',at,null,{...plan,tokens:90_000,micro_usd:1_250_000}),run('tells-tokens','local',at,null,{...plan,tokens:1200}),run('silent','local',at,null,plan)]
  const done=[run('done','local',at-2400,at-2200,{...plan,tokens:408_800,micro_usd:2_000_000}),run('with-key','local',at-1600,at-1400,{billing:'api',tokens:100_000,micro_usd:400_000}),run('own','local',at-800,at-600,{billing:'local'})]
  await native.load(page)
  await show(page,[...open,...done])
  await live(page).click()
  const card=(name:string)=>page.getByLabel('Working now').getByRole('listitem').filter({hasText:name})
  await expect(card('writes').locator('small')).toHaveText('$1.25')
  await expect(card('tells-tokens').locator('small')).toHaveText('1,200 tokens')
  await expect(card('silent').locator('small')).toHaveCount(0)
  // What a plan includes and what a key paid stay apart. An open call may still tell more, so it is not missing.
  const sum=page.locator('.liveView .intro')
  await expect(sum).toContainText('6 calls in the last hour. They took 600K tokens, about $3.25, included in your plans and about $0.40 with API keys')
  await page.locator('.lanePlot .call.replied').first().hover()
  await expect(page.getByRole('tooltip')).toContainText('408.8K tokens, about $2.00, included in your plans')
  // Once a call ended without a price, the sum is not all of it.
  await show(page,[...done,run('no-price','local',at,at+200,plan)])
  await page.getByRole('button',{name:'1 day'}).click()
  await expect(sum).toContainText('4 calls in the last day. They took 508.8K tokens, at least $2.00, included in your plans and $0.40 with API keys at API prices')
})

test('Live names the app that agents use, and one press stops them all',async({page,native})=>{
  createFleet(native.root)
  writeFileSync(join(native.root,'hold'),'')
  native.cli('queue','add','mission.json','--id','held-job')
  const {token}=await native.trust()
  await native.load(page)
  await live(page).click()
  const work=native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await expect(page.getByLabel('Working now').getByRole('listitem')).toContainText('held-job',{timeout:20_000})
  const line=page.locator('.markLine'), state=join(native.root,'.spool')
  const stop=join(native.root,'..',process.platform==='win32'?'config':'.config','spool','hands.stop')
  await expect(line).toHaveCount(0)
  const [run]=readdirSync(join(state,'runs'))
  const used={at:Math.ceil(Date.now()/1000),event:'hands',detail:{worker:'local',did:'open',app:'Demo'}}
  writeFileSync(join(state,'runs',run,'hands.jsonl'),JSON.stringify(used)+'\n')
  await expect(line).toContainText('in the background with Demo',{timeout:15_000})
  await shot(page,'live-hands')
  await line.getByRole('button',{name:'Stop using apps'}).click()
  await expect(line).toContainText('Agents can’t use apps',{timeout:15_000})
  expect(existsSync(stop)).toBe(true)
  await shot(page,'live-hands-stopped')
  await line.getByRole('button',{name:'Allow apps again'}).click()
  await expect(line).toContainText('in the background with Demo',{timeout:15_000})
  expect(existsSync(stop)).toBe(false)
  rmSync(join(native.root,'hold'))
  await work
  await expect(line).toHaveCount(0,{timeout:15_000})
})

test('Overview shows who is working only while work runs',async({page,native})=>{
  createFleet(native.root)
  writeFileSync(join(native.root,'hold'),'')
  native.cli('queue','add','mission.json','--id','held-job')
  const {token}=await native.trust()
  await page.clock.install()
  await native.load(page)
  await expect(home(page)).toBeVisible()
  await expect(page.getByLabel('Working now')).toHaveCount(0)
  const work=native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await soon(page,expect=>expect(page.getByLabel('Working now')).toContainText('held-job'))
  await shot(page,'live-overview')
  rmSync(join(native.root,'hold'))
  await work
  await soon(page,expect=>expect(page.getByLabel('Working now')).toHaveCount(0))
})

test('forty agents at work stand in the timeline, each beside its own bar',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  await page.setViewportSize({width:1280,height:860})
  await native.load(page)
  const workers=['agy','claude','codex','fable','local'], long='rename-the-settings-of-the-notification-service-in-every-package'
  const work=(n:number)=>Array.from({length:n},(_,i)=>({...run(i?'job-'+i:long+'-7',workers[i%5],now()-30-i*60),...(i<2&&{hands:{app:['Demo','Numbers'][i],at:now(),actions:1}})}))
  await show(page,work(1))
  await live(page).click()
  const plot=page.locator('.lanePlot'), names=page.getByLabel('Working now').getByRole('listitem'), top=async()=>(await plot.boundingBox())!.y
  await expect(names).toHaveCount(1)
  // However long the name, its end stays, as jobs of a series differ there.
  const name=names.getByTitle(long+'-7')
  await expect(name).toBeVisible()
  const [box,end]=await Promise.all([name,name.locator('.jobName')].map(l=>l.evaluate(el=>el.getBoundingClientRect().right)))
  expect(end).toBeLessThan(box)
  const one=await top()
  await show(page,[...work(40),run('short','local',now()-20,now()-10)])
  await expect(names).toHaveCount(40,{timeout:15_000})
  expect(await top()).toBe(one)
  const [labels,bars,[short]]=await Promise.all([names,plot.locator('.call.working'),plot.getByRole('button',{name:/, short,/})].map(l=>l.evaluateAll(all=>all.map(el=>{const b=el.getBoundingClientRect();return b.y+b.height/2}))))
  expect(new Set(labels).size).toBe(40)
  labels.forEach((y,i)=>expect(Math.abs(y-bars[i]),'call '+i).toBeLessThan(3))
  // What has ended covers none of them.
  expect(bars).not.toContain(short)
  await expect(page.locator('.markLine')).toContainText('with Demo and Numbers.')
  // A reading that fails leaves the last one in its place.
  await answer(page,'activity','The runs could not be read.',true)
  await expect(page.getByRole('alert')).toHaveText('The runs could not be read. Spool keeps trying. Below is the last reading.',{timeout:15_000})
  await expect(names).toHaveCount(40)
  await shot(page,'live-forty')
})

test('a call keeps its row when an older one leaves, and the arrow keys go from call to call',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  await native.load(page)
  const at=now(), old=run('old','local',at-3500,at-3000), next=run('next','local',at-3400,at-2000), last=run('last','local',at-1000,at-500), other=run('other','codex',at-900,at-400)
  await show(page,[old,next,last,other])
  await live(page).click()
  const call=(name:string)=>page.locator('.lanePlot').getByRole('button',{name:new RegExp(', '+name+',')})
  const y=async()=>(await call('next').boundingBox())!.y-(await page.locator('.lanePlot').boundingBox())!.y
  await expect(call('old')).toBeVisible()
  const row=await y()
  await show(page,[next,last,other])
  await expect(call('old')).toHaveCount(0,{timeout:15_000})
  expect(await y()).toBe(row)
  // One stop for the Tab key. It is where the arrow keys went last.
  await expect(page.locator('.lanePlot [tabindex="0"]')).toHaveCount(1)
  await call('next').focus()
  await page.keyboard.press('ArrowRight')
  await expect(call('last')).toBeFocused()
  await page.keyboard.press('ArrowUp')
  await expect(call('other')).toBeFocused()
  await expect(page.getByRole('tooltip')).toContainText('Codex writing other')
  await expect(call('other')).toHaveAttribute('tabindex','0')
})

test('Home lists the six longest calls, keeps their places for a while and leads to the rest',async({page,native})=>{
  createFleet(native.root)
  writeFileSync(join(native.root,'hold'),'')
  native.cli('queue','add','mission.json','--id','held-job')
  const {token}=await native.trust()
  await native.load(page)
  const work=native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  const calls=async(open:number)=>{
    const s=await native.invoke<Snapshot>({token,request:{op:'snapshot',refresh:false}})
    await answer(page,'snapshot',{...s,queue:{...s.queue,consumer_active:true,jobs:Array.from({length:open},(_,i)=>
      ({...s.queue.jobs[0],id:'job-'+i,run:'q-job-'+i,status:'running',calling:{workers:['local'],role:'writer',step:1,at:now()-100-i*60}}))}})
  }
  await calls(9)
  const list=page.getByRole('region',{name:'Working now'}), rows=list.getByRole('listitem')
  await expect(rows).toHaveCount(6,{timeout:15_000})
  await expect(rows.first()).toContainText('job-8')
  await expect(list).toContainText('6 of 9')
  const expand=list.getByRole('button',{name:'Show all 9 work entries'})
  await expand.focus()
  await page.keyboard.press('Enter')
  await expect(rows).toHaveCount(9)
  const collapse=list.getByRole('button',{name:'Show fewer work entries'})
  await expect(collapse).toBeFocused()
  await expect(collapse).toHaveAttribute('aria-expanded','true')
  await page.keyboard.press('Enter')
  await expect(rows).toHaveCount(6)
  await expect(expand).toBeFocused()
  // What an agent has right now is no result yet.
  await expect(page.getByRole('table',{name:'Recent work'})).toHaveCount(0)
  const height=async()=>(await list.locator('.nowList').boundingBox())!.height, before=await height()
  await calls(2)
  await expect(rows).toHaveCount(2,{timeout:15_000})
  expect(await height()).toBe(before)
  await list.getByRole('button',{name:'View all'}).click()
  await expect(live(page)).toHaveAttribute('aria-current','page')
  rmSync(join(native.root,'hold'))
  await work
})
