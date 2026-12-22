import { expect } from '@playwright/test'
import { existsSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import type { Page } from '@playwright/test'
import { soon } from './app'
import { createFleet, test } from './native'
import type { Activity } from '../src/types'

const shot=(page:Page,name:string)=>process.env.SPOOL_TEST_SHOTS?
  page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,name+'.png')}):Promise.resolve()
const live=(page:Page)=>page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Live',exact:true})

test('the live view shows a call as it happens, how it ended, and opens the job',async({page,native})=>{
  createFleet(native.root)
  writeFileSync(join(native.root,'hold'),'')
  writeFileSync(join(native.root,'wrong-first'),'')
  native.cli('queue','add','mission.json','--id','held-job')
  const {token}=await native.trust()
  await page.clock.install()
  await native.load(page)
  await live(page).click()
  await expect(page.getByText('No agent calls in the last 1 hour')).toBeVisible()
  const work=native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await expect.poll(()=>existsSync(join(native.root,'holding'))).toBe(true)

  const card=page.getByLabel('Working now').locator('article')
  await soon(page,expect=>expect(card).toContainText('held-job'))
  await expect(page.getByRole('status').first()).toContainText('1 agent is working now')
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
  await card.getByRole('button',{name:'Steer'}).click()
  await expect(page.getByRole('dialog').getByLabel('Note to this job’s agents')).toBeVisible()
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
  await expect(story.locator('li').first()).toContainText('held-job passed its checks')
  await expect(story).toContainText('held-job failed its checks on attempt 1')
  await shot(page,'live-done')
  // The feed carries what happened, never what was said.
  const [run]=(await feed()).runs
  expect(run).toMatchObject({job:'held-job',status:'verified'})
  expect(Object.keys(run.calls[0]).sort()).toEqual(['elapsed_ms','end','notes','outcome','role','start','step','worker'])
  await expect(native.invoke({token,request:{op:'activity',minutes:0}})).rejects.toThrow()
})

test('Live names the app that agents use, and one press stops them all',async({page,native})=>{
  createFleet(native.root)
  writeFileSync(join(native.root,'hold'),'')
  native.cli('queue','add','mission.json','--id','held-job')
  const {token}=await native.trust()
  await native.load(page)
  await live(page).click()
  const work=native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await expect(page.getByLabel('Working now').locator('article')).toContainText('held-job',{timeout:20_000})
  const line=page.locator('.handsNow'), state=join(native.root,'.spool')
  const stop=join(native.root,'..','config','spool','hands.stop')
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
  await expect(page.getByRole('heading',{name:'Fleet',level:1})).toBeVisible()
  await expect(page.getByLabel('Working now')).toHaveCount(0)
  const work=native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await soon(page,expect=>expect(page.getByLabel('Working now')).toContainText('held-job'))
  await shot(page,'live-overview')
  rmSync(join(native.root,'hold'))
  await work
  await soon(page,expect=>expect(page.getByLabel('Working now')).toHaveCount(0))
})
