import { type Page } from '@playwright/test'
import { expect, test, visit } from './app'
import { join } from 'node:path'
import type { Operation, Reading, Snapshot } from '../src/types'

// Synthetic allowances only. No engine, account or provider is contacted.
async function usage(page:Page,theme:'light'|'dark'='light',windows?:Record<string,Reading>){
  const token='a'.repeat(64),now=Math.floor(Date.now()/1000)
  const row=(bps:number|null,hours:number,error:string|null=null)=>({kind:'observed',limit:10000,remaining:bps??0,used:bps===null?null:10000-bps,
    observed_at:bps===null?null:now-40,observed_remaining_bps:bps,reset_at:bps===null?null:now+hours*3600+90,expires_at:null,
    valid_until:bps===null?null:now+800,expired:false,error}) as unknown as Reading
  const snapshot:Snapshot={
    pool_sha256:'b'.repeat(64),as_of:now,all_in:true,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    model_sources:[],recovery_windows:[],collectors:{},disabled_workers:{},mix:{calls:{}},workers:{},actions:{},eligible_actions:{},groups:{},
    windows:windows??{'claude-week':row(1300,92),fable:row(4600,92),'google-week':row(175,4),'google-short':row(10000,5),
      'grok-week':row(9900,140),'devin-max-week':row(7800,125),'codex-primary':row(0,115),
      'glm-short':row(null,0,'missing observation'),'glm-week':row(null,0,'missing observation'),'duet-week':row(null,0,'stale observation')},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
  }
  const errors:string[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('rackFixture',(frame:{request:Operation})=>{
    const r=frame.request
    if(r.op==='bootstrap')return {name:'Demo factory',file:'/test/pool.json',token,access:{trusted:true,allIn:true,autoRefresh:false,rolling:[]}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot')return snapshot
    errors.push(r.op);return null
  })
  await page.addInitScript(theme=>{
    localStorage.setItem('theme',theme)
    const shell=window as unknown as {rackFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return shell.rackFixture(frame)
    }}})
  },theme)
  await page.goto('/')
  await visit(page,'Usage')
  await expect(page.getByRole('heading',{name:'Usage',exact:true,level:1})).toBeVisible()
  const rack=page.getByRole('list',{name:'Allowance left by provider'})
  const thread=(text:string)=>rack.locator('.shelf>ul>li',{hasText:text}).locator('.spoolThread rect').first()
  return {rack,thread,errors,row}
}

test('the rack draws what is left and groups windows that share a provider',async({page})=>{
  const {rack,thread,errors}=await usage(page)
  const claude=rack.locator('.shelf[data-thread=claude]')
  await expect(claude).toContainText('13% left')
  await expect(claude).toContainText('Weekly')
  await expect(rack.locator('.shelf[data-thread=gemini]>ul>li')).toHaveCount(2)
  const width=async(text:string)=>Number(await thread(text).getAttribute('width'))
  expect(await width('100% left')).toBeGreaterThan(await width('78% left'))
  expect(await width('78% left')).toBeGreaterThan(await width('13% left'))
  expect(await width('13% left')).toBeGreaterThan(await width('1.75% left'))
  await expect(page.locator('.meters tr',{hasText:'98.25%'}).locator('.meterBar')).toHaveClass(/urgent/)
  expect(errors).toEqual([])
})

test('an exhausted allowance is bare and a missing reading is never shown as zero',async({page})=>{
  const {rack}=await usage(page)
  const codex=rack.locator('.shelf[data-thread=codex]')
  await expect(codex).toContainText('0% left')
  await expect(codex.locator('.spoolThread')).toHaveCount(0)
  await expect(rack).not.toContainText('GLM')
  const note=page.locator('.unreadNote')
  await expect(note).toContainText('No current reading')
  await expect(note).toContainText('GLM weekly')
  await expect(note).toContainText('Claude Duet weekly')
  await expect(page.locator('table.meters tbody tr')).toHaveCount(10)
})

test('without any reading the page keeps its table and draws no spools',async({page})=>{
  const empty={kind:'observed',limit:100,remaining:0,used:null,observed_at:null,observed_remaining_bps:null,
    reset_at:null,expires_at:null,valid_until:null,expired:false,error:'missing observation'} as unknown as Reading
  await usage(page,'light',{'claude-week':empty})
  await expect(page.locator('.rack')).toHaveCount(0)
  await expect(page.locator('table.meters')).toBeVisible()
})

for(const theme of ['light','dark'] as const)test('the '+theme+' rack fits narrow and wide windows',async({page})=>{
  const {rack}=await usage(page,theme)
  await expect(page.getByRole('img',{name:'Spool',exact:true})).toBeVisible()
  for(const width of [1440,1024,790]){
    await page.setViewportSize({width,height:930})
    await expect(rack).toBeVisible()
    expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true)
    const clipped=await rack.evaluate(el=>[...el.querySelectorAll('li')].some(x=>x.getBoundingClientRect().right>el.getBoundingClientRect().right+1))
    expect(clipped).toBe(false)
    if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,`rack-${theme}-${width}.png`),animations:'disabled'})
  }
})
