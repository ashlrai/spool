import {expect,test} from './app'
import {calm,demo} from './demo'
import type {Operation} from '../src/types'

type Mock={demoFactory:(frame:{request:Operation})=>Promise<unknown>;reportedCalls:string[];reportedFail:boolean}
test('reported metadata stays local, scoped, and retains a draft through a transient read failure',async({page})=>{
  page.setDefaultTimeout(5000)
  await demo(page,calm)
  const install=()=>page.evaluate(()=>{
    const shell=window as unknown as Mock,original=shell.demoFactory
    shell.reportedCalls=[];shell.reportedFail=false
    shell.demoFactory=async frame=>{
      shell.reportedCalls.push(frame.request.op)
      if(shell.reportedFail&&frame.request.op==='snapshot')throw Error('Synthetic snapshot unavailable')
      return original(frame)
    }
  })
  await install()
  const open=()=>page.getByRole('button',{name:'Customize',exact:true}).click()
  const close=()=>page.getByRole('button',{name:'Close customize',exact:true}).click()
  const drawer=page.getByRole('complementary',{name:'Customize Spool',exact:true})
  const section=drawer.getByRole('region',{name:'Reported account details',exact:true})
  const choice=section.getByLabel('Account',{exact:true})
  const fee=section.getByLabel('Monthly plan fee')
  const save=section.getByRole('button',{name:'Save reported details'})
  await test.step('Choose a unique trusted account',async()=>{
    await open()
    await expect(drawer).toBeVisible()
    await expect(section.getByRole('heading',{name:'Reported account details',exact:true})).toBeVisible()
    await expect(choice.locator('option').filter({hasText:/^Claude subscription \(Subscription\)$/})).toHaveCount(1)
    await expect(choice.locator('option').filter({hasText:/^Codex subscription \(Subscription\)$/})).toHaveCount(1)
    await expect(choice.locator('option').filter({hasText:/^OpenAI organization \(Organization\)$/})).toHaveCount(1)
    expect(await choice.locator('option').evaluateAll(options=>options.every(o=>/^(|account:\d+)$/.test((o as HTMLOptionElement).value)))).toBe(true)
    await choice.selectOption({label:'Claude subscription (Subscription)'},{timeout:5000})
    await expect(fee).toHaveValue('')
  })
  await test.step('Save locally without a native write',async()=>{
    await fee.fill('24.50')
    await section.getByLabel('Provider cap',{exact:true}).fill('100')
    await section.getByLabel('Cap period',{exact:true}).selectOption('monthly')
    await section.getByLabel('Cap enforcement',{exact:true}).selectOption('hard')
    await section.getByLabel('Reported provider state',{exact:true}).selectOption('disabled')
    await page.evaluate(()=>{(window as unknown as Mock).reportedCalls=[]})
    await save.click()
    await expect(section.getByText('Saved on this computer.')).toBeVisible()
    expect(await page.evaluate(()=>(window as unknown as Mock).reportedCalls.filter(op=>!['bootstrap','snapshot','outside','history','activity','compute','improve'].includes(op)))).toEqual([])
  })
  await test.step('Show reported facts beside the real limit',async()=>{
    await close()
    const row=page.locator('[data-account="claude"]')
    await row.hover()
    await expect(page.locator('.accountTip')).toContainText('Reported monthly plan fee: USD 24.50')
    await expect(page.locator('.accountTip')).toContainText('Reported provider state: disabled')
    await expect(page.locator('.accountTip')).toContainText('5 hours')
  })
  await test.step('Reload and separate same-ID subscription and organization',async()=>{
    await page.reload();await install()
    await open();await choice.selectOption({label:'Claude subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('24.50')
    await choice.selectOption({label:'Codex subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('')
    await fee.fill('12');await save.click();await expect(section.getByText('Saved on this computer.')).toBeVisible()
    await choice.selectOption({label:'OpenAI organization (Organization)'},{timeout:5000});await expect(fee).toHaveValue('')
    await fee.fill('34');await save.click();await expect(section.getByText('Saved on this computer.')).toBeVisible()
    await choice.selectOption({label:'Codex subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('12')
    await choice.selectOption({label:'OpenAI organization (Organization)'},{timeout:5000});await expect(fee).toHaveValue('34')
    await section.getByRole('button',{name:'Clear',exact:true}).click();await expect(fee).toHaveValue('')
    await choice.selectOption({label:'Codex subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('12')
    await section.getByRole('button',{name:'Clear',exact:true}).click();await expect(fee).toHaveValue('')
    await choice.selectOption({label:'Claude subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('24.50')
    await fee.fill('30')
  })
  await test.step('Preserve draft and block writes during a temporary read failure',async()=>{
    await page.evaluate(()=>{(window as unknown as Mock).reportedFail=true})
    await expect(section.getByText('Pool reading unavailable. Editing will resume when it returns.')).toBeVisible({timeout:15000})
    await expect(fee).toHaveValue('30');await expect(save).toBeDisabled()
    await page.evaluate(()=>{(window as unknown as Mock).reportedFail=false})
    await expect(save).toBeEnabled({timeout:15000});await expect(fee).toHaveValue('30')
  })
  await test.step('Clear exact record and verify after reload',async()=>{
    await section.getByRole('button',{name:'Clear',exact:true}).click()
    await expect(fee).toHaveValue('')
    const receipt=await page.evaluate(()=>({calls:(window as unknown as Mock).reportedCalls,keys:Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:'))}))
    expect(receipt.keys).toEqual([])
    // Only background reads, no write or usage operation from these local controls.
    expect(receipt.calls.filter(op=>!['bootstrap','snapshot','outside','history','activity','compute','improve'].includes(op))).toEqual([])
    await close();await page.reload();await open()
    await choice.selectOption({label:'Claude subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('')
  })
})

test('an exact duplicate is unavailable without hiding a distinct account sharing its bare ID',async({page})=>{
  const accounts=calm.snapshot.accounts!
  const duplicate=accounts.find(a=>a.id==='openai'&&a.kind==='Subscription')!
  await demo(page,{...calm,snapshot:{...calm.snapshot,accounts:[...accounts,{...duplicate,name:'Other subscription'}]}})
  await page.getByRole('button',{name:'Customize',exact:true}).click()
  const section=page.getByRole('region',{name:'Reported account details',exact:true})
  const choice=section.getByLabel('Account',{exact:true})
  await expect(choice.locator('option').filter({hasText:/^OpenAI organization \(Organization\)$/})).toHaveCount(1)
  await expect(choice.locator('option').filter({hasText:/^Codex subscription \(Subscription\)$/})).toHaveCount(0)
  await expect(choice.locator('option').filter({hasText:/^Other subscription \(Subscription\)$/})).toHaveCount(0)
})

for(const failure of ['missing','rejected'] as const){
  test('reported details fail visibly without writing when the digest is '+failure,async({page})=>{
    await page.addInitScript(failure=>{
      if(failure==='missing')Object.defineProperty(Crypto.prototype,'subtle',{get:()=>undefined})
      else Object.defineProperty(SubtleCrypto.prototype,'digest',{value:()=>Promise.reject(Error('Private synthetic digest diagnostic'))})
    },failure)
    await demo(page,calm)
    await page.getByRole('button',{name:'Customize',exact:true}).click()
    const section=page.getByRole('region',{name:'Reported account details',exact:true})
    await section.getByLabel('Account',{exact:true}).selectOption({label:'Claude subscription (Subscription)'},{timeout:5000})
    await expect(section.getByRole('status')).toHaveText('This computer could not prepare a secure identity for the reported details. Nothing was changed.')
    await expect(section).not.toContainText('Private synthetic digest diagnostic')
    await expect(section.getByRole('button',{name:'Save reported details'})).toHaveCount(0)
    expect(await page.evaluate(()=>Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:')))).toEqual([])
  })
}

for(const ending of ['confirmed','revoked','removed'] as const){
  test('warm cached accounts wait for current bootstrap and snapshot: '+ending,async({page})=>{
    const replies:Record<string,unknown>={...calm}
    await demo(page,replies)
    const open=()=>page.getByRole('button',{name:'Customize',exact:true}).click()
    const close=()=>page.getByRole('button',{name:'Close customize',exact:true}).click()
    const section=page.getByRole('region',{name:'Reported account details',exact:true})
    const choice=section.getByLabel('Account',{exact:true})
    const fee=section.getByLabel('Monthly plan fee')
    const save=section.getByRole('button',{name:'Save reported details'})
    await open();await choice.selectOption({label:'Claude subscription (Subscription)'})
    await fee.fill('24.50');await save.click()
    await expect(section.getByText('Saved on this computer.')).toBeVisible()
    await close()
    // Ask the existing app for its real warm cache, not a guessed build module URL.
    await expect.poll(()=>page.evaluate(()=>!!localStorage.getItem('spool.last'))).toBe(true)
    const cached=await page.evaluate(()=>JSON.parse(localStorage.getItem('spool.last')!))
    expect(cached.session.access.trusted).toBe(true)
    const before=await page.evaluate(()=>Object.fromEntries(Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:')).map(k=>[k,localStorage.getItem(k)])))
    expect(Object.keys(before)).toHaveLength(1)
    let allowBootstrap!:(value:unknown)=>void,allowSnapshot!:(value:unknown)=>void
    const heldBootstrap=new Promise(resolve=>{allowBootstrap=resolve}),heldSnapshot=new Promise(resolve=>{allowSnapshot=resolve})
    let bootReads=0,poolReads=0
    Object.defineProperty(replies,'bootstrap',{get:()=>{bootReads++;return heldBootstrap},configurable:true})
    Object.defineProperty(replies,'snapshot',{get:()=>{poolReads++;return heldSnapshot},configurable:true})
    try{
      await page.reload()
      await expect.poll(()=>bootReads).toBeGreaterThan(0)
      await open()
      await expect(section.getByText('Waiting for a fresh pool reading. Reported details are not available yet.')).toBeVisible()
      await expect(choice.locator('option')).toHaveCount(1)
      await expect(save).toHaveCount(0)
      await close()
      const row=page.locator('[data-account="claude"]')
      await row.hover()
      await expect(page.locator('.accountTip')).toBeVisible()
      await expect(page.locator('.accountTip')).not.toContainText('Reported monthly plan fee')
      const session=ending==='revoked'?{...cached.session,access:{...cached.session.access,trusted:false}}:cached.session
      allowBootstrap(session)
      await expect.poll(()=>poolReads).toBeGreaterThan(0)
      await open();await expect(choice.locator('option')).toHaveCount(1)
      await expect(save).toHaveCount(0)
      allowSnapshot(ending==='removed'?{...calm.snapshot,accounts:calm.snapshot.accounts!.filter(a=>a.id!=='claude')}:
        ending==='revoked'?{...calm.snapshot,accounts:calm.snapshot.accounts!.map(a=>a.id==='claude'?{...a,name:'Current Claude subscription'}:a)}:calm.snapshot)
      if(ending==='confirmed'){
        await choice.selectOption({label:'Claude subscription (Subscription)'})
        await expect(fee).toHaveValue('24.50')
        await expect(save).toBeEnabled()
      }else if(ending==='revoked'){
        await close();await expect(page.locator('[data-account="claude"]')).toContainText('Current Claude')
        await open();await expect(choice.locator('option')).toHaveCount(1)
        await expect(save).toHaveCount(0)
      }else{
        await expect(choice.locator('option').filter({hasText:/^Codex subscription/})).toHaveCount(1)
        await expect(choice.locator('option').filter({hasText:/^Claude subscription/})).toHaveCount(0)
        await expect(save).toHaveCount(0)
      }
      expect(await page.evaluate(()=>Object.fromEntries(Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:')).map(k=>[k,localStorage.getItem(k)])))).toEqual(before)
    }finally{allowBootstrap(cached.session);allowSnapshot(calm.snapshot)}
  })
}

test('same-workspace revoked bootstrap keeps reported details hidden after a passive snapshot recovers',async({page})=>{
  await demo(page,calm)
  const open=()=>page.getByRole('button',{name:'Customize',exact:true}).click()
  const close=()=>page.getByRole('button',{name:'Close customize',exact:true}).click()
  const section=page.getByRole('region',{name:'Reported account details',exact:true})
  const choice=section.getByLabel('Account',{exact:true})
  const fee=section.getByLabel('Monthly plan fee')
  const save=section.getByRole('button',{name:'Save reported details'})
  await open();await choice.selectOption({label:'Claude subscription (Subscription)'})
  await fee.fill('24.50');await save.click()
  await expect(section.getByText('Saved on this computer.')).toBeVisible()
  const before=await page.evaluate(()=>Object.fromEntries(Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:')).map(k=>[k,localStorage.getItem(k)])))
  await fee.fill('30')
  await page.evaluate(()=>{
    const shell=window as unknown as {demoFactory:Mock['demoFactory'];reportPhase:'revoke'|'recover';revokedReceipts:number;recoveredReads:number}
    const original=shell.demoFactory
    shell.reportPhase='revoke';shell.revokedReceipts=0;shell.recoveredReads=0
    shell.demoFactory=async frame=>{
      if(frame.request.op==='snapshot'&&shell.reportPhase==='revoke')throw Error('Synthetic pool unavailable')
      if(frame.request.op==='bootstrap'&&shell.reportPhase==='revoke'){
        const ws=await original(frame) as import('../src/types').Workspace
        shell.revokedReceipts++
        return {...ws,access:{...ws.access,trusted:false}}
      }
      if(frame.request.op==='snapshot'&&shell.reportPhase==='recover'){
        const snapshot=await original(frame) as import('../src/types').Snapshot
        if(!frame.request.refresh)shell.recoveredReads++
        return {...snapshot,as_of:snapshot.as_of+1,accounts:snapshot.accounts?.map(a=>a.id==='claude'?{...a,name:'Current Claude subscription'}:a)}
      }
      return original(frame)
    }
  })
  await expect.poll(()=>page.evaluate(()=>(window as unknown as {revokedReceipts:number}).revokedReceipts),{timeout:15000}).toBeGreaterThan(0)
  await expect(choice.locator('option')).toHaveCount(1)
  await expect(save).toHaveCount(0)
  await page.evaluate(()=>{(window as unknown as {reportPhase:string}).reportPhase='recover'})
  await close()
  await expect.poll(()=>page.evaluate(()=>(window as unknown as {recoveredReads:number}).recoveredReads),{timeout:15000}).toBeGreaterThan(0)
  const row=page.locator('[data-account="claude"]')
  await expect(row).toContainText('Current Claude')
  await row.hover();await expect(page.locator('.accountTip')).toBeVisible()
  await expect(page.locator('.accountTip')).not.toContainText('Reported monthly plan fee')
  await open();await expect(choice.locator('option')).toHaveCount(1)
  await expect(save).toHaveCount(0)
  expect(await page.evaluate(()=>Object.fromEntries(Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:')).map(k=>[k,localStorage.getItem(k)])))).toEqual(before)
})

test('barred recovery with a same-token revoked workspace does not rebind reported details',async({page})=>{
  await demo(page,calm)
  const open=()=>page.getByRole('button',{name:'Customize',exact:true}).click()
  const close=()=>page.getByRole('button',{name:'Close customize',exact:true}).click()
  const section=page.getByRole('region',{name:'Reported account details',exact:true})
  const choice=section.getByLabel('Account',{exact:true})
  const fee=section.getByLabel('Monthly plan fee')
  const save=section.getByRole('button',{name:'Save reported details'})
  await open();await choice.selectOption({label:'Claude subscription (Subscription)'})
  await fee.fill('24.50');await save.click()
  await expect(section.getByText('Saved on this computer.')).toBeVisible()
  const before=await page.evaluate(()=>Object.fromEntries(Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:')).map(k=>[k,localStorage.getItem(k)])))
  await close()
  await page.evaluate(()=>{
    const shell=window as unknown as {demoFactory:Mock['demoFactory'];barredReceipts:number;barredRevokedReceipts:number;postBarredReads:number;resumePool:()=>void}
    const original=shell.demoFactory
    shell.barredReceipts=0;shell.barredRevokedReceipts=0;shell.postBarredReads=0
    const held=new Promise<void>(resolve=>{shell.resumePool=resolve})
    let failed=false
    shell.demoFactory=async frame=>{
      if(frame.request.op==='snapshot'&&!frame.request.refresh){
        if(!failed){failed=true;throw Error('Synthetic pool unavailable')}
        await held
        const snapshot=await original(frame) as import('../src/types').Snapshot
        shell.postBarredReads++
        return {...snapshot,as_of:snapshot.as_of+1,accounts:snapshot.accounts?.map(a=>a.id==='claude'?{...a,name:'Current Claude subscription'}:a)}
      }
      if(frame.request.op==='bootstrap'&&failed){
        if(!shell.barredReceipts){
          shell.barredReceipts++
          return {barred:{id:'synthetic-other-target',name:'Synthetic target',folder:null,denied:false}}
        }
        const ws=await original(frame) as import('../src/types').Workspace
        shell.barredRevokedReceipts++
        return {...ws,access:{...ws.access,trusted:false}}
      }
      return original(frame)
    }
  })
  try{
    await expect.poll(()=>page.evaluate(()=>(window as unknown as {barredReceipts:number}).barredReceipts),{timeout:15000}).toBe(1)
    await expect.poll(()=>page.evaluate(()=>(window as unknown as {barredRevokedReceipts:number}).barredRevokedReceipts),{timeout:15000}).toBeGreaterThan(0)
    // Release the passive read only after the separately retried barred bootstrap returned.
    await page.evaluate(()=>(window as unknown as {resumePool:()=>void}).resumePool())
    await expect.poll(()=>page.evaluate(()=>(window as unknown as {postBarredReads:number}).postBarredReads),{timeout:15000}).toBeGreaterThan(0)
    const row=page.locator('[data-account="claude"]')
    await expect(row).toContainText('Current Claude')
    await row.hover();await expect(page.locator('.accountTip')).not.toContainText('Reported monthly plan fee')
    await open();await expect(choice.locator('option')).toHaveCount(1)
    await expect(save).toHaveCount(0)
    expect(await page.evaluate(()=>Object.fromEntries(Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:')).map(k=>[k,localStorage.getItem(k)])))).toEqual(before)
  }finally{await page.evaluate(()=>(window as unknown as {resumePool:()=>void}).resumePool())}
})

test('local reported balances stay distinct from usable limits and show date precision',async({page})=>{
  page.setDefaultTimeout(5000)
  const at=1893492000,now=new Date(at*1000).toISOString()
  const team={id:'sample-team',name:'Sample Team',kind:'Subscription',mark:'grok',maker:'Example',
    groups:['sample-team'],workers:[],state:'unread',limits:[{id:'sample-team-week',name:'Weekly',state:'unread' as const}]}
  const accounts=[...calm.snapshot.accounts!,team]
  await demo(page,{...calm,snapshot:{...calm.snapshot,accounts}},at)
  await page.evaluate(()=>{
    const shell=window as unknown as Mock,original=shell.demoFactory
    shell.reportedCalls=[];shell.demoFactory=async frame=>{shell.reportedCalls.push(frame.request.op);return original(frame)}
  })
  await page.getByRole('button',{name:'Customize',exact:true}).click()
  const section=page.getByRole('region',{name:'Reported account details',exact:true})
  await section.getByLabel('Account',{exact:true}).selectOption({label:'Sample Team (Subscription)'})
  const add=section.getByRole('button',{name:'Add reported balance',exact:true})
  await add.click()
  const first=section.getByRole('region',{name:'Reported balance 1',exact:true})
  await first.getByLabel('Meter name').fill('Weekly')
  await first.getByLabel('Quantity',{exact:true}).fill('1.234567')
  await first.getByLabel('Observed at (UTC)').fill(now)
  await first.getByLabel('Boundary',{exact:true}).selectOption('reset')
  await first.getByLabel('Boundary date').fill('2030-01-07')
  await add.click()
  const second=section.getByRole('region',{name:'Reported balance 2',exact:true})
  await second.getByLabel('Meter name').fill('Daily credit')
  await second.getByLabel('Quantity type').selectOption('USD_left')
  await second.getByLabel('Quantity',{exact:true}).fill('0')
  await second.getByLabel('Observed at (UTC)').fill(new Date((at-301)*1000).toISOString())
  await section.getByRole('button',{name:'Save reported details'}).click()
  await expect(section.getByText('Saved on this computer.')).toBeVisible()
  await page.getByRole('button',{name:'Close customize',exact:true}).click()
  const row=page.locator('[data-account="sample-team"]')
  await expect(row).toContainText('Reported: 98.765433% left')
  await expect(row).toContainText('Weekly')
  await expect(row).toContainText('Reset 2030-01-07 (date only)')
  await expect(row).toContainText('Old report: USD 0 left')
  await expect(row).toHaveAttribute('aria-label',/not a usable limit/)
  await expect(row.locator('.strand i')).toHaveCount(0)
  await row.hover()
  await expect(page.locator('.accountTip')).toContainText('Reported: Weekly 98.765433% left')
  await expect(page.locator('.accountTip')).toContainText('not a usable limit')
  const other=page.locator('[data-account="claude"]')
  await expect(other).not.toContainText('98.765433')
  expect(await page.evaluate(()=>(window as unknown as Mock).reportedCalls.filter(op=>!['bootstrap','snapshot','outside','history','activity','compute','improve'].includes(op)))).toEqual([])
})

test('preview an explicit matched provider receipt without saving or changing the resource pool',async({page})=>{
  const at=1893492000,observedAt=new Date(at*1000).toISOString()
  const team={id:'sample-team',name:'Sample Team',kind:'Subscription',maker:'xAI',mark:'grok',groups:['sample-team'],workers:[],state:'unread',limits:[]}
  await demo(page,{...calm,snapshot:{...calm.snapshot,accounts:[...calm.snapshot.accounts!,team]}},at)
  await page.getByRole('button',{name:'Customize',exact:true}).click()
  const section=page.getByRole('region',{name:'Reported account details',exact:true})
  await section.getByLabel('Account',{exact:true}).selectOption({label:'Sample Team (Subscription)'})
  const receipt={version:1,source:'grok-team',account:{id:'sample-team',name:'Sample Team',providerAccount:'Example login',workspace:'Example workspace'},readings:[
    {id:'primary',surface:'team-billing',value:'92',observedAt,boundary:{kind:'reset',date:'2030-01-31',zone:'UTC'}},
    {id:'other',surface:'team-billing',value:'0',observedAt,boundary:{kind:'reset',date:'2030-01-31',zone:'UTC'}},
    {id:'bot',surface:'bot-usage',value:'1.234567',observedAt,boundary:{kind:'reset',date:'2030-01-07',zone:'unknown'}},
    {id:'credit',surface:'team-billing',value:'250',observedAt,boundary:{kind:'expiry',date:'2030-02-01',zone:'UTC'}},
    {id:'overage',surface:'team-billing',value:'disabled',observedAt,boundary:{kind:'unknown',date:'',zone:'unknown'}}]}
  await section.getByLabel('Expected provider account').fill('Example login')
  await section.getByLabel('Expected provider workspace').fill('Example workspace')
  await section.getByLabel('Provider report JSON').fill(JSON.stringify(receipt))
  await section.getByRole('button',{name:'Preview report'}).click()
  const preview=section.getByRole('region',{name:'Provider report preview'})
  await expect(preview).toContainText('98.765433% left')
  await expect(preview).toContainText('Reset 2030-01-07 (date only)')
  await expect(preview).toContainText('Additional usage: disabled')
  expect(await page.evaluate(()=>Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:')))).toEqual([])
  await section.getByLabel('Account',{exact:true}).selectOption({label:'Grok subscription (Subscription)'})
  await expect(preview).toHaveCount(0)
  await section.getByLabel('Expected provider account').fill('Example login')
  await section.getByLabel('Expected provider workspace').fill('Example workspace')
  await section.getByLabel('Provider report JSON').fill(JSON.stringify(receipt))
  await section.getByRole('button',{name:'Preview report'}).click()
  await expect(section.getByText('Report rejected. Check source, exact account and workspace, meter names and values.')).toBeVisible()
  await expect(preview).toHaveCount(0)
})
