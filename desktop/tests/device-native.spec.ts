import { expect } from '@playwright/test'
import { existsSync } from 'node:fs'
import { join } from 'node:path'
import type { BusReport } from '../src/Bus'
import type { DeviceLink, Operation, Workspace } from '../src/types'
import { visit } from './app'
import { createFleet, test } from './native'

test('first launch explains the offline worker before sending a local handoff',async({page,native})=>{
  await native.load(page)
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  await button('Try offline').click()
  await visit(page,'Shared memory')
  await page.getByRole('radio',{name:/All connected workers/}).check()
  await button('Initialize team').click()
  await button('Local mailbox 0').click()
  const workspace=page.getByRole('region',{name:'Team workspace'})
  await expect(workspace).toContainText('offline search worker only solves its practice case')
  await button('New message').click()
  const composer=page.getByRole('dialog',{name:'New local message'})
  await composer.getByLabel('Recipient').selectOption('search')
  await expect(composer).toContainText('It cannot answer messages')
  await composer.getByLabel('Recipient').selectOption('leader')
  await expect(composer).toContainText('next leader turn')
  await button('Close private detail').click()
  await expect(button('Local mailbox 0')).toBeVisible()
  await button('Set up a local model').click()
  await expect(page.getByRole('dialog').getByLabel('Model ID',{exact:true})).toBeVisible()
})

test('trusted operator reviews local, hosted and shared computer claims without running any worker',async({page,native})=>{
  createFleet(native.root)
  const {token}=await native.trust(false)
  const call=<T,>(request:Operation)=>native.invoke<T>({token,request})
  await call({op:'teamInit',shareAll:false})
  const status=()=>call<BusReport>({op:'bus'})
  await native.load(page)
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  await visit(page,'Network')
  const directory=page.getByRole('complementary',{name:'Network directory'})
  const dialog=page.getByRole('dialog')
  const member=(id:string)=>dialog.getByRole('checkbox',{name:'Link '+id,exact:true})
  await expect(directory).toContainText('No computer is linked yet')
  await button('Link computer').click()
  await expect(button('Review links')).toBeDisabled()
  await member('local').check()
  await member('codex').check()
  await button('Review links').click()
  await expect(dialog).toContainText('This computer')
  await expect(dialog).toContainText('Spool contacts no computer')
  expect((await status()).devices).toEqual([])
  await button('Save links').click()
  await expect(directory).toContainText('This computer')
  await expect(directory).toContainText('2 agents')
  await button('Link computer').click()
  await expect(member('local')).toBeDisabled()
  await expect(member('codex')).toBeChecked()
  await button('Hosted').click()
  await dialog.getByLabel('Hosted session owner').selectOption('codex')
  await dialog.getByLabel('Platform').selectOption('linux')
  await button('Review links').click()
  await expect(dialog).toContainText('Hosted session · Codex')
  await expect(dialog).toContainText('Platform · Linux')
  expect((await status()).devices).toHaveLength(1)
  await button('Save links').click()
  const hosted=directory.getByRole('group',{name:'Hosted session · Codex'})
  await expect(hosted).toContainText('Reported')
  await expect(hosted).not.toContainText('Observed')
  await button('Edit links for Codex').click()
  await expect(member('codex')).toHaveCount(0)
  await member('local').check()
  await member('claude').check()
  await button('Review links').click()
  await expect(dialog).toContainText('replaces the members you linked before')
  await button('Save links').click()
  await expect(hosted).toContainText('3 agents')
  const saved=await status()
  expect(saved.devices).toHaveLength(2)
  expect(saved.devices.find(d=>d.kind==='hosted')).toMatchObject({agent:'codex',platform:'linux',state:'reported',shared_by:['claude','local']})
  await button('Edit links for Codex').click()
  await member('claude').uncheck()
  await member('local').uncheck()
  await button('Review links').click()
  await expect(dialog).toContainText('Remove links for')
  await expect(dialog).toContainText('Claude, Local model')
  await button('Save links').click()
  await expect(hosted).not.toContainText('3 agents')
  expect((await status()).devices.find(d=>d.kind==='hosted')?.shared_by).toBeUndefined()
  expect(existsSync(join(native.root,'events'))).toBe(false)
})

test('device bridge refuses untrusted, stale, unlisted and unsupported changes',async({native})=>{
  createFleet(native.root)
  const initial=await native.invoke<Workspace>({token:'',request:{op:'bootstrap'}})
  const link:DeviceLink={kind:'hosted',owner:'codex',platform:'linux'}
  const op={op:'busDevice' as const,poolSha256:'a'.repeat(64),head:5,link}
  await expect(native.invoke({token:initial.token,request:op})).rejects.toThrow()
  const {token}=await native.trust()
  const call=<T,>(request:Operation)=>native.invoke<T>({token,request})
  await call({op:'teamInit',shareAll:true})
  const data=await call<BusReport>({op:'bus'})
  const review={...op,poolSha256:data.pool_sha256,head:data.head}
  for(const invalid of [
    {...link,measurement:true},{...link,platform:'other'},{...link,owner:'stranger'},
    {kind:'connected',host:'peer-not-in-pool',agents:['codex']},
    {kind:'connected',host:'local',agents:['codex','codex']},
    {kind:'connected',host:'local',agents:['codex,local']},
    {kind:'connected',host:'--measurement',agents:['codex']},
    {kind:'share',owner:'codex',agents:['local']},
  ])await expect(call({...review,link:invalid as DeviceLink})).rejects.toThrow()
  await expect(call({...review,poolSha256:'f'.repeat(64)})).rejects.toThrow()
  expect((await call<BusReport>({op:'bus'})).head).toBe(data.head)
  const after=await call<BusReport>(review)
  await expect(call({...review,link:{kind:'connected',host:'local',agents:['local']}})).rejects.toThrow()
  await expect(call({...review,head:after.head,link:{...link,platform:'windows'}})).rejects.toThrow()
  expect((await call<BusReport>({op:'bus'})).devices).toEqual(after.devices)
  expect(existsSync(join(native.root,'events'))).toBe(false)
})
