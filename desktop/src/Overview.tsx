import { Fragment, useCallback, useMemo, useState } from 'react'
import { ArrowRight, ArrowUpRight, BookOpen, Check, ChevronRight, CircleCheck, ClipboardCheck, FileCode2, FileDiff, ListTodo, MessageSquareText, Plus, RefreshCw } from 'lucide-react'
import { absolute, currentJobs, elapsed, formatNum, jobName, meterName, needsYou, percent, pretty, readingNote, recent, sortedWindows, until, usedPercent, workerName } from './model'
import type { Job, Page, Snapshot } from './types'
import type { App } from './useSpool'
import { inventory, tally } from './inventory'
import { Empty, MetricBar, SearchBox, Status, WorkerLabel, WorkerNames, ResourceName } from './ui'
import { FleetMap } from './Topology'
import { SpoolRack } from './Spools'
import { WorkingNow } from './Live'
import type { Panel } from './layout'

function More({app,page}:{app:App;page:Page}){
  return <button className="link" onClick={()=>app.navigate(page)}>View all <ArrowRight size={14}/></button>
}
function matches(query:string,...items:(string|null|undefined)[]){
  return items.join(' ').toLowerCase().includes(query.trim().toLowerCase())
}
function rangeCount(n:number,single:string){return n+' '+single+(n===1?'':'s')}
function Summary({app}:{app:App}){
  const s=app.snapshot!
  const jobs=currentJobs(s)
  const q=s.queue
  const values=[
    {title:'Verified',value:q.counts.verified??0,page:'changes' as const},
    {title:'Failed',value:q.counts.failed??0,page:'queue' as const},
    {title:'Handoffs',value:jobs.reduce((sum,j)=>sum+j.handoffs,0),page:'queue' as const},
    {title:'Units spent',value:q.units,page:'usage' as const},
  ]
  return <div className="summary">
    {values.map(v=><button key={v.title} onClick={()=>app.navigate(v.page)}><span>{v.title}</span><b>{formatNum(v.value)}</b></button>)}
  </div>
}

export function Home({app,panels,customize}:{app:App;panels:Panel[];customize:()=>void}){
  const s=app.snapshot!,{navigate}=app
  const agents=useMemo(()=>inventory(s,null).filter(r=>r.worker&&!r.disabled),[s])
  const pick=useCallback((query:string)=>navigate('agents',query),[navigate]),queue=useCallback(()=>navigate('queue'),[navigate])
  const {jobs,signIn}=needsYou(s)
  const needs:[string,()=>void][]=[]
  if(jobs)needs.push([jobs+(jobs===1?' job needs':' jobs need')+' review before work can continue.',queue])
  if(signIn.length===1)needs.push([workerName(signIn[0])+' needs you to sign in again.',()=>app.open({type:'agent',id:signIn[0]})])
  else if(signIn.length)needs.push([signIn.length+' agents need you to sign in again.',()=>pick('"needs sign-in"')])
  for(const {words} of Object.values(s.queue.storage??{}))needs.push([words,()=>navigate('compute')])
  const sections:Record<Panel,React.ReactNode>={
    map:<section aria-label="Fleet map"><div className="sectionHead"><h2>Fleet map</h2><More page="agents" app={app}/></div>
      {agents.length?<FleetMap s={s} onPick={pick} onQueue={queue}/>:<Empty title="No agent is turned on" body="Connect an account, or turn one on in Resources.">
        <button className="btn" onClick={()=>app.open({type:'factory'})}>Connect an account</button></Empty>}</section>,
    allowances:<section><div className="sectionHead"><h2>Resource pool</h2><More page="usage" app={app}/></div>
      <SpoolRack s={s} now={app.now} fallback={<Meters app={app} compact/>}/></section>,
    work:<section><div className="sectionHead"><h2>Recent work</h2><More page="queue" app={app}/></div>
      <JobList app={app} jobs={recent(currentJobs(s)).slice(0,5)}/></section>,
  }
  return <div className="view">
    <div className="intro">
      <div><h1>Fleet</h1><p>{agents.length?rangeCount(agents.length,'agent')+' on '+rangeCount(new Set(agents.map(r=>r.host)).size,'computer')+'. '+tally(agents)+'.':'No agent is turned on yet.'}</p></div>
      <Summary app={app}/>
    </div>
    {!app.session?.access.trusted&&<button className="noticeRow" onClick={()=>app.open({type:'access'})}>Viewing cached receipts. Review this pool to run workers or check usage.<ArrowRight size={15}/></button>}
    {needs.map(([text,go])=><button key={text} className="noticeRow warn" onClick={go}>{text}<ArrowRight size={15}/></button>)}
    {(s.queue.consumer_active||app.working)&&<WorkingNow app={app}/>}
    {panels.map(id=><Fragment key={id}>{sections[id]}</Fragment>)}
    {!panels.length&&<Empty title="Every Home panel is hidden" body="Choose which panels to show and in what order."><button className="btn" onClick={customize}>Customize</button></Empty>}
  </div>
}

function JobList({app,jobs,changes=false}:{app:App;jobs:Job[];changes?:boolean}){
  const [limit,setLimit]=useState(50)
  if(!jobs.length)return <Empty icon={changes?FileDiff:ListTodo} title={app.query?'No matches':changes?'No verified changes here':'No jobs here'}
    body={app.query?'Try another job ID, writer or status.':changes?'A patch appears after an independent check passes.':'Submit a mission or try a community challenge.'}>
    {!app.query&&<button className="btn" onClick={()=>app.open({type:'add'})}><Plus size={15}/>New job</button>}
  </Empty>
  return <><div className="tableWrap"><table className="jobs">
    <thead><tr><th>Job</th><th>{changes?'Evidence':'Status'}</th><th>Writer</th><th>Units</th><th>Updated</th><th/></tr></thead>
    <tbody>{jobs.slice(0,limit).map(j=><tr key={j.id} onClick={()=>{if(app.requireTrust())app.open({type:'job',id:j.id,diff:changes})}}>
      <td><button className="rowButton" title={j.id}>{jobName(j.id)}</button>
        {!!j.notes&&<span className="noteCount" title={j.notes+(j.notes===1?' note':' notes')+' to its agents'}><MessageSquareText size={12}/>{j.notes}</span>}</td>
      <td>{changes?<span className="inlineName good"><CircleCheck size={15}/>{j.evidence_recorded?'Recorded':'Verified'}</span>:<Status state={j.status}/>}</td>
      <td>{j.calling?<WorkerNames ids={j.calling.workers}/>:<WorkerLabel id={j.writer}/>}</td><td className="number">{j.units}</td><td title={absolute(j.updated_at)}>{elapsed(j.updated_at,app.now)}</td>
      <td>{changes?<FileCode2 size={16}/>:<ChevronRight size={14}/>}</td>
    </tr>)}</tbody></table></div>
    {jobs.length>limit&&<button className="btn" onClick={()=>setLimit(limit+50)}>Show {Math.min(jobs.length-limit,50)} more</button>}</>
}

function Timeline({s,now}:{s:Snapshot;now:number}){
  const jobs=currentJobs(s)
  const end=Math.floor(now/1800)
  const bins=Array.from({length:48},(_,i)=>({at:(end-47+i)*1800,verified:0,failed:0,units:0}))
  for(const job of jobs){
    const item=bins[Math.floor(job.updated_at/1800)-(end-47)]
    if(!item)continue
    if(job.status==='verified')item.verified++
    if(job.status==='failed')item.failed++
    item.units+=job.units
  }
  const max=Math.max(1,...bins.map(b=>b.verified+b.failed))
  const n=bins.reduce((total,x)=>total+x.verified,0)
  const f=bins.reduce((total,x)=>total+x.failed,0)
  return <div className="timeline"><div className="sectionHead"><h2>Queue activity</h2>
    <span className="secondary">24 hours</span><span className="push"/><span className="good">{n} verified</span><span className="bad">{f} failed</span></div>
    <div className="bins" aria-label={'Last 24 hours, '+n+' verified and '+f+' failed'}>{bins.map(x=>
      <div key={x.at} title={absolute(x.at)+' · '+x.verified+' verified · '+x.failed+' failed · '+x.units+' units'}>
        <i style={{height:x.failed/max*100+'%'}}/><i style={{height:x.verified/max*100+'%'}}/></div>)}</div>
    <div className="between secondary"><span>24h ago</span><span>12h ago</span><span>Now</span></div>
  </div>
}

export function Work({app,changes=false}:{app:App;changes?:boolean}){
  const s=app.snapshot!
  const [filter,setFilter]=useState('all')
  const [previous,setPrevious]=useState(false)
  const q=s.queue
  const list=recent(previous?q.jobs:currentJobs(s)).filter(j=>!changes||j.status==='verified')
  const match=(j:Job,f:string)=>f==='all'||(f==='active'?['running','queued','paused','blocked'].includes(j.status):
    f==='review'?['failed','interrupted','held','uncertain','abandoned'].includes(j.status):j.status===f)
  const filtered=list.filter(j=>match(j,filter)&&matches(app.query,j.id,jobName(j.id),j.writer,...j.calling?.workers??[],j.action,j.status,j.reason))
  return <div className="view">
    <div className="intro"><div><h1>{changes?'Changes':'Queue'}</h1>
      <p>{changes?'Inspect and save patches against their original inputs.':rangeCount(list.length,'job')+' and '+rangeCount(q.units,'unit')+' on this pool revision'}</p></div>
      {!changes&&<button className="btn" onClick={()=>app.control(q.paused?'resume':'pause')}>{q.paused?'Reopen admissions':'Pause admissions'}</button>}
    </div>
    {!changes&&<Timeline s={s} now={app.now}/>}
    {q.unreadable>0&&<div className="errorBox">{q.unreadable} unreadable job receipts. Inspect them with spool queue status.</div>}
    {q.other_pool_pending>0&&!previous&&<button className="noticeRow" onClick={()=>setPrevious(true)}>{q.other_pool_pending} pending on another revision. Show all revisions <ArrowRight size={15}/></button>}
    <div className="filterRow">
      {!changes&&<div className="segmented">{[['all','All'],['active','Active'],['review','Review'],['verified','Verified']].map(([id,label])=>
        <button key={id} aria-pressed={filter===id} onClick={()=>setFilter(id)}>{label}<span>{list.filter(j=>match(j,id)).length}</span></button>)}</div>}
      <SearchBox app={app} what={changes?'changes':'jobs'}/>
    </div>
    <div className="between"><span className="secondary">{rangeCount(filtered.length,changes?'patch':'job').replace('patchs','patches')}</span>
      <label className="inlineCheck"><input type="checkbox" checked={previous} onChange={e=>setPrevious(e.target.checked)}/>Include previous revisions</label></div>
    <JobList key={filter+app.query} app={app} jobs={filtered} changes={changes}/>
  </div>
}

function Meters({app,compact=false}:{app:App;compact?:boolean}){
  const s=app.snapshot!
  const rows=sortedWindows(s,app.now)
  if(!rows.length){
    const groups=Object.entries(s.groups).filter(([id])=>Object.values(s.workers).some(w=>w.group===id))
    if(!groups.length)return <Empty title="No usage sources yet" body="Select a tracked provider or local model in a new factory."/ >
    return <div className="tableWrap"><table>
      <thead><tr><th>Group</th><th>Billing</th><th>Active slots</th><th>Used units</th><th>Local limit</th></tr></thead>
      <tbody>{groups.map(([id,g])=><tr key={id}><td><ResourceName id={id}><b>{id}</b></ResourceName></td><td>{pretty(g.billing)}</td><td>{g.active} / {g.slots}</td><td>{formatNum(g.used)}</td><td>{formatNum(g.limit)}</td></tr>)}</tbody>
    </table></div>
  }
  const short=rows.filter(([id,r])=>r.observed_at!==null||Object.values(s.workers).some(w=>w.windows.includes(id)))
  const shown=compact?(short.length?short:rows).slice(0,6):rows
  return <div className="tableWrap"><table className="meters"><thead>
    <tr><th>Allowance</th><th>Used</th>{!compact&&<th>Units left</th>}<th>Resets in</th><th>Reading</th></tr>
    </thead><tbody>{shown.map(([id,r])=>{
      const used=usedPercent(r,app.now)
      const end=r.reset_at??r.expires_at
      return <tr key={id}>
        <td title={id}><ResourceName id={id}><b>{meterName(id)}</b></ResourceName></td>
        <td><div className="barCell"><MetricBar value={used} spent/><b className="number">{percent(used)}</b></div></td>
        {!compact&&<td className="number">{used==null?'—':formatNum(r.remaining)}</td>}
        <td title={absolute(end)}>{until(end,app.now)}</td>
        <td className={r.error||used==null?'dim':r.remaining===0?'warn':'secondary'} title={r.error||absolute(r.observed_at)}>{readingNote(r,app.now)}</td>
      </tr>
    })}</tbody></table></div>
}

export function Usage({app,children,show=true,showRefresh=true}:{app:App;children?:React.ReactNode;show?:boolean;showRefresh?:boolean}){
  const s=app.snapshot!
  const mix=Object.entries(s.mix.calls)
  const workers=Object.entries(s.workers)
  return <div className="view">
    <div className="intro"><div><h1>Usage</h1>
      <p>{app.refreshAt?'Last live check '+elapsed(app.refreshAt,app.now):'Local snapshot · '+elapsed(s.as_of,app.now)}</p></div>
      {showRefresh&&<button className="btn" disabled={app.refreshing} onClick={()=>app.pull(true)}><RefreshCw size={15} className={app.refreshing?'spin':''}/>{app.refreshing?'Checking…':'Check usage'}</button>}</div>
    {children}
    {show&&<>
    <section><div className="sectionHead"><h2>Allowances</h2><button className="link" onClick={()=>app.open({type:'access'})}>Meter settings <ArrowRight size={14}/></button></div>
      <SpoolRack s={s} now={app.now}/><Meters app={app}/><p className="caption">Provider percentages measure usage. Units are local spending limits, including reservations. A dash means there’s no current reading.</p></section>
    <section><div className="sectionHead"><h2>Next hour</h2><span className="secondary">Shared limits counted once</span></div>
      {mix.length?<div className="mixList">{mix.map(([id,n])=><div key={id}>
        <WorkerLabel id={id}/><MetricBar value={n*100/Math.max(...mix.map(x=>x[1]))}/><b>{rangeCount(n,'call')}</b>
      </div>)}</div>:<Empty title="No hourly target" body="Spool needs an eligible worker with a fresh, expiring allowance to estimate a target."/>}
      <p className="caption">Targets pace the available units toward reset. A provider can consume a different amount with each call.</p></section>
    <section><div className="sectionHead"><h2>Worker limits</h2><span className="secondary">Slots and funding can overlap</span></div>
      <div className="tableWrap"><table><thead><tr><th>Worker</th><th>Group</th><th>Funded calls</th><th>Free group slots</th><th>Spend by</th></tr></thead>
      <tbody>{workers.map(([id,w])=><tr key={id} onClick={()=>app.open({type:'agent',id})}><td><button className="rowButton"><WorkerLabel id={id}/></button></td>
        <td><ResourceName id={w.group}/></td><td>{formatNum(w.funding.funded)}</td><td>{w.funding.free_slots} / {w.slot_limit}</td>
        <td>{until(w.funding.spend_by,app.now)}</td></tr>)}</tbody></table></div></section>
    </>}
  </div>
}

export function Community({app}:{app:App}){
  const [all,setAll]=useState(false)
  const catalog=app.catalog
  const challenges=catalog?.challenges.filter(c=>(all||c.status==='open')&&matches(app.query,c.title,c.description,c.id))??[]
  return <div className="view">
    <div className="intro"><div><h1>Contribute</h1><p>Help test how Spool shares scarce compute.</p></div>
      <button className="btn" onClick={()=>app.perform(async()=>{
        const item=await app.call<import('./types').Case|null>({op:'checkCase'})
        if(item)app.open({type:'case',item})
      })}><ClipboardCheck size={15}/>Check a case</button></div>
    <div className="communityIntro"><BookOpen size={20}/><div><h3>One public challenge, four numbers</h3>
      <p>Use your own team or copy a prompt for another assistant. Spool checks the result locally. Share only the numerical case and its replay evidence.</p></div></div>
    <div className="filterRow"><div className="segmented">
      <button aria-pressed={!all} onClick={()=>setAll(false)}>Open <span>{catalog?.open}</span></button>
      <button aria-pressed={all} onClick={()=>setAll(true)}>All <span>{catalog?.challenges.length}</span></button>
    </div><SearchBox app={app} what="challenges"/></div>
    <div className="challengeList">{challenges.map(c=><button key={c.id} onClick={()=>app.open({type:'challenge',challenge:c})}>
      <div className="between"><b>{c.title}</b>{c.status==='covered'?<span className="inlineName good"><Check size={14}/>Covered</span>:<ArrowUpRight size={16}/>}</div>
      <p>{c.description}</p><code>{c.id}</code>
    </button>)}</div>
    {!challenges.length&&<Empty icon={FileDiff} title="No open cases here" body="Review covered examples or try a different search."/>}
  </div>
}
