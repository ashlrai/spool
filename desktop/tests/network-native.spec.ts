import { expect } from '@playwright/test'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import type { TeamReport } from '../src/Team'
import type { Operation, Workspace } from '../src/types'
import { visit } from './app'
import { createFleet, test } from './native'

test('a committed local message wakes Shared memory before the next poll',async({native,page})=>{
  createFleet(native.root)
  const initial=await native.invoke<Workspace>({token:'',request:{op:'bootstrap'}})
  const wait={op:'teamWait' as const,poolSha256:'0'.repeat(64),after:0}
  await expect(native.invoke({token:initial.token,request:wait})).rejects.toThrow(/Review this pool/)
  const {token}=await native.trust()
  const call=<T,>(request:Operation)=>native.invoke<T>({token,request})
  await call({op:'teamInit',shareAll:true})
  const sent=await call<TeamReport>({op:'teamSend',id:'ask',to:'codex',text:'Review locally.'})
  await expect(call(wait)).rejects.toThrow(/pool changed/)
  await expect(call({...wait,poolSha256:sent.pool_sha256,after:999999})).rejects.toThrow(/cursor outside retention/)
  const wakes:unknown[]=[]
  await native.load(page,async(request,said)=>{
    if(request.op==='teamWait')wakes.push([request.after,said])
    return said
  })
  await visit(page,'Shared memory')
  const team=page.getByRole('region',{name:'Team workspace'})
  await team.getByRole('button',{name:'Local mailbox 1'}).click()
  native.input({text:'Private reply.'},'team','send','--from','codex','--to','operator','--reply-to','ask','--id','answer')
  await expect(team.getByRole('button',{name:'Read message answer'})).toContainText('reply to ask',{timeout:5000})
  await expect(team).not.toContainText('Private reply.')
  expect(wakes).toEqual([[sent.bus_head,native.cli('bus','status').head]])
  expect(native.cli('team','inbox','--agent','operator').messages.map((m:{id:string})=>m.id)).toEqual(['answer'])
})

test('only one team wait can run and revoking trust during it drops the signal',async({native})=>{
  createFleet(native.root)
  const {token}=await native.trust()
  const team=await native.invoke<TeamReport>({token,request:{op:'teamInit',shareAll:true}})
  const request={op:'teamWait' as const,poolSha256:team.pool_sha256,after:team.bus_head!}
  const wait=()=>native.invoke<number>({token,request}).catch((e:Error)=>e.message)
  const waits=[wait(),wait()]
  expect(await Promise.race(waits)).toContain('Already waiting')
  await native.invoke({token,request:{op:'settings',access:{trusted:false,allIn:false,autoRefresh:false}}})
  native.input({text:'Local only.'},'team','send','--from','codex','--to','operator','--id','one')
  expect(await Promise.all(waits)).toContainEqual(expect.stringContaining('Review this pool'))
})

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
  await visit(page,'Shared memory')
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
  await expect(dialog).toContainText('2 of 8 selected, up to 2 units')
  // The test runner is a generic Python adapter. Its bound worker keys
  // still identify which icon belongs to each row in this review.
  await expect(dialog.locator('.tmRequest').filter({hasText:'review-checkpoint'}).locator('[data-brand=codex]')).toBeVisible()
  await expect(dialog.locator('.tmRequest').filter({hasText:'verify-capacity'}).locator('svg.lucide-cpu')).toBeVisible()
  expect(runs()).toEqual([])
  if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,'team-review.png'),animations:'disabled'})
  await button('Run 2 replies').click()
  // Both real CLI runs include independent worker startup and verification.
  await expect(dialog).toContainText('2 verified, 0 restored, 0 held, 0 deferred',{timeout:30_000})
  await expect(dialog).toContainText('2 attempted, 2 units')
  await button('Open reply to review-checkpoint').click()
  await expect(dialog).toContainText('Verified reply from Codex')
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

// All Slack receipts below belong to a synthetic local thread. No Slack
// operation or model worker is involved in setting up or relaying the reply.
test('a local MCP mailbox can pick up one reviewed Slack reply and answer without triggering a worker',async({native,page})=>{
  createFleet(native.root)
  const {token}=await native.trust(true)
  const team=(request:Operation)=>native.invoke<TeamReport>({token,request})
  const {pool_sha256:poolSha256}=await team({op:'teamInit',shareAll:true})
  writeFileSync(join(native.root,'contacts.json'),JSON.stringify({version:1,
    agents:[{id:'room',role:'agent',provider:'custom',channel:'external'}]}))
  const preview=native.cli('team','import','contacts.json')
  native.cli('team','import','contacts.json','--expect',preview.preview_sha256)
  const route={transport:'slack',workspace:'T0000000000',target:'C0000000000'}
  native.input(route,'bus','bind','--agent','room')
  const text='Which checks should we repeat?'
  const root='release'
  const draft=await team({op:'teamSend',to:'room',id:root,text})
  const {expect:digest}=native.cli('bus','preview','--id',root)
  const pin=['--id',root,'--expect',digest]
  native.cli('bus','claim',...pin)
  const {submitted}=native.cli('bus','pending','--id',root)
  const thread=submitted+'.100000'
  native.input({...route,external_id:thread,text},'bus','deliver',...pin)
  const reply='Please verify the offline recovery test on Windows.'
  const {id:source}=native.input({...route,external_id:submitted+'.100001',thread,text:reply},'bus','receive',...pin)
  const add:Operation={op:'addClient',revision:draft.revision,agent:'reviewer',provider:'openai',poolSha256}
  await expect(team(add)).rejects.toThrow()
  await expect(team({...add,poolSha256:'0'.repeat(64)})).rejects.toThrow()
  const noWorker=join(native.root,'events')
  const runs=()=>existsSync(noWorker)?readFileSync(noWorker,'utf8').split(/\r?\n/).filter(x=>x.endsWith(' run')&&x!=='meter run'):[]
  await native.load(page)
  await visit(page,'Shared memory')
  const view=page.getByRole('region',{name:'Team workspace'})
  const dialog=view.getByRole('dialog')
  const button=(name:string)=>view.getByRole('button',{name,exact:true})
  await view.getByRole('button',{name:/^Members /}).click()
  await expect(button('MCP setup').locator('img')).toHaveCSS('filter','none')
  await button('MCP setup').click()
  const field=dialog.getByLabel('Mailbox ID')
  await field.fill('leader')
  await expect(button('Create mailbox')).toBeDisabled()
  await field.fill('reviewer')
  await dialog.getByLabel('Provider label').selectOption('openai')
  await button('Create mailbox').click()
  await expect(dialog).toContainText('Mailbox created for reviewer')
  const write=dialog.getByRole('checkbox',{name:/Allow local contributions/})
  await expect(write).not.toBeChecked()
  await button('Show configuration').click()
  const config=dialog.getByLabel('Private client configuration')
  await expect(config).toBeVisible()
  const read=JSON.parse(await config.inputValue()).mcpServers['spool-team']
  expect(read.args.slice(2)).toEqual(['mcp','--agent','reviewer','--expect-pool',poolSha256])
  await write.check()
  await expect(config).toHaveCount(0)
  await button('Show configuration').click()
  await expect(config).toBeVisible()
  expect(JSON.parse(await config.inputValue()).mcpServers['spool-team'].args).toEqual([...read.args,'--contribute'])
  await button('Close').click()
  await expect(view).not.toContainText(read.command)
  await button('Local mailbox 2').click()
  await expect(view).not.toContainText(reply)
  await button('Read message '+source).click()
  const relay=dialog.getByRole('region',{name:'Local Slack handoff'})
  await expect(relay).toBeVisible()
  await expect(relay.getByRole('option')).toHaveCount(2)
  await relay.getByLabel('MCP teammate').selectOption('reviewer')
  await button('Review copy').click()
  await expect(button('Queue local copy')).toBeVisible()
  expect(native.cli('team','inbox','--agent','reviewer').messages).toHaveLength(0)
  await expect(dialog).not.toContainText(route.target)
  await expect(dialog).not.toContainText(thread)
  if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,'relay-review.png'),animations:'disabled'})
  await button('Queue local copy').click()
  await expect(relay).toContainText('Queued locally for reviewer.')
  await expect(button('Queue local copy')).toHaveCount(0)
  const mail=native.cli('team','inbox','--agent','reviewer').messages
  expect(mail).toHaveLength(1)
  expect(mail[0]).toMatchObject({text:reply,relay:{source,root,transport:'slack',untrusted:true}})
  expect(JSON.stringify(mail)).not.toContain(route.workspace)
  expect(native.cli('team','inbox','--agent','operator').messages.map((m:{id:string})=>m.id)).toEqual([source])
  await relay.getByRole('button',{name:'reviewer'}).click()
  await expect(dialog).toContainText('Copy of an external Slack reply')
  await expect(dialog.getByRole('button',{name:/Run with/})).toHaveCount(0)
  native.input({text:'Windows recovery passed with the native CLI.'},'team','send','--id','checked','--from','reviewer','--to','operator','--reply-to',mail[0].id)
  await button('Close').click()
  await page.reload()
  await visit(page,'Shared memory')
  await button('Local mailbox 4').click()
  await button('Read message '+source).click()
  await button('Open answer').click()
  await expect(dialog).toContainText('Windows recovery passed')
  await button('Draft reply to original thread').click()
  const body=dialog.getByLabel('Message text')
  await expect(body).toHaveValue('Windows recovery passed with the native CLI.')
  const summary='The Windows recovery check passed.'
  await body.fill(summary)
  await button('Save local draft').click()
  await button('View deliveries').click()
  const review=page.getByRole('dialog',{name:'Review Slack reply'})
  await page.getByRole('button',{name:'Review Slack draft',exact:true}).click()
  await expect(review).toContainText(summary)
  await expect(review).toContainText(thread)
  await expect(review).not.toContainText(reply)
  await expect(review.getByRole('alert')).toContainText('Slack is disconnected')
  await expect(review.getByRole('button',{name:'Continue to confirmation'})).toHaveCount(0)
  await review.getByRole('button',{name:'Close',exact:true}).click()
  await expect(review).toHaveCount(0)
  const bus=native.cli('bus','status')
  expect(bus.outbox).toMatchObject([{agent:'room',state:'awaiting_review',thread_root:root}])
  expect(bus.deliveries).toHaveLength(1)
  expect(JSON.stringify(bus)).not.toContain(summary)
  const packet=native.cli('bus','preview','--id',bus.outbox[0].id)
  expect(packet).toMatchObject({...route,text:summary,thread,thread_root:root})
  expect(runs()).toEqual([])
})

test('a stale handoff and changed sharing cannot grant local MCP access',async({native})=>{
  createFleet(native.root)
  const {token}=await native.trust()
  const invoke=(request:Operation)=>native.invoke<TeamReport>({token,request})
  const start=await invoke({op:'teamInit',shareAll:false})
  const poolSha256=start.pool_sha256
  const agent='reviewer'
  const attempt={op:'addClient',agent,provider:'custom',revision:start.revision,poolSha256} as const
  const config={op:'clientConfig',poolSha256,agent,contribute:false} as const
  const next=await invoke(attempt)
  await expect(invoke(config)).rejects.toThrow()
  await expect(invoke({...attempt,agent:'other'})).rejects.toThrow()
  const shared=await invoke({op:'teamSharing',shareAll:true,revision:next.revision})
  await expect(invoke({...config,agent:'local'})).rejects.toThrow()
  await expect(invoke({...config,agent:'operator'})).rejects.toThrow()
  await expect(invoke({...config,poolSha256:'0'.repeat(64)})).rejects.toThrow()
  expect(await invoke(config)).toHaveProperty('mcpServers')
  await invoke({op:'teamSharing',shareAll:false,revision:shared.revision})
  await expect(invoke(config)).rejects.toThrow()
})
