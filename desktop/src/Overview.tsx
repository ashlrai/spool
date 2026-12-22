import { Fragment, useCallback, useMemo, useState } from 'react'
import { ArrowRight, ArrowUpRight, BookOpen, Check, ChevronRight, ClipboardCheck, FileCode2, FileDiff, ListTodo, MessageSquareText, Plus, RefreshCw } from 'lucide-react'
import { absolute, count, currentJobs, elapsed, formatNum, jobName, jobWaits, meterName, needsYou, percent, pretty, readingNote, recent, sortedWindows, time, toReview, until, usedPercent, views, waitingJobs, waits, workerName } from './model'
import type { Job, Page, Snapshot } from './types'
import type { App } from './useSpool'
import { Bars } from './Bars'
import { inventory, tally } from './inventory'
import { Empty, MetricBar, SearchBox, Status, useMore, WorkerLabel, WorkerNames, ResourceName } from './ui'
import { FleetMap } from './Topology'
import { SpoolRack } from './Spools'
import { WorkingNow } from './Live'
import type { Panel } from './layout'

function More({app,page}:{app:App;page:Page}){
  return <button className="link" aria-label={'View all in '+views[page]} onClick={()=>app.navigate(page)}>View all <ArrowRight size={14}/></button>
}
function matches(query:string,...items:(string|null|undefined)[]){
  return items.join(' ').toLowerCase().includes(query.trim().toLowerCase())
}
function rangeCount(n:number,single:string){return n+' '+single+(n===1?'':'s')}
/** What came out while nobody looked. `left` is 0 for a person who took no break. */
function Summary({app,left}:{app:App;left:number}){
  const {jobs}=app.snapshot!.queue,since=left||app.now-86400
  const count=(status:string)=>formatNum(jobs.filter(j=>j.status===status&&j.updated_at>=since).length)
  if(!jobs.length)return null
  return <div className="summary">
    <p>{left?<><span>Since you left</span><b>{elapsed(left,app.now)}</b></>:<><span>In the last</span><b>24 hours</b></>}</p>
    <button onClick={()=>app.navigate('changes')}><span>Verified</span><b>{count('verified')}</b></button>
    <button onClick={()=>app.navigate('queue','failed')}><span>Failed</span><b>{count('failed')}</b></button>
  </div>
}

export function Home({app,left,panels,customize}:{app:App;left:number;panels:Panel[];customize:()=>void}){
  const s=app.snapshot!,{navigate}=app
  const agents=useMemo(()=>inventory(s,null).filter(r=>r.worker&&!r.disabled),[s])
  const pick=useCallback((query:string)=>navigate('agents',query),[navigate]),queue=useCallback(()=>navigate('queue'),[navigate])
  const {jobs,signIn}=needsYou(s)
  const needs:[string,()=>void][]=[],busy=s.queue.consumer_active||app.working
  if(jobs)needs.push([jobs+(jobs===1?' job needs':' jobs need')+' your review.',()=>navigate('queue',s.queue.jobs.some(j=>toReview(s,j))?'review':'')])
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
      {/* What an agent has right now stands above, under Working now. */}
      <JobList app={app} jobs={recent(currentJobs(s)).filter(j=>!busy||!j.calling).slice(0,5)}/></section>,
  }
  return <div className="view">
    <div className="intro">
      <div><h1>Fleet</h1><p>{agents.length?rangeCount(agents.length,'agent')+' on '+rangeCount(new Set(agents.map(r=>r.host)).size,'computer')+'. '+tally(agents)+'.':'No agent is turned on yet.'}</p></div>
      <Summary app={app} left={left}/>
    </div>
    {!app.session?.access.trusted&&<button className="noticeRow" onClick={()=>app.open({type:'access'})}>These are saved results. Review access to run agents or check usage.<ArrowRight size={15}/></button>}
    {needs.length>0&&<div className="needs">{needs.map(([text,go])=><button key={text} className="noticeRow warn" onClick={go}>{text}<ArrowRight size={15}/></button>)}</div>}
    {busy&&<WorkingNow app={app}/>}
    {panels.map(id=><Fragment key={id}>{sections[id]}</Fragment>)}
    {!panels.length&&<Empty title="Every Home panel is hidden" body="Choose which panels to show and in what order."><button className="btn" onClick={customize}>Customize</button></Empty>}
  </div>
}

function JobList({app,jobs,changes=false,of}:{app:App;jobs:Job[];changes?:boolean;of?:string}){
  const [shown,more]=useMore(50,50,of)
  if(!jobs.length)return <Empty icon={changes?FileDiff:ListTodo} title={app.query?'No matches':changes?'No changes here':'No jobs here'}
    body={app.query?'Try another job, agent or status.':changes?'A change appears once it passed its check.':'Say what to change and how to check it. An agent does the rest.'}>
    {!app.query&&<button className="btn" onClick={()=>app.open({type:'add'})}><Plus size={15}/>New job</button>}
  </Empty>
  return <><div className="tableWrap"><table className="jobs">
    <thead><tr><th>Job</th>{!changes&&<th>Status</th>}<th>Writer</th><th>Units</th><th>Updated</th><th/></tr></thead>
    <tbody>{jobs.slice(0,shown).map(j=><tr key={j.id} onClick={()=>{if(app.requireTrust())app.open({type:'job',id:j.id,diff:changes})}}>
      <td><button className="rowButton" title={j.id}>{jobName(j.id)}</button>
        {!!j.notes&&<span className="noteCount" title={j.notes+(j.notes===1?' note':' notes')+' to its agents'}><MessageSquareText size={12}/>{j.notes}</span>}<small>{jobWaits(app.snapshot!,j)}</small></td>
      {!changes&&<td><Status state={j.status}/></td>}
      <td>{j.calling?<WorkerNames ids={j.calling.workers}/>:<WorkerLabel id={j.writer}/>}</td><td className="number">{j.units}</td><td title={absolute(j.updated_at)}>{elapsed(j.updated_at,app.now)}</td>
      <td>{changes?<FileCode2 size={16}/>:<ChevronRight size={14}/>}</td>
    </tr>)}</tbody></table></div>
    {more(jobs.length)}</>
}

function Timeline({s,now}:{s:Snapshot;now:number}){
  const end=Math.floor(now/1800)
  const bins=useMemo(()=>{
    const bins=Array.from({length:48},(_,i)=>({at:(end-47+i)*1800,verified:0,failed:0}))
    for(const {status,updated_at} of s.queue.jobs){
      const bin=bins[Math.floor(updated_at/1800)-(end-47)]
      if(bin&&(status==='verified'||status==='failed'))bin[status]++
    }
    return bins
  },[s,end])
  const [verified,failed]=(['verified','failed'] as const).map(key=>bins.reduce((n,bin)=>n+bin[key],0))
  return <section className="timeline"><div className="sectionHead"><h2>Last 24 hours</h2>
    <span className="secondary">{verified+failed?count(verified,'job')+' verified, '+formatNum(failed)+' failed':'No job ended'}</span></div>
    <Bars name="Jobs that ended in each half hour" good bars={bins.map(({at,verified,failed},i)=>({at:time(at)+' to '+(i<47?time(at+1800):'now'),
      tick:i<47?time(at):'Now',value:verified,rest:failed,says:[verified+' verified',failed+' failed']}))}/>
  </section>
}

/** What the queue does now, in one sentence. */
function queueSays(s:Snapshot){
  const q=s.queue, at=q.counts.running??0, left=waitingJobs(s), wait=left===1?' waits':' wait'
  if(q.paused)return 'New work is paused. Jobs at work go on, and no other starts.'
  if(!q.consumer_active)return 'The queue is not running. '+(left?count(left,'job')+wait+' for it.':'No job waits.')
  if(q.stopping)return 'The queue stops once the agents at work are done.'
  if(!at)return 'The queue is running. '+(left?count(left,'job')+wait+' for an agent.':'It waits for a job.')
  return count(at,'job')+(at===1?' is':' are')+' at work. '+(left?formatNum(left)+wait+' for an agent.':'No other waits.')
}
export function Work({app,changes=false}:{app:App;changes?:boolean}){
  const s=app.snapshot!, q=s.queue
  const [filter,setFilter]=useState('All')
  const [earlier,setEarlier]=useState(false)
  const old=q.jobs.length-currentJobs(s).length
  // What needs a person is always here, also when it is of an earlier pool.
  const list=useMemo(()=>recent(s.queue.jobs.filter(j=>(earlier||j.pool_sha256===s.pool_sha256||toReview(s,j))&&(!changes||j.status==='verified'))),[s,earlier,changes])
  const parts:Record<string,Job[]>=useMemo(()=>{
    const All=list.filter(j=>matches(app.query,j.id,jobName(j.id),j.writer,...j.calling?.workers??[],j.action,j.status,j.reason,toReview(s,j)?'review':''))
    const is=(...states:string[])=>All.filter(j=>states.includes(j.status)&&!toReview(s,j))
    return {All,Active:is('running',...waits),Review:All.filter(j=>toReview(s,j)),Failed:is('failed','abandoned'),Verified:is('verified')}
  },[s,list,app.query])
  const plans=q.other_pool_pending-q.jobs.filter(j=>j.pool_sha256!==s.pool_sha256&&(j.status==='running'||toReview(s,j))).length
  return <div className="view">
    <div className="intro"><div><h1>{changes?'Changes':'Queue'}</h1>
      <p>{changes?'Each of these passed its check. Open one to read it and save it as a patch.':queueSays(s)}</p></div>
      {!changes&&<button className="btn" onClick={()=>app.control(q.paused?'resume':'pause')}>{q.paused?'Allow new work':'Pause new work'}</button>}
    </div>
    {!changes&&q.jobs.length>0&&<Timeline s={s} now={app.now}/>}
    {!changes&&q.unreadable>0&&<p className="errorBox">{count(q.unreadable,'job')} cannot be read. <code>spool queue status</code> says which.</p>}
    {!changes&&plans>0&&<p className="hint warn">{count(plans,'plan')} of an earlier pool will not start. <code>spool queue status</code> says which.</p>}
    <div className="filterRow">
      {!changes&&<div className="segmented">{Object.entries(parts).map(([id,jobs])=>
        <button key={id} aria-pressed={filter===id} onClick={()=>setFilter(id)}>{id}<span>{formatNum(jobs.length)}</span></button>)}</div>}
      {old>0&&<label className="inlineCheck" title="Also show jobs from before the pool changed"><input type="checkbox" checked={earlier} onChange={e=>setEarlier(e.target.checked)}/>Earlier jobs</label>}
      <SearchBox app={app} what={changes?'changes':'jobs'}/>
    </div>
    {!list.length&&old>0&&!earlier?<Empty icon={ListTodo} title="Nothing since the pool changed" body={count(old,'job')+' from before can still be read.'}>
        <button className="btn" onClick={()=>setEarlier(true)}>Show earlier jobs</button></Empty>:
      <JobList of={filter+app.query} app={app} jobs={parts[filter]} changes={changes}/>}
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
