import { expect } from '@playwright/test'
import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import type { Page } from '@playwright/test'
import { soon } from './app'
import { createFleet, test } from './native'
import type { Notes, Trace } from '../src/types'

const shot=(page:Page,name:string)=>process.env.SPOOL_TEST_SHOTS?
  page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,name+'.png')}):Promise.resolve()
const goals=(root:string):[string,string,string][]=>readFileSync(join(root,'goals'),'utf8').trim().split('\n').map(l=>JSON.parse(l))

test('a note typed into a running job reaches its next agent call',async({page,native})=>{
  createFleet(native.root)
  writeFileSync(join(native.root,'hold'),'')
  writeFileSync(join(native.root,'wrong-first'),'')
  native.cli('queue','add','mission.json','--id','held-job')
  const {token}=await native.trust()
  // Open the factory first. The app will not open one while its queue runs.
  await page.clock.install()
  await native.load(page)
  await page.getByRole('button',{name:'Queue',exact:false}).first().click()
  await expect(page.locator('table.jobs')).toContainText('held-job')
  const work=native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await expect.poll(()=>existsSync(join(native.root,'holding'))).toBe(true)
  await page.locator('table.jobs button',{hasText:'held-job'}).click()
  const dialog=page.getByRole('dialog')
  await soon(page,expect=>expect(dialog.locator('.jobMeta')).toContainText(/Local model\s*writing, attempt 1/))
  await expect(dialog).not.toContainText('manual settlement')
  await expect(dialog).toContainText('The agent working now won’t see it')
  const box=dialog.getByLabel('Note to this job’s agents')
  const send=dialog.getByRole('button',{name:'Send note'})
  await expect(send).toBeDisabled()
  await box.fill('Keep the trailing newline.\nDon’t rename the file.')
  await box.press('Enter')
  await expect(box).toHaveValue('')
  await expect(box).toBeFocused()
  await expect(dialog.locator('.notes li').first()).toContainText('Waiting for the next agent call')
  await shot(page,'notes-waiting')
  expect(goals(native.root)).toHaveLength(1)

  rmSync(join(native.root,'hold'))
  await work
  await soon(page,expect=>expect(dialog.locator('.noteTo li')).toContainText('as writer, attempt 2'))
  await expect(dialog.locator('.noteTo li')).toContainText('Replied')
  // The job is over, so the composer goes away and the note stays readable.
  await soon(page,expect=>expect(box).toHaveCount(0))
  await shot(page,'notes-sent')
  const [first,second]=goals(native.root)
  expect(first[2]).not.toContain('trailing newline')
  expect(second[2]).toContain('\n- Keep the trailing newline.\n  Don’t rename the file.')

  await dialog.getByRole('button',{name:'Trace'}).click()
  await expect(dialog.locator('.events')).toContainText('With your note')
  const trace=await native.invoke<Trace[]>({token,request:{op:'trace',run:'q-held-job'}})
  expect(JSON.stringify(trace)).not.toContain('trailing newline')
  await page.keyboard.press('Escape')
  await expect(page.locator('.noteCount')).toHaveText('1')
})

test('a queued job takes a note, and a refused one keeps the draft',async({page,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','later-job')
  const {token}=await native.trust()
  await native.load(page)
  await page.getByRole('button',{name:'Queue',exact:false}).first().click()
  await page.locator('table.jobs button',{hasText:'later-job'}).click()
  const dialog=page.getByRole('dialog')
  const box=dialog.getByLabel('Note to this job’s agents')
  const send=dialog.getByRole('button',{name:'Send note'})
  await box.fill('x'.repeat(2001))
  await expect(dialog).toContainText('2,001 of 2,000 bytes')
  await expect(send).toBeDisabled()
  await box.fill('First note')
  await send.click()
  await expect(dialog.locator('.notes li')).toContainText('Waiting for the job to start')

  // The job ends elsewhere while this dialog still offers the composer.
  await box.fill('Too late')
  native.cli('queue','cancel','later-job')
  await send.click()
  await expect(dialog).toContainText('no agent would read a note')
  const notes=await native.invoke<Notes>({token,request:{op:'notes',id:'later-job'}})
  expect(notes.notes.map(n=>[n.text,n.state])).toEqual([['First note','unread']])
})

test('notes need a reviewed pool',async({native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','private-job')
  const {token}=await native.invoke<{token:string}>({token:'',request:{op:'bootstrap'}})
  await expect(native.invoke({token,request:{op:'note',id:'private-job',text:'hello'}})).rejects.toThrow(/Review this pool/)
  await expect(native.invoke({token,request:{op:'notes',id:'private-job'}})).rejects.toThrow(/Review this pool/)
})
