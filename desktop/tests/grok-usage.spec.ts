import { expect, test, type Page } from '@playwright/test'
import type { Operation, Snapshot, Workspace } from '../src/types'

const poolSha256='a'.repeat(64),bindingSha256='b'.repeat(64)
const inspect={op:'grokUsage',poolSha256}
const now=1_900_000_000
async function factory(page:Page,options:{mac?:boolean;trusted?:boolean;watch?:boolean}={}){
  await page.clock.install({time:now*1000})
  const trusted=options.trusted??true
  const workspace:Workspace={name:'Example',file:'/sample/pool.json',token:'c'.repeat(64),
    access:{trusted,allIn:trusted,autoRefresh:false,rolling:[]},grokBinding:options.watch?bindingSha256:null}
  const weekly={kind:'observed',limit:100,remaining:26,used:74,observed_at:now-30,observed_remaining_bps:2600,
    reset_at:now+86400,expires_at:null,expired:false,error:null,valid_until:now+900}
  const snapshot:Snapshot={
    pool_sha256:poolSha256,as_of:now,all_in:trusted,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    model_sources:[],recovery_windows:[],windows:{'weekly-custom':weekly},collectors:{},disabled_workers:{},mix:{calls:{}},
    workers:{},actions:{},eligible_actions:{},groups:{},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,
      other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
  }
  const fixture={pin:bindingSha256,missing:false,failed:false,next:now-1,accessibility:false,chrome:'prompt'}
  const calls:Operation[]=[],errors:string[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('meterFixture',({token,request:r}:{token:string;request:Operation})=>{
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='bootstrap')return workspace
    if(token!==workspace.token)errors.push('Wrong workspace')
    if(r.op==='snapshot'&&!r.refresh)return snapshot
    if(r.op==='history')return {turns:[],unreadable:0}
    calls.push(r)
    if(r.op==='usageAccess')return {version:1,pool_sha256:poolSha256,accessibility:fixture.accessibility,chrome:fixture.chrome}
    if(r.op==='grokMonitor'){
      workspace.grokBinding=r.bindingSha256
      return workspace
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
  await page.getByRole('navigation').getByRole('button',{name:'Usage',exact:true}).click()
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  await expect(button('Allowances')).toBeVisible()
  expect(calls).toEqual([])
  const meter=page.getByRole('region',{name:'Grok weekly usage'})
  return {fixture,calls,errors,button,meter,weekly}
}

test('Mac permission setup stays separate from data reads, monitoring and opening a tab',async({page})=>{
  const {fixture,calls,errors,button,meter}=await factory(page)
  await button('Grok').click()
  await expect(meter).toContainText('74%')
  const access=page.getByRole('region',{name:'Mac reader permissions'})
  await expect(access).toBeVisible()
  expect(calls).toEqual([inspect])
  const check={op:'usageAccess',poolSha256}
  await button('Check Mac access').click()
  await expect(access).toContainText('Accessibility needed')
  await expect(button('Request Chrome automation')).toHaveCount(0)
  await button('Request Accessibility').click()
  await expect(button('Check Mac access')).toBeEnabled()
  expect(calls).toEqual([inspect,check,{...check,request:'accessibility'}])
  fixture.accessibility=true
  await button('Check Mac access').click()
  await expect(access).toContainText('Chrome needs your approval')
  fixture.chrome='denied'
  await button('Request Chrome automation').click()
  await expect(access).toContainText('Chrome automation denied')
  await expect(button('Request Chrome automation')).toHaveCount(0)
  fixture.chrome='allowed'
  await button('Check Mac access').click()
  await expect(access).toContainText('Both checks passed')
  await page.clock.fastForward(180_000)
  expect(calls).toEqual([inspect,check,{...check,request:'accessibility'},check,{...check,request:'automation'},check])
  expect(errors).toEqual([])
})

for(const theme of ['light','dark'] as const){
  test('Grok usage reviews the weekly mapping before each explicit Chrome action in '+theme,async({page})=>{
    await page.emulateMedia({colorScheme:theme})
    if(theme==='dark')await page.setViewportSize({width:790,height:580})
    const {fixture,weekly,calls,errors,button,meter}=await factory(page)
    await button('Grok').click()
    await expect(meter).toContainText('74%')
    await expect(meter).toContainText('Check due')
    await expect(meter).toContainText('Monitoring off')
    await expect(button('Check usage')).toHaveCount(0)
    await expect(button('Review monitoring')).toBeInViewport()
    await expect(meter.locator('img[data-brand="grok"]')).toBeVisible()
    await expect(meter).toContainText('weekly-custom')
    await expect(meter).not.toContainText(bindingSha256)
    expect(calls).toEqual([inspect])
    weekly.observed_remaining_bps=0
    fixture.next=now+600
    await button('Check now').click()
    await expect(meter).toContainText('100%')
    fixture.failed=true
    await button('Open and check').click()
    await expect(meter).toContainText('Check unavailable')
    await expect(meter).not.toContainText('100%')
    await expect.poll(()=>meter.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
    expect(calls).toEqual([inspect,{...inspect,bindingSha256,openUsage:false},{...inspect,bindingSha256,openUsage:true}])
    expect(errors).toEqual([])
  })
}

test('monitoring requires a reviewed mapping and the webview never reloads Chrome on a timer',async({page})=>{
  const {fixture,calls,errors,button,meter}=await factory(page)
  await button('Grok').click()
  await button('Review monitoring').click()
  await expect(meter).toContainText('Monitor weekly-custom on this Mac?')
  await button('Cancel').click()
  expect(calls).toEqual([inspect])
  await button('Review monitoring').click()
  await button('Enable monitoring').click()
  await expect(meter).toContainText('Monitoring · every 10 minutes')
  fixture.pin='d'.repeat(64)
  await page.clock.fastForward(61000)
  await expect(meter).toContainText('Mapping changed')
  await expect(button('Check now')).toHaveCount(0)
  await expect(meter).not.toContainText('74%')
  expect(calls.filter(r=>r.op==='grokMonitor')).toEqual([{op:'grokMonitor',poolSha256,bindingSha256}])
  for(const read of calls.filter(r=>r.op==='grokUsage'))expect(read).toEqual(inspect)
  await button('Stop monitoring').click()
  await expect(button('Review monitoring')).toBeVisible()
  expect(calls.filter(r=>r.op==='grokMonitor').at(-1)).toEqual({op:'grokMonitor',poolSha256,bindingSha256:null})
  expect(errors).toEqual([])
})

test('stale readings disappear and a missing local profile still allows revocation',async({page})=>{
  const {fixture,weekly,calls,errors,button,meter}=await factory(page,{watch:true})
  weekly.valid_until=now+8
  await button('Grok').click()
  await expect(meter).toContainText('74%')
  await page.clock.fastForward(11000)
  await expect(meter).toContainText('Stale reading')
  await expect(meter).not.toContainText('74%')
  fixture.missing=true
  await page.clock.fastForward(16000)
  await expect(meter).toContainText('browser.json')
  await expect(meter).not.toContainText('Do not display')
  await expect(button('Open and check')).toHaveCount(0)
  await button('Stop monitoring').click()
  await expect(button('Stop monitoring')).toHaveCount(0)
  expect(calls.filter(r=>r.op==='grokMonitor')).toEqual([{op:'grokMonitor',poolSha256,bindingSha256:null}])
  expect(errors).toEqual([])
})

for(const mac of [true,false]){
  test('Grok usage avoids profile access on '+(mac?'an untrusted workspace':'other platforms'),async({page})=>{
    const {button,calls,errors}=await factory(page,{mac,trusted:!mac})
    if(mac){
      await button('Grok').click()
      await expect(page.getByRole('main').getByRole('button',{name:'Review access'})).toBeVisible()
    }else await expect(button('Grok')).toHaveCount(0)
    expect(calls).toEqual([])
    expect(errors).toEqual([])
  })
}
