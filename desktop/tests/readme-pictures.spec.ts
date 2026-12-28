// Opt-in, synthetic captures for the public README. No provider, account, engine or user data.
// SPOOL_README_CAPTURE=1 SPOOL_TEST_WORKERS=1 playwright test readme-pictures
import { mkdirSync } from 'node:fs'
import { test, expect, home, visit } from './app'
import { calm, demo } from './demo'
import type { Account } from '../src/types'

test.skip(process.env.SPOOL_README_CAPTURE !== '1', 'Opt-in public documentation capture')
test.use({deviceScaleFactor: 2, colorScheme:'dark', reducedMotion:'no-preference'})

test('capture the real Home, Live and fleet map UI with synthetic data', async ({page}, info) => {
  const out=info.outputPath('readme')
  mkdirSync(out,{recursive:true})
  await page.setViewportSize({width:1440,height:950})
  await demo(page,calm)
  await home(page).waitFor()
  await page.mouse.move(10,5)
  await page.evaluate(async()=>{await document.fonts.ready})
  for (const theme of ['dark','light']) {
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    await page.screenshot({path:`${out}/readme-home${theme==='dark'?'-dark':''}.webp`,type:'webp',quality:88,animations:'disabled'})
  }
  await visit(page,'Live')
  await expect(page.getByText(/agents at work/i).first()).toBeVisible()
  for (const theme of ['dark','light']) {
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    await page.screenshot({path:`${out}/readme-live${theme==='dark'?'-dark':''}.webp`,type:'webp',quality:88,animations:'disabled'})
  }
  // The fixture's same native fleet graph, without revealing any real machine or account.
  await page.setViewportSize({width:1900,height:1200})
  await visit(page,'Everything')
  const map=page.locator('.tpMap')
  if (!(await map.isVisible())) await page.getByRole('button',{name:'Show the fleet map'}).click()
  await expect(map).toBeVisible()
  for (const theme of ['dark','light']) {
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    await map.screenshot({path:`${out}/readme-fleet-map${theme==='dark'?'-dark':''}.webp`,type:'webp',quality:94,animations:'disabled'})
  }
})

test('capture the current Home loop moving in an explicitly simulated thirty-job factory',async({page},info)=>{
  const out=info.outputPath('frames')
  mkdirSync(out,{recursive:true})
  await page.setViewportSize({width:1440,height:950})
  await page.clock.install({time:new Date(calm.snapshot.as_of*1000)})
  const q=calm.snapshot.queue
  const examples=q.jobs.filter(job=>job.status==='running')
  const base=calm.snapshot, at=base.as_of
  const writers=['opus','codex','devin','agy','grok','qwen']
  const running=Array.from({length:30},(_,i)=>{
    const original=examples[i%examples.length], writer=writers[i%writers.length]
    return {...original,id:`example-${i+1}-${original.id}`,run:`synthetic-loop-${i+1}`,writer,
      calling:{workers:[writer],role:'writer' as const,step:1,at:at-45}}
  })
  const report={source:'owner_local' as const,at:at-5,until:at+115}
  const mate=(id:string,name:string,mark:string):Account=>({id,name,kind:'Persistent agent',mark,state:'no_limit',groups:[],workers:[],limits:[],teammate:{kind:mark,state:'unseen',open:[],activity:report}})
  const accounts=[...(base.accounts??[]).filter(a=>a.id!=='chatgpt-dot'&&a.id!=='claude-duet'),mate('chatgpt-dot','OpenAI Dot','chatgpt-dot'),mate('claude-duet','Claude Duet','claude-duet'),mate('instinct','Instinct','instinct')]
  await demo(page,{snapshot:{...base,accounts,workers:{...base.workers,codex:{...base.workers.codex,state:'ready',blocked:null}},
    queue:{...q,counts:{...q.counts,running:30},jobs:[...running,...q.jobs.filter(j=>j.status!=='running')],away:[]}}})
  const track=home(page)
  await track.waitFor()
  await page.mouse.move(10,5)
  await page.evaluate(async()=>{await document.fonts.ready;document.documentElement.dataset.theme='dark'})
  await expect(track.locator('.bead').first()).toBeVisible()
  const before=await track.locator('.bead').first().evaluate(el=>getComputedStyle(el).translate)
  await page.clock.fastForward(15_000)
  const after=await track.locator('.bead').first().evaluate(el=>getComputedStyle(el).translate)
  expect(after).not.toEqual(before)
  // Capture native rendering at 15-second simulated intervals: a time-lapse, not real-time speed.
  await expect(track.locator('.bead.localActivity')).toHaveCount(3)
  await expect(track.locator('img[data-brand="codex"]')).toBeVisible()
  for (const theme of ['dark','light']) {
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    mkdirSync(`${out}/${theme}`,{recursive:true})
    for(let i=0;i<18;i++){
      await expect(track.locator('.bead.localActivity')).toHaveCount(3)
      await track.screenshot({path:`${out}/${theme}/frame-${String(i).padStart(2,'0')}.png`})
      // Hold the fixture's wall clock while advancing the real animation's performance clock.
      await page.clock.fastForward(15_000)
      await page.clock.setFixedTime(at*1000)
    }
  }
})
