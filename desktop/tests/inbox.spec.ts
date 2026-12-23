import type { Page } from '@playwright/test'
import { mkdirSync } from 'node:fs'
import { join } from 'node:path'
import { expect, home } from './app'
import { createFleet, test, type nativeBridge } from './native'
import type { Entry, Inbox, Job, Snapshot } from '../src/types'

async function shot(page:Page,name:string){
  const root=process.env.SPOOL_TEST_SHOTS
  if(root){mkdirSync(root,{recursive:true});await page.screenshot({path:join(root,name+'.png'),animations:'disabled'})}
}
const now=Math.floor(Date.now()/1000),minute=60,hour=3600
const kinds:Inbox['always']=[['held','Try a job that broke off again, up to three times.'],['question','Tell agents to decide their questions themselves.'],['failed','Let failed jobs go.'],
  ['review','Let changes go that came back as you asked.'],['closed','Let closed pull requests go.'],['script','Keep the scripts that you changed.']].map(([kind,says])=>({kind,says,on:false}))
const held=(job:string,ago:number):Entry=>({id:'held-'+job,kind:'held',job,ask:'Try this job again?',why:'The check itself broke, so nobody knows whether its change is good.',waiting:1,since:now-ago,
  answers:[{id:'retry',label:'Try again',away:true},{id:'cancel',label:'Cancel it',away:true}]})
/** One of nearly each kind, in the order of the engine. */
const several:Entry[]=[
  {id:'signin-codex-local',kind:'signin',ask:'Sign in to Codex on this computer.',why:'Nobody is signed in there, so its agents cannot work.',provider:'codex',host:'local',waiting:4,since:now-2*hour,
    answers:[{id:'open',label:'Sign in',open:'signin',away:false},{id:'done',label:'I signed in',doing:'Checking…',done:'Codex works again on this computer.',away:true},{id:'off',label:'Do without it',away:true}]},
  held('parser-errors',5*hour),held('date-format',3*hour),held('retry-logic',hour),
  {id:'question-1',kind:'question',from:'claude',job:'export-csv',ask:'Should the export keep the old column names? I would keep them and add the new ones beside them.',why:'Its job waits for your answer.',waiting:1,since:now-12*minute,
    answers:[{id:'1',label:'Keep both',away:true},{id:'2',label:'Only the new ones',away:true},{id:'yourself',label:'You decide',away:true}],text:{label:'Say something else'}},
  {id:'failed-dark-colors',kind:'failed',job:'dark-colors',ask:'Let this failed job go?',why:'No attempt passed the check, or its budget is used up.',waiting:0,since:now-6*hour,
    answers:[{id:'go',label:'Let it go',away:true},{id:'open',label:'See what happened',open:'job',away:false}],text:{label:'Say what should change'}},
  {id:'closed-main-41',kind:'closed',ask:'Leave this pull request closed?',why:'Somebody closed it without a merge. What is in it goes out again with the next change that lands.',waiting:0,since:now-8*hour,
    answers:[{id:'go',label:'Leave it closed',away:true},{id:'open',label:'Open it',open:'https://example.test/pull/41',away:true}]},
  {id:'policy-1',kind:'policy',ask:'Approve the maintenance again?',why:'You approved it for an earlier version of the pool: look for new models, every 24 hours.',waiting:0,
    answers:[{id:'approve',label:'Approve it again',away:false},{id:'open',label:'Look at it',open:'updates',away:false},{id:'go',label:'Leave it off',away:true}]},
]
/** A factory at work in the middle of a day, with this in its inbox. */
function busy(said:Snapshot,entries:Entry[],more:Partial<Inbox>={}){
  const job=(id:string,status:string,writer:string,ago:number):Job=>({id,run:'q-'+id,pool_sha256:said.pool_sha256,status,writer,units:1,handoffs:0,priority:0,updated_at:now-ago,submitted_ns:0,
    calling:status==='running'?{workers:[writer],role:'writer',step:2,at:now-ago}:null}) as unknown as Job
  const asks=entries.filter(e=>e.kind==='held').map(e=>job(e.job!,'held','claude',now-e.since!))
  const out=entries.some(e=>e.kind==='signin')
  return {...said,inbox:{entries,done:[],always:kinds,...more},workers:{...said.workers,codex:{...said.workers.codex,signed_out:out}},
    queue:{...said.queue,consumer_active:true,counts:{running:2,held:asks.length,queued:4},jobs:[job('speed-up-search','running','claude',4*minute),job('rename-settings','running','local',minute),...asks,
      job('shorter-names','verified','claude',20*minute),job('dark-colors','failed','agy',6*hour),job('safe-uploads','verified','local',7*hour),job('faster-start','verified','agy',9*hour)]}} as Snapshot
}
/** The app on such a factory. What is in the inbox can change later. */
async function show(page:Page,native:ReturnType<typeof nativeBridge>,entries:Entry[],more?:Partial<Inbox>){
  createFleet(native.root)
  await native.trust(true)
  const list={entries,more}
  await native.load(page,async(request,said)=>request.op==='snapshot'?busy(said as Snapshot,list.entries,list.more):said)
  await expect(home(page)).toBeVisible()
  return list
}

test('pictures',async({page,native})=>{
  test.skip(!process.env.SPOOL_TEST_SHOTS)
  test.slow()
  const list=await show(page,native,several)
  const look=async(name:string,themes=['light','dark'])=>{
    for(const theme of themes){
      await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
      await shot(page,name+'-'+theme)
    }
    await page.evaluate(()=>{document.documentElement.dataset.theme='light'})
  }
  const only=async(entries:Entry[],more?:Partial<Inbox>)=>{
    Object.assign(list,{entries,more})
    await page.reload();await expect(home(page)).toBeVisible()
  }
  await look('full')
  for(const [name,id] of [['same','held-parser-errors'],['asked','question-1'],['failed','failed-dark-colors']]){
    await only(several.filter(e=>e.id===id||e.kind===several.find(x=>x.id===id)!.kind).concat(several.slice(5)))
    await look(name,['light'])
  }
  await only(several.slice(0,1))
  await look('one')
  await only([])
  await look('empty')
  await only([],{always:kinds.map((k,i)=>({...k,on:i<2})),done:[{id:'x',says:'Codex works again on this computer.',at:now-minute}]})
  await look('empty-by-itself',['light'])
  await only([{...several[0],doing:{says:'Checking…',since:now-20}}])
  await look('doing',['light'])
  await only([{...several[0],due:now+40*minute,failed:'it still does not work'},...several.slice(1)])
  await look('due',['light'])
  await only(several)
  for(const [wide,high] of [[1920,1000],[1280,800],[900,800],[620,900]]){
    await page.setViewportSize({width:wide,height:high})
    // Where there is no room for it, the leader lies over the page.
    if(wide<1140)await page.keyboard.press('Escape')
    await look('full-'+wide,['light'])
  }
  await page.setViewportSize({width:1440,height:930})
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Work',exact:true}).click()
  await look('beside')
})
