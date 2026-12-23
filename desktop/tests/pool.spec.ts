import { type Page } from '@playwright/test'
import { mkdirSync } from 'node:fs'
import { join } from 'node:path'
import { expect, test } from './app'
import type { Account, Limit, Operation, Snapshot, Worker } from '../src/types'

// Synthetic accounts only. No engine, account or provider is contacted.
test.use({timezoneId:'America/Los_Angeles',locale:'en-US'})
// A Tuesday evening, so the week of Claude starts over on Friday at six.
const now=Date.parse('2026-12-15T19:00:00-08:00')/1000,hour=3600,day=24*hour
const limit=(id:string,name:string,percent_left:number,resets_at:number,more:Partial<Limit>={}):Limit=>
  ({id,name,state:'current',percent_left,resets_at:now+resets_at,read_at:now-40,...more})
const unread=(id:string,name:string):Limit=>({id,name,state:'unread',note:'It was never read.',help:'Spool reads it again with the next refresh.'})
const claude:Account={id:'claude',name:'Claude subscription',kind:'Subscription',maker:'Anthropic',mark:'claude-code',tool:'Claude Code',state:'ready',groups:['claude'],workers:['claude','claude-fable'],
  about:'Chat and Claude Code share this plan. Claude Duet draws from it too, once its own credit is used up.',
  free_reset:{use_by:now+9*day,read_at:now-40},limits:[
    limit('claude-short','5 hours',82,3.2*hour,{lasts_until_reset:true}),
    limit('claude-week','Weekly',54,2*day+23*hour,{lasts_until_reset:true,tightest:true}),
    limit('fable','Fable weekly',0,2*day+23*hour,{state:'used_up',only_for:['claude-fable']})]}
const codex:Account={id:'codex',name:'Codex subscription',kind:'Subscription',maker:'OpenAI',mark:'codex',tool:'Codex',state:'ready',groups:['codex'],workers:['codex'],
  limits:[limit('codex-primary','Weekly',31,4*day,{runs_out_at:now+day+4*hour,tightest:true})]}
const duet:Account={id:'claude-duet',name:'Claude Duet',kind:'Persistent agent',maker:'Anthropic',mark:'claude-duet',state:'old',groups:[],workers:[],
  about:'Its promotional credit is spent before the plan. When it or its 24-hour part is used up, Duet draws from the same Claude plan as chat and Claude Code. What is left at the weekly reset is lost. The offer ends on January 8, 2027.',
  limits:[limit('duet-day','24-hour credit',0,-hour,{state:'started_over',percent_left:undefined,read_at:now-21*hour,help:"Spool reads it on Claude's usage page in Google Chrome when it checks for offers."}),
    limit('duet-week','Weekly credit',74,2*day+23*hour,{state:'old',read_at:now-21*hour,tightest:true,help:"Spool reads it on Claude's usage page in Google Chrome when it checks for offers."})]}
const credit:Account={id:'anthropic',name:'Anthropic organization',kind:'API credit',maker:'Anthropic',mark:'anthropic',state:'ready',groups:['anthropic'],workers:['anthropic'],
  about:'It pays for calls with an API key and is not part of a subscription.',
  limits:[{id:'anthropic-grant',name:'Credit',state:'current',percent_left:62,ends_at:now+12*day+5*hour,read_at:now-40,tightest:true}]}
const here:Account={id:'local',name:'This computer',kind:'Local model',state:'ready',groups:['local'],workers:['local'],limits:[]}
const more:Account[]=[
  {id:'antigravity',name:'Antigravity',kind:'Subscription',maker:'Google',mark:'antigravity',tool:'Antigravity',state:'ready',groups:['google'],workers:['antigravity'],
    limits:[limit('google-short','5 hours',100,4*hour),limit('google-week','Weekly',1.8,4*day+hour,{runs_out_at:now+2*hour,tightest:true})]},
  {id:'grok',name:'Grok subscription',kind:'Subscription',maker:'xAI',mark:'grok',tool:'Grok Build',state:'ready',groups:['grok'],workers:['grok'],limits:[limit('grok-week','Weekly',99,5*day+20*hour,{lasts_until_reset:true,tightest:true})]},
  {id:'devin',name:'Devin',kind:'Subscription',maker:'Cognition',mark:'devin',tool:'Devin',state:'ready',groups:['devin'],workers:['devin'],limits:[limit('devin-max-week','Weekly',78,5*day+5*hour,{lasts_until_reset:true,tightest:true})]},
  {id:'glm',name:'GLM Lite',kind:'Subscription',maker:'Z.ai',mark:'zai',tool:'Claude Code',state:'unread',groups:['glm'],workers:['glm'],limits:[unread('glm-short','5 hours'),{...unread('glm-week','Weekly'),tightest:true}]},
]
const all=[claude,codex,...more,duet,credit,here]

const worker=(id:string,peer:string|null=null)=>({state:'eligible',peer,blocked:null,probe:true,model:null,channel:null,capabilities:[],context_bytes:4096,slot_limit:1,units:1,observation:null,
  provider:id.split('-')[0],group:id.split('-')[0],windows:[]}) as unknown as Worker
type Options={accounts?:Account[]|null;theme?:'light'|'dim'|'dark';layout?:object;workers?:Record<string,Partial<Worker>>;busy?:string}
async function open(page:Page,{accounts=all,theme='light',layout,workers={},busy}:Options={}){
  const token='a'.repeat(64),pool_sha256='b'.repeat(64),errors:string[]=[]
  const ids=[...new Set((accounts??[]).flatMap(a=>a.workers))]
  const snapshot={
    pool_sha256,as_of:now,all_in:true,live:false,status:'ok',message:'',next:'',pending_reservations:0,...(accounts&&{accounts}),
    model_sources:[],recovery_windows:[],collectors:{},disabled_workers:{},mix:{calls:{}},actions:{},eligible_actions:{},groups:{},windows:{},
    workers:Object.fromEntries(ids.map(id=>[id,{...worker(id),...workers[id]}])),
    queue:{counts:{running:busy?1:0},all_counts:{},units:0,consumer_active:!!busy,stopping:false,paused:false,other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,
      jobs:busy?[{id:'parser-42',run:'q-parser-42',priority:0,status:'running',action:null,writer:busy,handoffs:0,units:1,submitted_ns:0,updated_at:now,pending:false,binding:null,candidate_sha256:null,
        evidence_recorded:false,learned:false,reason:null,pool_sha256,calling:{workers:[busy],role:'writer',step:1,at:now}}]:[]},
  } as unknown as Snapshot
  page.on('pageerror',e=>errors.push(e.message))
  await page.clock.setFixedTime(now*1000)
  await page.exposeFunction('poolFixture',({request:r}:{request:Operation})=>
    r.op==='bootstrap'?{name:'Demo factory',file:'/test/pool.json',token,access:{trusted:true,allIn:true,autoRefresh:false,rolling:[]}}:
    r.op==='catalog'?{open:0,covered:0,challenges:[]}:r.op==='history'?{turns:[],unreadable:0}:r.op==='snapshot'?snapshot:null)
  await page.addInitScript(({theme,layout})=>{
    // What this page saved itself stays when it loads again.
    if(!sessionStorage.length){
      sessionStorage.setItem('started','1');localStorage.setItem('theme',theme)
      if(layout)localStorage.setItem('spool.layout',JSON.stringify(layout))
    }
    Object.defineProperty(navigator,'platform',{value:'MacIntel'})
    const shell=window as unknown as {poolFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(_:string,frame:unknown)=>shell.poolFixture(frame)}})
  },{theme,layout})
  await page.goto('/')
  const pool=page.getByRole('navigation',{name:'Factory'}).getByRole('region',{name:'Resource pool',exact:true})
  if(accounts)await expect(pool).toBeVisible()
  return {pool,errors,snapshot,account:(name:string)=>pool.getByRole('button',{name:new RegExp('^'+name+'(,|$)')}),tip:page.getByRole('tooltip')}
}
async function shot(page:Page,name:string){
  const root=process.env.SPOOL_TEST_SHOTS
  if(root){mkdirSync(root,{recursive:true});await page.screenshot({path:join(root,name+'.png'),animations:'disabled'})}
}

// LOOK
test.describe('look',()=>{
  test.use({deviceScaleFactor:2})
  const sizes=[[1280,860],[1920,1080]] as const
  for(const theme of ['light','dim','dark'] as const)test('look '+theme,async({page})=>{
    await page.setViewportSize({width:1280,height:1250})
    await open(page,{busy:'claude',theme,accounts:[...all.slice(0,1),{...codex,state:'signed_out'},...all.slice(2)],workers:{codex:{signed_out:true}}})
    await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS!,'rail-'+theme+'.png'),clip:{x:0,y:370,width:172,height:760}})
    await page.setViewportSize({width:1600,height:1250})
    await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS!,'wide-'+theme+'.png'),clip:{x:0,y:370,width:202,height:760}})
  })
  for(const theme of ['light','dim','dark'] as const)test('brief '+theme,async({page})=>{
    await page.setViewportSize({width:1280,height:860})
    await open(page,{busy:'claude',theme,layout:{version:2,pool:{brief:true}}})
    await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS!,'brief-'+theme+'.png'),clip:{x:0,y:370,width:172,height:390}})
  })
  for(const theme of ['light','dim','dark'] as const)test('mini '+theme,async({page})=>{
    await page.setViewportSize({width:1280,height:1000})
    const {account,tip}=await open(page,{busy:'claude',theme,layout:{version:2,rail:'mini'},accounts:[...all.slice(0,1),{...codex,state:'signed_out'},...all.slice(2)],workers:{codex:{signed_out:true}}})
    await account('Claude Duet').hover()
    await expect(tip).toBeVisible()
    await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS!,'mini-'+theme+'.png'),clip:{x:0,y:330,width:430,height:560}})
  })
})
