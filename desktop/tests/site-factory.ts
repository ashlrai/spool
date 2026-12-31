// One example for the website. Every surface reads the same jobs, limits and clock.
// Start with the test factory and leave the shared fixture and application untouched.
import type { Account, Activity, ActivityCall, ActivityRun, Job, Snapshot, Worker } from '../src/types'
import type { Locator, Page } from '@playwright/test'
import { calm, demo } from './demo'
import { home } from './app'

export const invoice='improve-main-invoice-totals-481'
export const patch=`diff --git a/src/totals.py b/src/totals.py
--- a/src/totals.py
+++ b/src/totals.py
@@ -4,2 +4,7 @@
 def total(items):
-    return sum(round(x, 2) for x in items)
+    """Round the invoice once.
+
+    >>> total([Decimal("0.005")] * 2)
+    Decimal('0.01')
+    """
+    return round(sum(items, Decimal(0)), 2)
`

export function exampleFactory(){
  const snapshot:Snapshot=structuredClone(calm.snapshot)
  const {as_of:now,workers,groups,windows,queue}=snapshot
  snapshot.inbox!.decided=[]
  snapshot.updates=0
  snapshot.leftovers=null
  snapshot.disabled_workers={}
  const accounts=snapshot.accounts=snapshot.accounts!.filter(a=>a.workers.length)
  const account=(id:string)=>accounts.find(a=>a.id===id)!
  function balance(id:string,pct:number,seconds?:number){
    const r=windows[id], limit=accounts.flatMap(a=>a.limits).find(l=>l.id===id)!
    r.remaining=r.observed_remaining_bps=pct*100
    r.used=10_000-r.remaining
    limit.percent_left=pct
    limit.state=pct?'current':'used_up'
    if(seconds)limit.resets_at=r.reset_at=now+seconds
  }
  balance('codex-primary',68)
  balance('google-short',42)
  balance('glm-week',0,9300)
  account('openai').state='ready'
  account('zai').state='used_up'
  account('google').may_use={how:'all',own:false,says:'Everything'}
  account('google').limits[0].runs_out_at=now+2800
  Object.assign(workers.codex,{state:'ready',blocked:null})
  Object.assign(workers.glm,{signed_out:false,state:'blocked',blocked:'quota exhausted in window glm-week'})
  workers.codex.uses={...workers.codex.uses!,model:'gpt-6.3-astra',effort:'xhigh',more:'extra high',title:'GPT-6.3-Astra extra high',words:'GPT-6.3-Astra extra high'}
  workers.agy.uses={...workers.agy.uses!,effort:'high',more:'high',title:'Gemini 4 Neon high',words:'Gemini 4 Neon high'}
  for(const [id,worker,name] of [['studio','qwen','Qwen'],['cedar','local','Gemma']]){
    workers[worker].account=account(id).name=name
    workers[worker].remote=true
  }
  // Spare workers that can draw on a shared plan. Home draws one ring per
  // account with an idle worker, even when a different worker is busy.
  function spare(id:string,peer:string,source:string,more:Partial<Worker>={}){
    const w=workers[source], key=id+'-'+peer
    workers[key]={...w,remote:true,peer,...more}
    account(w.group).workers.push(key)
  }
  spare('codex','studio','codex',{uses:{...workers.codex.uses!,name:'GPT-6.2-Astra',model:'gpt-6.2-astra',words:'GPT-6.2-Astra extra high',title:'GPT-6.2-Astra extra high'}})
  spare('grok','studio','grok',{uses:{...workers.grok.uses!,name:'Grok 4.6',model:'grok-4.6',words:'Grok 4.6',title:'Grok 4.6'}})
  workers.grok={...workers.grok,remote:true,peer:'cedar'}
  spare('agy','studio','agy')
  spare('devin','studio','devin',{target:null})
  workers['claude-cloud'].uses=workers.sonnet.uses
  // Credit with a known end, distinct from the recurring plans.
  const credit='anthropic-grant', ends=now+12*86400
  windows[credit]={...windows['codex-primary'],reset_at:null,expires_at:ends,used:3800,remaining:6200,observed_remaining_bps:6200}
  groups.anthropic={...groups.claude,windows:[credit],billing:'credit',expires_at:ends,active:0,used:38,limit:100}
  workers.anthropic={...workers.sonnet,kind:'api',billing:'credit',provider:'anthropic',group:'anthropic',account:'Anthropic organization',windows:[credit]}
  accounts.push({id:'anthropic',name:'Anthropic organization',kind:'Organization',maker:'Anthropic',mark:'anthropic',state:'ready',
    groups:['anthropic'],workers:['anthropic'],limits:[{id:credit,name:'Credit',state:'current',percent_left:62,ends_at:ends,read_at:now-40,tightest:true}]})
  // These reports stay separate from queue work, measurements and worker routes.
  const report=(id:string,name:string):Account=>({id,name,kind:'Persistent agent',mark:id,state:'no_limit',groups:[],workers:[],limits:[],
    teammate:{kind:id,state:'unseen',open:[],activity:{source:'owner_local',at:now-5,until:now+115}}})
  accounts.push(report('chatgpt-dot','OpenAI Dot'),report('claude-duet','Claude Duet'),report('instinct','Instinct'))
  snapshot.actions=Object.fromEntries(Object.keys(workers).map(writer=>[writer,{writer,readers:[]}]))
  const activity:Activity={as_of:now,since:now-3600,unreadable:0,truncated:false,hands_stopped:false,runs:[]}
  const jobs:Job[]=[]
  const original=queue.jobs.find(j=>j.status==='verified'&&j.candidate_sha256)!
  // A slot is one row. Fill the free intervals before each running call
  // with completed calls of varied duration and occasional failed checks.
  const lanes:[string,[string,number][]][]=[
    ['codex',[['export csv',940],['retry logic',410],['search',125],['batch jobs',703]]],
    ['opus',[['line items',766],['time zones',502],['undo edit',71],['coupons',314]]],
    ['agy',[['calendar',614],['shortcuts',292],['charts',79]]],
    ['grok',[['sync',455],['date parser',201]]],
    ['devin',[['export pdf',853],['tax rules',385],['login',94]]],
    ['qwen',[['receipts',527],['filter rows',181]]],
  ]
  const topics=['search','date parser','invoice PDF','import','backup','export','undo','shortcuts','calendar','receipts','orders','sessions']
  let prior=480, slot=0
  function add(worker:string,id:string,start:number,end:number|null,kind='verified'){
    const status=end===null?'running':kind, failed=status==='failed', stopped=status==='abandoned'
    const job:Job={...original,id,run:'q-'+id,status,action:worker,writer:worker,units:1,submitted_ns:(start-10)*1e9,updated_at:end??start,
      candidate_sha256:status==='verified'?original.candidate_sha256:null,evidence_recorded:end!==null,
      ...end===null?{calling:{workers:[worker],role:'writer',at:start,step:1}}:{uses:workers[worker].uses}}
    const seconds=(end??now)-start, billing=workers[worker].billing
    const call:ActivityCall={worker,role:'writer',step:1,start,end,elapsed_ms:end===null?null:seconds*1000,notes:0,
      outcome:end===null?'working':stopped?'stopped':'replied',billing,tokens:seconds*112,...end!==null&&{uses:workers[worker].uses?.words},...billing!=='local'&&{micro_usd:seconds*850}}
    const run:ActivityRun={run:job.run,job:id,status,units:job.units,calls:[call],marks:end&&!stopped?[{at:end+3,kind:failed?'failed':'passed',step:1}]:[]}
    activity.runs.push(run)
    jobs.push(job)
  }
  for(const g of Object.values(groups))g.active=0
  for(const [worker,work] of lanes){
    const group=groups[workers[worker].group]
    group.active=work.length
    group.slots=Math.max(group.slots,work.length+1)
    for(const [topic,ago] of work){
      add(worker,topic.replaceAll(' ','-'),now-ago,null)
      let end=now-ago-96-(slot*37)%240
      if(worker==='codex'&&ago===125){
        add(worker,invoice,now-594,now-181)
        end=now-735
      }
      for(let i=0;end>now-3420;i++){
        const start=Math.max(now-3595,end-158-(i*69+slot*117)%381)
        const area=topics[(slot+i*5)%topics.length].toLowerCase().replaceAll(' ','-')
        const state=(slot*3+i*2)%17===4?'failed':(slot+i*7)%13===2?'abandoned':'verified'
        add(worker,'improve-main-'+area+'-'+prior--,start,end,state)
        end=start-114-(slot*93+i*83)%264
      }
      slot++
    }
  }
  // Some intervals are reviews for a different writer that followed on.
  // Reuse that run, keeping the Live chart and the queue in agreement.
  for(const [i,run] of activity.runs.entries()){
    if(i%5!==1||run.status!=='verified'||run.job===invoice)continue
    const c=run.calls[0]
    const next=activity.runs.find(other=>other.status==='running'&&other.calls.length===1&&other.calls[0].worker!==c.worker&&other.calls[0].start>c.end!)
    if(!next)continue
    next.calls.push({...c,role:'reader'})
    const own=jobs.find(j=>j.run===next.run)!
    own.submitted_ns=Math.min(own.submitted_ns,(c.start-10)*1e9)
    jobs.splice(jobs.findIndex(j=>j.run===run.run),1)
    run.calls=[]
  }
  activity.runs=activity.runs.filter(r=>r.calls.length)
  const waiting=queue.jobs.filter(j=>j.status==='queued').slice(0,4)
  queue.jobs=[...jobs,...waiting]
  queue.away=[]
  queue.counts={}
  for(const j of queue.jobs)queue.counts[j.status]=(queue.counts[j.status]??0)+1
  queue.all_counts={...queue.counts}
  queue.last_verified_at=Math.max(...jobs.filter(j=>j.status==='verified').map(j=>j.updated_at))
  queue.units=jobs.reduce((total,j)=>total+j.units,0)
  return {snapshot,activity,patch:{patch},keys:{keys:[],accounts:[]},history:{unreadable:0,turns:[]},outside:{on:false,sessions:[]},improve:null}
}

// Wait until the production UI and its logos are present. No scripts change
// the page layout, the selected controls, or the content of a screenshot.
export async function openExample(page:Page,theme:'light'|'dark',data:ReturnType<typeof exampleFactory>){
  const errors:string[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  page.on('request',r=>{if(new URL(r.url()).origin!=='http://127.0.0.1:1421')errors.push(r.url())})
  await page.setViewportSize({width:1440,height:900})
  await page.addInitScript(theme=>localStorage.setItem('theme',theme),theme)
  await demo(page,data)
  await home(page).waitFor()
  await page.getByRole('button',{name:'Close leader'}).click()
  await page.mouse.move(1,1)
  return errors
}

// Use the actual Home background around the loop to leave its edges visible.
export async function loopFrame(part:Locator){
  const box=(await part.boundingBox())!,padding=8
  return {x:Math.floor(box.x)-padding,y:Math.floor(box.y)-padding,
    width:Math.ceil(box.x+box.width)-Math.floor(box.x)+2*padding,
    height:Math.ceil(box.y+box.height)-Math.floor(box.y)+2*padding}
}
