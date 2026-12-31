import { type Page } from '@playwright/test'
import { expect, soon, test, visit } from './app'
import type { GrantSource, Operation, Reading, Snapshot, Workspace } from '../src/types'

const poolSha256='a'.repeat(64),bindingSha256='b'.repeat(64)
const inspect={op:'grokUsage',poolSha256}
const pins={anthropic:'d'.repeat(64),openai:'e'.repeat(64)}
const grantInspect=(source:GrantSource)=>({op:'grantUsage',source,poolSha256})
const now=1_900_000_000
async function factory(page:Page,options:{mac?:boolean;trusted?:boolean;watch?:boolean;grantBindings?:Workspace['grantBindings'];grantPools?:Workspace['grantPools']}={}){
  await page.clock.install({time:now*1000})
  const trusted=options.trusted??true
  const workspace:Workspace={name:'Example',file:'/sample/pool.json',token:'c'.repeat(64),
    access:{trusted,allIn:trusted,autoRefresh:false},grokBinding:options.watch?bindingSha256:null,
    grantBindings:options.grantBindings,grantPools:options.grantPools}
  const weekly={kind:'observed',limit:100,remaining:26,used:74,observed_at:now-30,observed_remaining_bps:2600,
    reset_at:now+86400,expires_at:null,expired:false,error:null,valid_until:now+900}
  const grant=(source:GrantSource,window:string,bps:number)=>{
    const row:Reading={...weekly,observed_remaining_bps:bps,reset_at:now+3*86400,
      grant_check:{binding_sha256:pins[source],checked_at:weekly.observed_at,status:'observed',interval_seconds:120}}
    return {source,window,pin:pins[source],status:'',bps,row}
  }
  const grants={anthropic:grant('anthropic','project-alpha',4116),openai:grant('openai','beta-allocation',8920)}
  const snapshot:Snapshot={
    pool_sha256:poolSha256,as_of:now,all_in:trusted,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    windows:{'weekly-custom':weekly,
      ...Object.fromEntries(Object.values(grants).map(g=>[g.window,g.row]))},collectors:{},disabled_workers:{},mix:{calls:{}},
    workers:{},actions:{},eligible_actions:{},groups:{},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,
      other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
  }
  const fixture={pin:bindingSha256,missing:false,failed:false,next:now-1,accessibility:false,chrome:'prompt',accessError:''}
  const calls:Operation[]=[],errors:string[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('meterFixture',({token,request:r}:{token:string;request:Operation})=>{
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='outside')return {on:false,sessions:[]}
    if(r.op==='bootstrap')return workspace
    if(token!==workspace.token)errors.push('Wrong workspace')
    if(r.op==='snapshot'&&!r.refresh)return snapshot
    if(r.op==='history')return {turns:[],unreadable:0}
    calls.push(r)
    if(r.op==='usageAccess'){
      if(fixture.accessError)throw Error(fixture.accessError)
      return {version:1,pool_sha256:poolSha256,accessibility:fixture.accessibility,chrome:fixture.chrome}
    }
    if(r.op==='grokMonitor'){
      workspace.grokBinding=r.bindingSha256
      return workspace
    }
    if(r.op==='grantMonitor'){
      workspace.grantBindings={...workspace.grantBindings}
      if(r.bindingSha256)workspace.grantBindings[r.source]=r.bindingSha256
      else delete workspace.grantBindings[r.source]
      return workspace
    }
    if(r.op==='grantUsage'){
      const g=grants[r.source]
      if(g.status==='missing')throw Error('Private organization diagnostic')
      const available=!['inactive','unavailable'].includes(g.status)
      if(r.bindingSha256&&(g.status==='inactive'||g.status==='unavailable')){
        g.row.error='collector unavailable'
        g.row.unavailable_at=now
        g.row.grant_check={binding_sha256:g.pin,checked_at:now,status:g.status,interval_seconds:120}
      }
      return {version:1,source:g.source,native:true,window:g.window,pool_sha256:poolSha256,binding_sha256:g.pin,
        status:g.status||(r.bindingSha256?'observed':'ready'),interval_seconds:120,as_of:now,next_at:now+90,
        available,observed_at:g.row.observed_at,remaining_bps:available?g.bps:null,reset_at:available?g.row.reset_at:null}
    }
    if(r.op!=='grokUsage'){errors.push(r.op);return null}
    if(fixture.missing)throw Error('Do not display this diagnostic')
    return {version:1,source:'grok',native:true,window:'weekly-custom',pool_sha256:poolSha256,binding_sha256:fixture.pin,
      interval_seconds:600,as_of:now,next_at:fixture.next,available:!fixture.failed,observed_at:weekly.observed_at,
      status:r.bindingSha256?fixture.failed?'unavailable':'observed':'ready',
      remaining_bps:fixture.failed?null:weekly.observed_remaining_bps,reset_at:fixture.failed?null:weekly.reset_at}
  })
  await page.addInitScript(mac=>{
    Object.defineProperty(navigator,'platform',{value:mac?'MacIntel':'Linux x86_64'})
    const shell=window as unknown as {meterFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return shell.meterFixture(frame)
    }}})
  },options.mac??true)
  await page.goto('/')
  await visit(page,'Usage')
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  await expect(page.getByRole('list',{name:'Allowance left by provider'})).toBeVisible()
  expect(calls).toEqual([])
  const meter=page.getByRole('region',{name:'Grok weekly usage'})
  const card=(name:string)=>page.getByRole('region',{name:name+' API grants'})
  return {fixture,calls,errors,button,meter,weekly,grants,snapshot,anthropic:card('Anthropic'),openai:card('OpenAI')}
}

test('Mac permission setup stays separate from data reads, monitoring and opening a tab',async({page})=>{
  const {fixture,calls,errors,button,meter}=await factory(page)
  // The tabs stay in place, also where nothing can be read again.
  const top=()=>button('Grok').evaluate(e=>e.getBoundingClientRect().top)
  await expect(button('Check usage')).toBeVisible()
  const before=await top()
  await button('Grok').click()
  await expect(meter).toContainText('26%')
  await expect(button('Check usage')).toHaveCount(0)
  expect(await top()).toBe(before)
  const access=page.getByRole('region',{name:'Permissions on this Mac'})
  await expect(access).toBeVisible()
  expect(calls).toEqual([inspect])
  const check={op:'usageAccess',poolSha256}
  await button('Check permissions').click()
  await expect(access).toContainText('Accessibility needed')
  await expect(button('Request Chrome automation')).toHaveCount(0)
  await button('Request Accessibility').click()
  await expect(button('Check permissions')).toBeEnabled()
  expect(calls).toEqual([inspect,check,{...check,request:'accessibility'}])
  fixture.accessibility=true
  await button('Check permissions').click()
  await expect(access).toContainText('Chrome needs your approval')
  fixture.chrome='denied'
  await button('Request Chrome automation').click()
  await expect(access).toContainText('Chrome automation denied')
  await expect(button('Request Chrome automation')).toHaveCount(0)
  fixture.chrome='allowed'
  await button('Check permissions').click()
  await expect(access).toContainText('Accessibility allowed, Chrome automation allowed')
  await page.clock.fastForward(180_000)
  expect(calls).toEqual([inspect,check,{...check,request:'accessibility'},check,{...check,request:'automation'},check])
  expect(errors).toEqual([])
})

test('failed Mac permission checks do not guess a cause or show raw diagnostics',async({page})=>{
  const {fixture,calls,errors,button}=await factory(page)
  await button('Grok').click()
  const access=page.getByRole('region',{name:'Permissions on this Mac'})
  const check={op:'usageAccess',poolSha256}
  fixture.accessibility=true
  fixture.chrome='allowed'
  await button('Check permissions').click()
  await expect(access).toContainText('Accessibility allowed, Chrome automation allowed')
  fixture.accessError='Private synthetic diagnostic'
  await button('Check permissions').click()
  await expect(access.getByRole('alert')).toHaveText('Could not check permissions. Spool has not confirmed access. Try checking again for this factory.')
  await expect(access).not.toContainText('xcode-select')
  await expect(access).not.toContainText('Private synthetic diagnostic')
  await expect(access).not.toContainText('Accessibility allowed')
  await expect(button('Request Accessibility')).toHaveCount(0)
  await expect(button('Request Chrome automation')).toHaveCount(0)
  fixture.accessError=''
  await button('Check permissions').click()
  await expect(access).toContainText('Accessibility allowed, Chrome automation allowed')
  await expect(access.getByRole('alert')).toHaveCount(0)
  expect(calls).toEqual([inspect,check,check,check])
  expect(errors).toEqual([])
})

for(const theme of ['light','dark'] as const){
  test('Grok usage reviews the weekly mapping before each explicit Chrome action in '+theme,async({page})=>{
    await page.emulateMedia({colorScheme:theme})
    if(theme==='dark')await page.setViewportSize({width:790,height:580})
    const {fixture,weekly,calls,errors,button,meter}=await factory(page)
    await button('Grok').click()
    await expect(meter).toContainText('26%')
    await expect(meter).toContainText('Check due')
    await expect(meter).toContainText('Regular checks are off')
    await expect(button('Check usage')).toHaveCount(0)
    await expect(button('Check regularly')).toBeInViewport()
    await expect(meter.locator('img[data-brand="grok"]')).toBeVisible()
    await expect(meter).toContainText('weekly-custom')
    await expect(meter).not.toContainText(bindingSha256)
    expect(calls).toEqual([inspect])
    weekly.observed_remaining_bps=0
    fixture.next=now+600
    await button('Check now').click()
    await expect(meter).toContainText('0%')
    fixture.failed=true
    await button('Open and check').click()
    await expect(meter).toContainText('Could not be read')
    await expect(meter).not.toContainText('0%')
    await expect.poll(()=>meter.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
    expect(calls).toEqual([inspect,{...inspect,bindingSha256,openUsage:false},{...inspect,bindingSha256,openUsage:true}])
    expect(errors).toEqual([])
  })
}

test('monitoring requires a reviewed mapping and the webview never reloads Chrome on a timer',async({page})=>{
  const {fixture,calls,errors,button,meter}=await factory(page)
  await button('Grok').click()
  await button('Check regularly').click()
  await expect(meter).toContainText('Check weekly-custom every 10 minutes while Spool is open?')
  await button('Cancel').click()
  await expect(button('Check regularly')).toBeFocused()
  expect(calls).toEqual([inspect])
  await button('Check regularly').click()
  await button('Turn on').click()
  await expect(meter).toContainText('Checked every 10 minutes')
  fixture.pin='d'.repeat(64)
  await page.clock.fastForward(61000)
  await expect(meter).toContainText('Setup changed')
  await expect(button('Check now')).toHaveCount(0)
  await expect(meter).not.toContainText('26%')
  expect(calls.filter(r=>r.op==='grokMonitor')).toEqual([{op:'grokMonitor',poolSha256,bindingSha256}])
  for(const read of calls.filter(r=>r.op==='grokUsage'))expect(read).toEqual(inspect)
  await button('Stop regular checks').click()
  await expect(button('Check regularly')).toBeVisible()
  expect(calls.filter(r=>r.op==='grokMonitor').at(-1)).toEqual({op:'grokMonitor',poolSha256,bindingSha256:null})
  expect(errors).toEqual([])
})

test('stale readings disappear and a missing local profile still allows revocation',async({page})=>{
  const {fixture,weekly,calls,errors,button,meter}=await factory(page,{watch:true})
  weekly.valid_until=now+8
  await button('Grok').click()
  await expect(meter).toContainText('26%')
  await page.clock.fastForward(11000)
  await expect(meter).toContainText('Last reading is too old')
  await expect(meter).not.toContainText('26%')
  fixture.missing=true
  await page.clock.fastForward(16000)
  await expect(meter).toContainText('browser.json')
  await expect(meter).not.toContainText('Do not display')
  await expect(button('Open and check')).toHaveCount(0)
  await button('Stop regular checks').click()
  await expect(button('Stop regular checks')).toHaveCount(0)
  expect(calls.filter(r=>r.op==='grokMonitor')).toEqual([{op:'grokMonitor',poolSha256,bindingSha256:null}])
  expect(errors).toEqual([])
})

for(const mac of [true,false]){
  test('Grok and grant checks avoid profile access on '+(mac?'an untrusted workspace':'other platforms'),async({page})=>{
    const {button,calls,errors}=await factory(page,{mac,trusted:!mac})
    if(mac){
      await button('Grok').click()
      await expect(page.getByRole('main').getByRole('button',{name:'Review access'})).toBeVisible()
    }else await expect(button('Grok')).toHaveCount(0)
    if(mac){
      await button('Grants').click()
      await expect(page.getByRole('main').getByRole('button',{name:'Review access'})).toBeVisible()
      await expect(button('Show credit')).toHaveCount(0)
    }else await expect(button('Grants')).toHaveCount(0)
    expect(calls).toEqual([])
    expect(errors).toEqual([])
  })
}

for(const theme of ['light','dark'] as const){
  test('API grant checks require a local mapping and a separate Chrome action in '+theme,async({page})=>{
    await page.emulateMedia({colorScheme:theme})
    if(theme==='dark')await page.setViewportSize({width:700,height:610})
    const {button,anthropic,openai,calls,errors,grants}=await factory(page)
    await button('Grants').click()
    await expect(anthropic.locator('img[data-brand="anthropic"]')).toBeVisible()
    await expect(openai.locator('img[data-brand="openai"]')).toBeVisible()
    await expect(button('Check usage')).toHaveCount(0)
    await expect(button('Check now')).toHaveCount(0)
    await expect(page.getByRole('region',{name:'Permissions on this Mac'})).toBeVisible()
    await page.clock.fastForward(61_000)
    expect(calls).toEqual([])
    await anthropic.getByText('Show credit').click()
    await expect(anthropic).toContainText('41.16%')
    await expect(anthropic).toContainText('project-alpha')
    await expect(anthropic).toContainText('Ends in')
    await expect(anthropic).not.toContainText(pins.anthropic)
    await expect(openai).not.toContainText('89.2%')
    await openai.getByText('Show credit').click()
    await expect(openai).toContainText('89.2%')
    await expect(openai).toContainText('beta-allocation')
    expect(calls).toEqual([grantInspect('anthropic'),grantInspect('openai')])
    if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({path:process.env.SPOOL_TEST_SHOTS+'/grants-'+theme+'.png'})
    for(const card of [anthropic,openai])expect(await card.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
    grants.anthropic.status='inactive'
    await anthropic.getByText('Check now').click()
    await expect(anthropic).toContainText('No credit to use now')
    await expect(anthropic).not.toContainText('41.16%')
    grants.openai.status='unavailable'
    await openai.getByText('Open and check').click()
    await expect(openai).toContainText('Could not be read')
    await expect(openai).not.toContainText('89.2%')
    expect(calls.slice(2)).toEqual([{...grantInspect('anthropic'),bindingSha256:pins.anthropic,openUsage:false},
      {...grantInspect('openai'),bindingSha256:pins.openai,openUsage:true}])
    expect(errors).toEqual([])
  })
}

test('grant monitors use independent review, registration and revocation, with no webview polling',async({page})=>{
  const {button,anthropic,openai,calls,errors}=await factory(page,{grantBindings:{openai:pins.openai}})
  await button('Grants').click()
  await expect(openai.getByText('Stop regular checks')).toBeVisible()
  expect(calls).toEqual([])
  await anthropic.getByText('Show credit').click()
  await anthropic.getByText('Check regularly').click()
  await expect(anthropic).toContainText('every 2 minutes')
  await button('Cancel').click()
  await expect(button('Check regularly')).toBeFocused()
  expect(calls).toEqual([grantInspect('anthropic')])
  await anthropic.getByText('Check regularly').click()
  await button('Turn on').click()
  await expect(anthropic).toContainText('Checked every 2 minutes')
  await page.clock.fastForward(181_000)
  await expect(anthropic).toContainText('check due')
  await anthropic.getByText('Stop regular checks').click()
  await expect(anthropic.getByText('Stop regular checks')).toHaveCount(0)
  await expect(openai.getByText('Stop regular checks')).toBeVisible()
  expect(calls).toEqual([grantInspect('anthropic'),
    {op:'grantMonitor',source:'anthropic',poolSha256,bindingSha256:pins.anthropic},
    {op:'grantMonitor',source:'anthropic',poolSha256,bindingSha256:null}])
  expect(errors).toEqual([])
})

test('changed, missing and mismatched grant mappings never expose earlier balances or block revocation',async({page})=>{
  const {grants,button,anthropic,openai,calls,errors}=await factory(page,{grantBindings:pins})
  await button('Grants').click()
  grants.anthropic.pin='f'.repeat(64)
  grants.openai.status='missing'
  await anthropic.getByText('Show credit').click()
  await expect(anthropic).toContainText('Setup changed')
  await expect(anthropic).not.toContainText('41.16%')
  await openai.getByText('Show credit').click()
  await expect(openai).toContainText('browser.json')
  await expect(openai).not.toContainText('Private organization')
  await expect(button('Check now')).toHaveCount(0)
  await expect(button('Open and check')).toHaveCount(0)
  await openai.getByText('Stop regular checks').click()
  await expect(anthropic.getByRole('button',{name:'Stop regular checks'})).toBeVisible()
  grants.openai.status=''
  grants.openai.source='anthropic'
  await openai.getByText('Read the setup again').click()
  await expect(openai).toContainText('Look at the setup')
  await expect(openai).not.toContainText('89.2%')
  expect(calls).toEqual([grantInspect('anthropic'),grantInspect('openai'),
    {op:'grantMonitor',source:'openai',poolSha256,bindingSha256:null},grantInspect('openai')])
  expect(errors).toEqual([])
})

test('regular checks that an edit of the pool file ended say so before anybody reads the setup',async({page})=>{
  const {button,anthropic,openai,calls,errors}=await factory(page,{grantBindings:pins,
    grantPools:{anthropic:'f'.repeat(64),openai:poolSha256}})
  await button('Grants').click()
  await expect(anthropic).toContainText('Setup changed')
  await expect(anthropic).toContainText('This is not the setup you allowed.')
  await expect(anthropic).not.toContainText('41.16%')
  await expect(openai).toContainText('89.2%')
  await expect(openai).not.toContainText('Setup changed')
  expect(calls).toEqual([])
  await anthropic.getByText('Stop regular checks').click()
  await expect(anthropic).not.toContainText('Setup changed')
  expect(calls).toEqual([{op:'grantMonitor',source:'anthropic',poolSha256,bindingSha256:null}])
  expect(errors).toEqual([])
})

test('a stale or inconsistent observation cannot supply grant amounts or expiry',async({page})=>{
  const {grants,button,anthropic,openai,errors}=await factory(page)
  grants.openai.bps=1234
  grants.anthropic.row.valid_until=now+9
  await button('Grants').click()
  await anthropic.getByText('Show credit').click()
  await expect(anthropic).toContainText('41.16%')
  await openai.getByText('Show credit').click()
  await expect(openai).toContainText('Not known')
  await expect(openai).not.toContainText('12.34%')
  await page.clock.fastForward(12_000)
  await expect(anthropic).toContainText('Last reading is too old')
  await expect(anthropic).toContainText('Not known')
  await expect(anthropic).not.toContainText('41.16%')
  expect(errors).toEqual([])
})

test('expiry withdraws the selected grant and a changed refresh binding requires a new inspection',async({page})=>{
  const {grants,button,anthropic,openai,calls,errors}=await factory(page)
  grants.openai.row.reset_at=now+90
  await button('Grants').click()
  await openai.getByText('Show credit').click()
  await soon(page,expect=>expect(openai).toContainText('89.2%'))
  await page.clock.fastForward(100_000)
  await expect(openai).toContainText('Credit has ended')
  await expect(openai).not.toContainText('89.2%')
  await anthropic.getByText('Show credit').click()
  await expect(anthropic).toContainText('41.16%')
  grants.anthropic.pin='f'.repeat(64)
  await anthropic.getByText('Check now').click()
  await expect(anthropic).toContainText('Look at the setup')
  await expect(anthropic).not.toContainText('41.16%')
  await expect(anthropic.getByText('Check regularly')).toHaveCount(0)
  expect(calls).toEqual([grantInspect('openai'),grantInspect('anthropic'),
    {...grantInspect('anthropic'),bindingSha256:pins.anthropic,openUsage:false}])
  expect(errors).toEqual([])
})

test('saved grant bindings restore live readings without authorizing any Chrome actions',async({page})=>{
  const {button,anthropic,openai,calls,errors,grants}=await factory(page,{grantBindings:pins})
  await button('Grants').click()
  await expect(anthropic).toContainText('41.16%')
  await expect(openai).toContainText('89.2%')
  await expect(button('Check now')).toHaveCount(0)
  await expect(button('Open and check')).toHaveCount(0)
  await expect(button('Check regularly')).toHaveCount(0)
  await button('Allowances').click()
  await button('Grants').click()
  await expect(openai).toContainText('89.2%')
  const row=grants.anthropic.row
  row.observed_remaining_bps=2300
  row.observed_at=row.grant_check!.checked_at=now-8
  delete grants.openai.row.grant_check
  await page.clock.fastForward(5000)
  await expect(anthropic).toContainText('23%')
  await expect(openai).not.toContainText('89.2%')
  await expect(openai.getByText('Stop regular checks')).toBeVisible()
  expect(calls).toEqual([])
  await anthropic.getByRole('button',{name:'Stop regular checks'}).click()
  await expect(anthropic).not.toContainText('23%')
  await expect(anthropic.getByText('Check now')).toHaveCount(0)
  await anthropic.getByText('Show credit').click()
  await expect(anthropic.getByText('Check now')).toBeVisible()
  await expect(openai.getByText('Check now')).toHaveCount(0)
  expect(calls).toEqual([{op:'grantMonitor',source:'anthropic',poolSha256,bindingSha256:null},grantInspect('anthropic')])
  expect(errors).toEqual([])
})

test('new observed, inactive and unavailable checks supersede the last inspection and expire independently',async({page})=>{
  const {grants,snapshot,button,anthropic,openai,calls,errors}=await factory(page)
  await button('Grants').click()
  await anthropic.getByText('Show credit').click()
  await expect(anthropic).toContainText('41.16%')
  await openai.getByText('Show credit').click()
  await expect(openai).toContainText('89.2%')
  snapshot.as_of=now+3
  for(const {row,source} of Object.values(grants)){
    row.error='collector unavailable'
    row.unavailable_at=snapshot.as_of
    row.grant_check!.status=source==='anthropic'?'inactive':'unavailable'
    row.grant_check!.checked_at=snapshot.as_of
  }
  await page.clock.fastForward(5000)
  await expect(anthropic).toContainText('No credit to use now')
  await expect(openai).toContainText('Could not be read')
  await expect(anthropic).not.toContainText('41.16%')
  await expect(openai).not.toContainText('89.2%')
  await page.clock.fastForward(121_000)
  await expect(anthropic).toContainText('Check due')
  await expect(openai).toContainText('Check due')
  const row=grants.anthropic.row
  row.error=null
  delete row.unavailable_at
  row.grant_check!.status='observed'
  row.observed_at=row.grant_check!.checked_at=snapshot.as_of=now+125
  row.observed_remaining_bps=1700
  await page.clock.fastForward(5000)
  await expect(anthropic).toContainText('17%')
  delete row.grant_check
  await page.clock.fastForward(5000)
  await expect(anthropic).not.toContainText('17%')
  await expect(anthropic).not.toContainText('41.16%')
  expect(calls).toEqual([grantInspect('anthropic'),grantInspect('openai')])
  expect(errors).toEqual([])
})

test('ambiguous or malformed grant evidence cannot restore a balance',async({page})=>{
  const {grants,button,anthropic,openai,calls,errors}=await factory(page,{grantBindings:pins})
  await button('Grants').click()
  await expect(anthropic).toContainText('41.16%')
  const a=grants.anthropic.row.grant_check!,b=grants.openai.row.grant_check!
  b.binding_sha256=pins.anthropic
  await page.clock.fastForward(5000)
  await expect(anthropic).not.toContainText('41.16%')
  await expect(openai).not.toContainText('89.2%')
  b.binding_sha256=pins.openai
  a.interval_seconds=3600
  b.interval_seconds=60
  await page.clock.fastForward(5000)
  await expect(anthropic).toContainText('41.16%')
  await expect(openai).toContainText('89.2%')
  a.interval_seconds=3660
  b.interval_seconds=121
  await page.clock.fastForward(5000)
  await expect(anthropic).not.toContainText('41.16%')
  await expect(openai).not.toContainText('89.2%')
  a.interval_seconds=b.interval_seconds=120
  a.checked_at++
  b.status='inactive'
  grants.openai.row.unavailable_at=b.checked_at+1
  await page.clock.fastForward(5000)
  await expect(anthropic).not.toContainText('41.16%')
  await expect(openai).not.toContainText('No credit to use now')
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})
