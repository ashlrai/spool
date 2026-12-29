import { expect, type Page } from '@playwright/test'
import { existsSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { visit } from './app'
import { answer, createFleet, test } from './native'
import type { Trace } from '../src/types'

const shot=(page:Page,name:string)=>process.env.SPOOL_TEST_SHOTS?
  page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,name+'.png')}):Promise.resolve()
const flag=(root:string,...names:string[])=>names.forEach(name=>writeFileSync(join(root,name),''))
const fits=(page:Page,selector:string)=>page.locator(selector).evaluate(el=>el.scrollWidth<=el.clientWidth)

test('a call opens from Live step by step, and grows while it runs',async({page,native})=>{
  createFleet(native.root)
  flag(native.root,'story','hold','hold-again','wrong-first')
  native.cli('queue','add','mission.json','--id','held-job')
  const {token}=await native.trust()
  await native.load(page)
  await visit(page,'Live')
  const work=native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await expect.poll(()=>existsSync(join(native.root,'holding'))).toBe(true)
  await page.locator('.lanePlot .call.working').click()

  const dialog=page.getByRole('dialog'), steps=dialog.getByRole('listbox',{name:'Steps'})
  const row=(name:string|RegExp)=>steps.getByRole('option',{name})
  await expect(row(/^Testing python3 unittest/)).toBeVisible()
  await expect(steps.getByRole('option')).toHaveCount(6)
  await expect(row(/^Testing/)).toContainText('python3 unittest')
  await expect(row(/^Testing/)).not.toContainText('Failed')
  // Its newest step can be far below, so the line of the call names it too.
  await expect(dialog.locator('.traceCall summary')).toContainText('Working now: testing python3 unittest')
  // The open step reaches the end of the track, and its time goes on.
  const before=await row(/^Testing/).locator('time').textContent()
  await expect(row(/^Testing/).locator('time')).not.toHaveText(before!)
  const [track,bar]=await Promise.all(['.stepTrack','.stepTrack>i'].map(s=>row(/^Testing/).locator(s).boundingBox()))
  expect(Math.abs(track!.x+track!.width-bar!.x-bar!.width)).toBeLessThan(4)
  await shot(page,'trace-working')

  // The attempt that was open stays open. The next one opens beside it at once.
  rmSync(join(native.root,'hold'))
  await expect(dialog.getByRole('heading',{name:/Attempt 1\s*Failed/})).toBeVisible({timeout:15_000})
  await expect(steps).toHaveCount(2)
  await expect(steps.last().getByRole('option')).toHaveCount(6)
  rmSync(join(native.root,'hold-again'))
  await work
  await expect(dialog.getByRole('heading',{name:/Attempt 2\s*Passed/})).toBeVisible()
  const first=steps.first(), trace=await native.invoke<Trace[]>({token,request:{op:'trace',run:'q-held-job'}})
  const calls=trace.flatMap(e=>e.calls??[])
  expect(calls.map(c=>[c.step,c.outcome,c.steps?.length])).toEqual([[1,'replied',9],[2,'replied',9]])
  const kept=calls[0].steps!, total=calls[0].elapsed_ms!
  await expect(first.getByRole('option')).toHaveCount(9)
  await expect(first.locator('time')).toHaveText(kept.map(s=>s.end!-s.at<1000?s.end!-s.at+' ms':Number(((s.end!-s.at)/1000).toFixed(1))+' s'))
  // Every bar sits where its step was in the call.
  const boxes=await first.locator('.stepTrack').evaluateAll(all=>all.map(t=>{
    const a=t.getBoundingClientRect(), b=t.firstElementChild!.getBoundingClientRect();return [(b.x-a.x)/a.width,b.width/a.width,a.width]}))
  kept.forEach((s,i)=>{
    const [left,width,px]=boxes[i]
    expect(Math.abs(left-s.at/total)*px,'step '+s.n).toBeLessThan(4)
    expect(Math.abs(width-(s.end!-s.at)/total)*px,'step '+s.n).toBeLessThan(4)
  })
  await expect(first.getByRole('option',{name:/^Testing/}).first()).toContainText('Failed')
  await expect(first.locator('.failed')).toHaveCount(2)

  // The same details for the keyboard as for the mouse.
  await first.getByRole('option').nth(5).hover()
  await expect(page.getByRole('tooltip')).toContainText('Testing python3 unittest')
  await expect(page.getByRole('tooltip')).toContainText(/From .+ to .+ of the call/)
  await dialog.getByRole('button',{name:'Close'}).first().hover()
  await expect(page.getByRole('tooltip')).toHaveText('Close')
  await first.locator('..').locator('..').locator('summary').focus()
  await page.keyboard.press('Tab')
  await page.keyboard.press('End')
  await expect(page.getByRole('tooltip')).toContainText('Replying')
  await expect(page.getByRole('tooltip')).toContainText('1,204 tokens')
  await page.keyboard.press('ArrowUp')
  await expect(page.getByRole('tooltip')).toContainText('Testing')
  await expect(page.getByRole('tooltip')).toContainText('Failed')
  await expect(first).toHaveAttribute('aria-activedescendant',(await first.locator('[aria-selected=true]').getAttribute('id'))!)
  await expect(dialog.locator('.traceTotal')).toContainText('2 calls')
  await expect(dialog.locator('.traceTotal').getByRole('img')).toHaveAttribute('aria-label',/Thinking \d+ ms, \d+%.*Testing/)
  await shot(page,'trace-done')

  await page.evaluate(()=>document.documentElement.dataset.theme='dark')
  await page.setViewportSize({width:700,height:760})
  expect(await fits(page,'dialog .body')).toBe(true)
  await shot(page,'trace-dark-700')
})

test('a worker that tells nothing is timed as a whole, and says so',async({page,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','quiet-job')
  const {token}=await native.trust()
  await native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await native.load(page)
  await visit(page,'Queue')
  await page.locator('table.jobs button',{hasText:'quiet-job'}).click()
  const dialog=page.getByRole('dialog')
  // Who got the job and why, with the agent called as everywhere in the app.
  await expect(dialog).toContainText('Only Local model can start this job now.')
  await dialog.getByRole('button',{name:'Trace'}).click()
  await expect(dialog).toContainText('This worker did not tell its steps')
  await expect(dialog.locator('.traceTotal')).toContainText('Not recorded')
  await expect(dialog.getByRole('listbox')).toHaveCount(0)
})

test('a call that ended without an answer says why',async({page,native})=>{
  createFleet(native.root)
  writeFileSync(join(native.root,'crash'),'')
  native.cli('queue','add','mission.json','--id','crashed-job')
  const {token}=await native.trust()
  await native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  expect(native.cli('queue','status','crashed-job').status).toBe('held')
  await native.load(page)
  await visit(page,'Queue')
  await page.locator('table.jobs button',{hasText:'crashed-job'}).click()
  const dialog=page.getByRole('dialog')
  await dialog.getByRole('button',{name:'Trace'}).click()
  const calls=dialog.locator('.traceCall summary')
  await expect(calls.first()).toContainText('Ended without an answer: exit code 3')
  await expect(calls).toHaveCount(1)
})

test('a trace tells the tokens and the cost of each call and of all of them',async({page,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','paid-job')
  const {token}=await native.trust()
  await native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await native.load(page)
  const start=1_800_000_000, call=(role:string,at:number,more:object)=>({worker:'local',role,step:1,start:start+at,end:start+at+30,elapsed_ms:30_000,notes:0,outcome:'replied',truncated:false,steps:null,...more})
  const show=(...calls:object[])=>answer(page,'trace',[{event:'route',seq:1,at:start,run:'q-paid-job',detail:{step:1},calls}])
  await show(call('writer',0,{tokens:182_400,micro_usd:310_000,billing:'subscription'}),call('reader',30,{tokens:4100,billing:'subscription'}))
  await visit(page,'Queue')
  await page.locator('table.jobs button',{hasText:'paid-job'}).click()
  const dialog=page.getByRole('dialog'), rows=dialog.locator('.traceCall')
  await dialog.getByRole('button',{name:'Trace'}).click()
  await expect(dialog.locator('.traceTotal p:not(.caption)')).toHaveText('1m of agent time in 2 calls, 186.5K tokens, at least $0.31, included in your plans')
  await expect(dialog.locator('.traceTotal p.caption')).toContainText('Worker calls are not model invocation counts')
  await expect(rows.first().locator('summary')).toContainText('$0.31')
  await rows.first().locator('summary').click()
  await expect(rows.first().locator('.caption').last()).toHaveText('182.4K tokens, about $0.31, included in your plans.')
  // What has no price has no number that looks like one.
  await expect(rows.last().locator('summary')).not.toContainText('$')
  await expect(rows.last().locator('.caption').last()).toHaveText('4,100 tokens.')
})

test('what an agent did in an app stands between its other steps',async({page,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','app-job')
  const {token}=await native.trust()
  await native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await native.load(page)
  const start=1_800_000_000, act=(at:number,did:string,more={})=>({event:'hands',at:start+at,detail:{worker:'local',did,app:'Demo',...more}})
  await answer(page,'trace',[
    {event:'route',seq:1,at:start,run:'q-app-job',detail:{step:1},calls:[{worker:'local',role:'writer',step:1,start,end:start+30,elapsed_ms:30_000,notes:0,outcome:'replied',tokens:null,truncated:false,steps:[
      {n:1,kind:'thinking',at:0,end:4000},{n:2,kind:'reading',at:4000,end:6000,target:'mcp__apps__open'},
      {n:3,kind:'command',at:6000,end:9000,target:'press',failed:true},{n:4,kind:'testing',at:9000,end:20_000,target:'python3 unittest'}]}]},
    act(4,'open'),act(6,'press',{control:'button "Add"'}),act(8,'press',{failed:'It is grayed out.'}),act(25,'picture'),
    {event:'reply',seq:2,at:start+30,run:'q-app-job',detail:{step:1}},{event:'check',seq:3,at:start+33,run:'q-app-job',detail:{step:1,passed:true}},
  ])
  await visit(page,'Queue')
  await page.locator('table.jobs button',{hasText:'app-job'}).click()
  const dialog=page.getByRole('dialog'), steps=dialog.getByRole('option')
  await dialog.getByRole('button',{name:'Trace'}).click()
  // The tool calls it was done with give way. What has no such call keeps its place in time.
  await expect(steps.locator('.stepName')).toHaveText(['Thinking','Using Demoopen','Using Demopress button "Add"Failed','Testingpython3 unittest','Using Demotake a picture'])
  await expect(steps.locator('time')).toHaveText(['4 s','2 s','3 s','11 s','—'])
  await expect(steps.nth(2)).toHaveAccessibleName(/^Using Demo, press button "Add"\. 3 s\. From 6 s to 9 s, 10% of the call\. Failed: It is grayed out\.$/)
  await shot(page,'trace-apps')
  await expect(dialog.getByRole('heading',{name:/Attempt 1\s*Passed/})).toContainText('checks took 3s')
  await dialog.locator('.record>summary').click()
  await expect(dialog.locator('.events>details>summary')).toContainText(['Check','Reply','Using Demotake a picture','Using Demopress','Using Demopress button "Add"','Using Demoopen','Route'])
})

test('Analytics shows where the time went and what was done again, down to the run',async({page,native})=>{
  createFleet(native.root)
  flag(native.root,'story','wrong-first')
  native.cli('queue','add','mission.json','--id','costly-job')
  const {token}=await native.trust()
  await native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await native.load(page)
  await visit(page,'Analytics')
  const spent=page.locator('.timeSpent')
  await expect(spent.getByRole('heading',{name:'Where time goes'})).toBeVisible()
  await expect(spent.locator('.spentPanel>.splitList')).toContainText(/Thinking\d+ ms/)
  const worker=spent.locator('details',{hasText:'Local model'})
  await expect(worker.getByRole('img')).toHaveAttribute('aria-label',/Thinking .*Testing .*Waiting/)
  // Each color is as wide as its share of the time.
  const bar=worker.getByRole('img'), shares=[...(await bar.getAttribute('aria-label'))!.matchAll(/(\d+)%/g)].map(m=>Number(m[1]))
  const wide=await bar.locator('i').evaluateAll(all=>all.map(i=>i.getBoundingClientRect().width)), whole=wide.reduce((a,b)=>a+b)
  expect(shares.length).toBe(wide.length)
  shares.forEach((s,i)=>expect(Math.abs(wide[i]/whole*100-s)).toBeLessThan(1.5))
  await worker.locator('summary').click()
  await expect(worker.locator('.splitList')).toContainText('Editing')
  const waste=page.getByRole('table',{name:'Done again or for nothing'})
  const again=waste.getByRole('row',{name:/Failed again/})
  await expect(again).toContainText('python3 unittest')
  await expect(waste.getByRole('row',{name:/Read again/})).toContainText('value.txt')
  await expect(waste.getByRole('row',{name:/Proposal failed the checks/})).toBeVisible()
  await shot(page,'trace-analytics')
  await page.evaluate(()=>document.documentElement.dataset.theme='dark')
  await page.getByRole('button',{name:'Close leader'}).click()
  await page.setViewportSize({width:700,height:900})
  await spent.scrollIntoViewIfNeeded()
  expect(await fits(page,'.workbench main')).toBe(true)
  await shot(page,'trace-analytics-dark-700')
  await again.getByRole('button',{name:'costly-job'}).click()
  await expect(page.getByRole('dialog',{name:'costly-job'}).getByRole('heading',{name:/Attempt 1/})).toBeVisible()
})
