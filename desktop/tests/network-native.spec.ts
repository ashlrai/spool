import { expect } from '@playwright/test'
import { existsSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import type { TeamReport } from '../src/Team'
import type { Operation } from '../src/types'
import { createFleet, test } from './native'

test('native team work validates the exact review, preserves other requests and recovers without replay',async({native})=>{
  createFleet(native.root)
  const {token}=await native.trust(true)
  const call=<T,>(request:Operation)=>native.invoke<T>({token,request})
  const team=(request:Operation)=>call<TeamReport>(request)
  const events=join(native.root,'events')
  const runs=()=>existsSync(events)?readFileSync(events,'utf8').split(/\r?\n/).filter(s=>s==='codex run'||s==='local run'):[]
  const initial=await team({op:'teamInit',shareAll:true})
  await team({op:'teamSend',to:'codex',id:'review-one',text:'Review the network checkpoint.'})
  const draft=await team({op:'teamSend',to:'local',id:'review-two',text:'Validate the shared computer totals.'})
  const review={
    op:'teamWork',poolSha256:initial.pool_sha256,revision:draft.revision,
    agents:['local','codex'],messages:['review-one','review-two'],
  } as const
  const request={...review,agents:[...review.agents],messages:[...review.messages]}
  const latest=await team({op:'teamSend',to:'local',id:'later',text:'Stay queued.'})
  await expect(call(request)).rejects.toThrow()
  request.revision=latest.revision
  await expect(call({...request,poolSha256:'0'.repeat(64)})).rejects.toThrow()
  await expect(call({...request,agents:['local']})).rejects.toThrow()
  await expect(call({...request,messages:['review-one','review-one']})).rejects.toThrow()
  await expect(call({...request,messages:[]})).rejects.toThrow()
  await expect(call({...request,messages:['--live','review-one']})).rejects.toThrow()
  expect(runs()).toHaveLength(0)
  const result=await call<{results:{message_id:string,status:string}[]}>(request)
  expect(result).toMatchObject({attempted:2,verified:2,held:0,deferred:0,units:2,revision:latest.revision})
  expect(result.results.map(r=>r.message_id).sort()).toEqual(request.messages)
  expect(runs().sort()).toEqual(['codex run','local run'])
  expect(JSON.stringify(result)).not.toContain('network checkpoint')
  const final=await team({op:'team'})
  const replies=final.messages.filter(m=>m.receipt)
  expect(replies.map(m=>m.reply_to).sort()).toEqual(request.messages)
  expect(final.messages.find(m=>m.id==='later')?.acknowledged_at).toBeUndefined()
  const net=await call<{head:number;events:{kind:string}[]}>({op:'bus'})
  expect(net.events.filter(e=>e.kind==='reply_verified')).toHaveLength(2)
  expect(JSON.stringify(net)).not.toContain('network checkpoint')
  await expect(call({...request,revision:final.revision})).rejects.toThrow()
  expect(runs()).toHaveLength(2)
  const info=await call<{pool_sha256:string}>({op:'accessReport',refresh:false})
  expect(info.pool_sha256).toEqual(initial.pool_sha256)
  await team({op:'teamSharing',shareAll:false,revision:final.revision})
  await expect(call({op:'teamRespond',id:'later'})).rejects.toThrow()
  expect(runs()).toHaveLength(2)
})

test('desktop reviews two worker requests and keeps unselected mail pending through the native engine',async({page,native})=>{
  createFleet(native.root)
  const {token}=await native.trust(true)
  const team=(request:Operation)=>native.invoke<TeamReport>({token,request})
  // Use stable message IDs in the isolated inbox. Only the desktop can
  // approve a selection or dispatch a worker in this test.
  await team({op:'teamInit',shareAll:true})
  const requests=[
    {to:'codex',id:'review-checkpoint',text:'Review checkpoint recovery for interrupted work.'},
    {to:'local',id:'verify-capacity',text:'Check the shared machine count.'},
    {to:'local',id:'next-release',text:'This request should remain in the mailbox.'},
  ]
  for(const item of requests)await team({op:'teamSend',...item})
  const events=join(native.root,'events')
  const runs=()=>existsSync(events)?readFileSync(events,'utf8').split(/\r?\n/).filter(s=>s.endsWith(' run')&&s!=='meter run').sort():[]
  await native.load(page)
  const nav=page.getByRole('navigation')
  await expect(nav.getByRole('button',{name:'Switch factory'})).toContainText('Atlas')
  const refresh=page.getByRole('button',{name:'Refresh usage and probes'})
  await refresh.click()
  await expect(refresh).toBeEnabled()
  await nav.getByRole('button',{name:'Agents',exact:true}).click()
  await page.getByRole('button',{name:'Shared memory',exact:true}).click()
  const view=page.getByRole('region',{name:'Team workspace'})
  await expect(page.getByRole('complementary',{name:'Leader'})).toContainText('project notes, pending leader handoffs and a network summary')
  const button=(name:string)=>view.getByRole('button',{name,exact:true})
  const dialog=view.getByRole('dialog')
  await button('Local mailbox 3').click()
  await button('Review worker replies').click()
  await expect(dialog.getByRole('checkbox')).toHaveCount(3)
  await expect(dialog.getByRole('checkbox',{checked:true})).toHaveCount(0)
  await expect(button('Review selected')).toBeDisabled()
  await expect(dialog).not.toContainText(requests[0].text)
  await button('Inspect message review-checkpoint').click()
  await expect(dialog).toContainText(requests[0].text)
  await dialog.getByRole('checkbox',{name:'Select review-checkpoint for codex'}).check()
  await dialog.getByRole('checkbox',{name:'Select verify-capacity for local'}).check()
  await button('Review selected').click()
  await expect(dialog).toContainText('All-in access')
  await expect(dialog).toContainText('review-checkpoint')
  await expect(dialog).toContainText('verify-capacity')
  await expect(dialog).not.toContainText('next-release')
  await expect(dialog).not.toContainText(requests[0].text)
  await expect(dialog).toContainText('2 of 8 selected · Up to 2 units')
  // The test runner is a generic Python adapter. Its bound worker keys
  // still identify which icon belongs to each row in this review.
  await expect(dialog.locator('.tmRequest').filter({hasText:'review-checkpoint'}).locator('[data-brand=codex]')).toBeVisible()
  await expect(dialog.locator('.tmRequest').filter({hasText:'verify-capacity'}).locator('svg.lucide-cpu')).toBeVisible()
  expect(runs()).toEqual([])
  if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,'team-review.png'),animations:'disabled'})
  await button('Run 2 replies').click()
  await expect(dialog).toContainText('2 verified · 0 restored · 0 held · 0 deferred')
  await expect(dialog).toContainText('2 attempted · 2 units')
  await button('Open reply to review-checkpoint').click()
  await expect(dialog).toContainText('Verified reply · Codex')
  await expect(dialog).toContainText('The local worker can take the next job.')
  await button('Close').click()
  await button('Review worker replies').click()
  await expect(dialog.getByRole('checkbox')).toHaveCount(1)
  await expect(dialog.getByRole('checkbox',{name:'Select next-release for local'})).not.toBeChecked()
  await button('Cancel').click()
  await page.getByRole('button',{name:'Network',exact:true}).click()
  const network=page.getByRole('region',{name:'Agent network'})
  await network.getByLabel('Event kind').selectOption('reply_verified')
  await expect(network.getByText('Verified reply',{exact:true})).toHaveCount(2)
  const verified=network.getByRole('region',{name:'Network events'})
  await expect(verified.getByRole('button',{name:'Focus Codex'}).locator('[data-brand=codex]')).toBeVisible()
  await expect(verified.getByRole('button',{name:'Focus Local model'}).locator('svg.lucide-cpu')).toBeVisible()
  await expect(network).not.toContainText(requests[0].text)

  const final=await team({op:'team'})
  expect(final.messages.filter(m=>m.receipt).map(m=>m.reply_to).sort()).toEqual(['review-checkpoint','verify-capacity'])
  const waiting=final.messages.filter(m=>m.from==='operator'&&m.acknowledged_at==null)
  expect(waiting.map(m=>m.id)).toEqual(['next-release'])
  expect(runs()).toEqual(['codex run','local run'])
})
