import { Fragment, useCallback, useMemo, useState } from 'react'
import { ArrowUpRight, BookOpen, Check, ClipboardCheck, FileDiff, Gauge, Hourglass, ListTodo, MessageSquareText, Plus, RefreshCw } from 'lucide-react'
import { absolute, clock, count, currentJobs, duration, elapsed, ended, failing, formatNum, headline, jobName, jobSays, needsYou, ownName, recent, running, toReview, views, waiting, waitingJobs, waits, workerName, type Wait } from './model'
import { allWork, countAtWork } from './model'
import type { Account, Job, Page, Snapshot } from './types'
import { roughly } from './accounts'
import type { App } from './useSpool'
import { Bars } from './Bars'
import { atWork, inventory, ownLimit, tally, type Row } from './inventory'
import { Empty, JobName, MetricBar, SearchBox, Status, useMore, WorkerLabel, WorkerMark, WorkerNames } from './ui'
import { FleetMap } from './Topology'
import { Loop } from './Loop'
import { SpoolRack } from './Spools'
import { doing, WorkingNow } from './Live'
import type { Panel } from './layout'

function More({app,page}:{app:App;page:Page}){
  return <button className="link" aria-label={'View all in '+views[page]} onClick={()=>app.navigate(page)}>View all</button>
}
function matches(query:string,...items:(string|null|undefined)[]){
  return items.join(' ').toLowerCase().includes(query.trim().toLowerCase())
}
function rangeCount(n:number,single:string){return n+' '+single+(n===1?'':'s')}
/** What came out while nobody looked. `left` is 0 for a person who took no break. */
function Summary({app,left}:{app:App;left:number}){
  const jobs=allWork(app.snapshot!),since=left||app.now-86400
  const count=(status:string)=>formatNum(jobs.filter(j=>j.status===status&&j.updated_at>=since).length)
  if(!jobs.length)return null
  return <div className="summary">
    <p>{left?<><span>Since you left</span><b>{elapsed(left,app.now)}</b></>:<><span>In the last</span><b>24 hours</b></>}</p>
    <div><button onClick={()=>app.navigate('changes')}><span>Verified</span><b>{count('verified')}</b></button>
      <button onClick={()=>app.navigate('queue','failed')}><span>Failed</span><b>{count('failed')}</b></button></div>
  </div>
}

/** How the agents are. One that has several jobs is at work more than once, so both are said. */
function working(agents:Row[],jobs:number){
  return jobs>agents.filter(a=>a.mode==='working').length?tally(agents).replace('working','working on '+count(jobs,'job')):tally(agents)
}
/** What came of the work, the latest first. What waits or runs stands under Work. */
function Results({app}:{app:App}){
  const s=app.snapshot!,rows=useMemo(()=>recent(allWork(s).filter(j=>ended.includes(j.status))).slice(0,6),[s])
  if(!rows.length)return <Empty icon={ListTodo} title="No results yet" body="What an agent did, and whether it passed its check, stands here once it is done.">
    <button className="btn" onClick={()=>app.open({type:'add'})}><Plus size={15}/>New job</button></Empty>
  return <div className="tableWrap"><table className="results" aria-label="Recent work"><tbody>{rows.map(j=><tr key={j.id} onClick={()=>{if(app.requireTrust())app.open({type:'job',id:j.id})}}>
    <td><button className="rowButton" title={j.id}><JobName id={j.id}/></button></td><td><Status state={j.status}/></td><td><WorkerLabel id={j.writer}/></td>
    <td title={absolute(j.updated_at)}>{elapsed(j.updated_at,app.now)}</td></tr>)}</tbody></table></div>
}

/** One line for all jobs that wait for the same. */
function WaitLine({wait:{says,worker,first,jobs:{length:n}}}:{wait:Wait}){
  return <p className="markLine">{worker?<WorkerMark id={worker} size={19}/>:<Hourglass size={16}/>}<span><b>{formatNum(n)+(n===1?' waits ':' wait ')+says}</b>
    {first&&', and '+(n===1?'':'the first ')+'should be done in about '+first.text}</span></p>
}

export function Home({app,left,panels,customize}:{app:App;left:number;panels:Panel[];customize:()=>void}){
  const s=app.snapshot!,{navigate}=app
  const agents=useMemo(()=>inventory(s,null).filter(r=>r.worker&&!r.disabled),[s]),all=useMemo(()=>atWork(s,agents),[s,agents])
  const later=useMemo(()=>waiting(s,s.queue.jobs),[s])
  const pick=useCallback((query:string)=>navigate('agents',query),[navigate]),queue=useCallback(()=>navigate('queue'),[navigate])
  const {jobs,signIn}=needsYou(s),title=headline(agents.length,jobs+signIn.length,all.length)
  const needs:[string,()=>void][]=[],busy=running(s)||app.working||all.some(w=>w.job.away)
  const here=agents.filter(r=>s.workers[r.worker!].target?.kind!=='hosted_session'),out=agents.length-here.length
  const where=[here.length&&rangeCount(here.length,'agent')+' on '+rangeCount(new Set(here.map(r=>r.host)).size,'computer'),out&&rangeCount(out,'agent')+' in the cloud']
  if(jobs)needs.push([jobs+(jobs===1?' job needs':' jobs need')+' your review.',()=>navigate('queue',s.queue.jobs.some(j=>toReview(s,j))?'review':'')])
  // Several agents of one account need only one sign-in.
  const accounts=new Set(signIn.map(id=>s.workers[id].account??workerName(id)))
  if(accounts.size===1)needs.push([[...accounts][0]+' needs you to sign in again.',()=>app.open({type:'agent',id:signIn[0]})])
  else if(signIn.length)needs.push([signIn.length+' agents need you to sign in again.',()=>pick('"needs sign-in"')])
  for(const {words} of Object.values(s.queue.storage??{}))needs.push([words,()=>navigate('compute')])
  const sections:Record<Panel,React.ReactNode>={
    map:agents.length>0&&<section aria-label="Fleet map"><div className="sectionHead"><h2>Fleet map</h2><More page="agents" app={app}/></div>
      <FleetMap s={s} onPick={pick} onQueue={queue}/></section>,
    allowances:<section><div className="sectionHead"><h2>Resource pool</h2><More page="usage" app={app}/></div>
      <SpoolRack s={s} now={app.now}/></section>,
    work:<section><div className="sectionHead"><h2>Recent work</h2><More page="queue" app={app}/></div><Results app={app}/></section>,
  }
  return <div className="view">
    <div className="intro hero">
      {/* What is counted there stands first among the needs. */}
      <div><h1>{agents.length&&jobs+signIn.length?<button onClick={needs[0][1]}>{title}</button>:title}</h1>
        {agents.length?<p>{where.filter(Boolean).join(' and ')}. <span>{working(agents,all.length)}.</span></p>:
          <><p>Connect an account, or turn one on in Resources.</p>
            <button className="btn primary" onClick={()=>app.open({type:'factory'})}>Connect an account</button></>}
        <Summary app={app} left={left}/></div>
      <Loop app={app} agents={agents} all={all}/>
    </div>
    {!app.session?.access.trusted&&!app.session?.changed&&<button className="noticeRow" onClick={()=>app.open({type:'access'})}>You can only look at this factory until you trust its pool file. Review access to run agents or check usage.</button>}
    {needs.length>0&&<div className="needs">{needs.map(([text,go])=><button key={text} className="noticeRow warn" onClick={go}>{text}</button>)}</div>}
    {busy&&<WorkingNow app={app} all={all}/>}
    {later.length>0&&<section aria-label="Waiting"><div className="sectionHead"><h2>Waiting</h2><More page="queue" app={app}/></div>
      {later.map(wait=><WaitLine key={wait.says} wait={wait}/>)}</section>}
    {panels.map(id=><Fragment key={id}>{sections[id]}</Fragment>)}
    {!panels.length&&<Empty title="Every Home panel is hidden" body="Choose which panels to show and in what order."><button className="btn" onClick={customize}>Customize</button></Empty>}
  </div>
}

const since=(j:Job)=>j.calling?.at??j.updated_at
/** A line for each job. One at work says who is on it, one that waits how long it has, and one that is over how it went. */
function Jobs({app,jobs,name,changes=false}:{app:App;jobs:Job[];name:string;changes?:boolean}){
  const s=app.snapshot!
  return <div className="tableWrap"><table className="jobs" aria-label={name}><tbody>{jobs.map(j=>{
    const works=j.status==='running',later=waits.includes(j.status),says=jobSays(s,j)
    const at=works?since(j):later&&j.submitted_ns?j.submitted_ns/1e9:j.updated_at
    return <tr key={j.id} title={later?says:undefined} onClick={()=>{if(app.requireTrust())app.open({type:'job',id:j.id,diff:changes})}}>
      <td><button className="rowButton" title={j.id}><JobName id={j.id}/></button>
        {!!j.notes&&<span className="noteCount" title={j.notes+(j.notes===1?' note':' notes')+' to its agents'}><MessageSquareText size={12}/>{j.notes}</span>}
        {toReview(s,j)&&<small title={says}>{says}</small>}</td>
      <td>{works?doing(j.calling):!later&&!changes&&<Status state={j.status}/>}</td>
      <td>{j.calling?<WorkerNames ids={j.calling.workers}/>:j.writer&&<WorkerLabel id={j.writer}/>}</td>
      <td>{!works&&!later&&count(j.units,'unit')}</td>
      <td title={absolute(at)}>{works?duration(app.now-at):elapsed(at,app.now)}</td>
    </tr>})}</tbody></table></div>
}
/** The first of them, and more on request. */
function Some({few=50,of,jobs,...rest}:Parameters<typeof Jobs>[0]&{few?:number;of:string}){
  const [shown,more]=useMore(few,50,of)
  return <><Jobs jobs={jobs.slice(0,shown)} {...rest}/>{more(jobs.length)}</>
}

function Timeline({s,now}:{s:Snapshot;now:number}){
  const end=Math.floor(now/1800),say=clock()
  const bins=useMemo(()=>{
    const bins=Array.from({length:48},(_,i)=>({at:(end-47+i)*1800,verified:0,failed:0}))
    for(const {status,updated_at} of allWork(s)){
      const bin=bins[Math.floor(updated_at/1800)-(end-47)]
      if(bin&&(status==='verified'||status==='failed'))bin[status]++
    }
    return bins
  },[s,end])
  const [verified,failed]=(['verified','failed'] as const).map(key=>bins.reduce((n,bin)=>n+bin[key],0))
  return <section className="timeline"><div className="sectionHead"><h2>Last 24 hours</h2>
    <span className="secondary">{verified+failed?count(verified,'job')+' verified, '+formatNum(failed)+' failed':'No job ended'}</span></div>
    <Bars name="Jobs that ended in each half hour" good bars={bins.map(({at,verified,failed},i)=>({at:say(at)+' to '+(i<47?say(at+1800):'now'),
      tick:i<47?say(at):'Now',value:verified,rest:failed,says:[verified+' verified',failed+' failed']}))}/>
  </section>
}

/** What the queue does now, and what is to know about it. */
function queueSays(s:Snapshot):[string,string?]{
  const q=s.queue, at=countAtWork(s), left=waitingJobs(s), wait=left===1?' waits':' wait'
  if(q.paused)return ['New work is paused','Jobs at work go on, and no other starts.']
  if(failing(s))return ['The queue failed','Spool keeps trying until you stop it: '+failing(s)]
  if(!running(s))return ['The queue is not running',left?count(left,'job')+wait+' for it.':'No job waits.']
  if(!at&&!left)return ['Nothing to do',q.kept?'The queue waits for a job, and runs until you stop it.':'The queue waits for a job.']
  return [(at?formatNum(at):'Nothing')+' at work'+(left?', '+formatNum(left)+wait:''),q.stopping?'The queue stops once the agents at work are done.':q.kept?'The queue runs until you stop it.':undefined]
}
export function Work({app,changes=false}:{app:App;changes?:boolean}){
  const s=app.snapshot!, q=s.queue
  const [filter,setFilter]=useState('All')
  const [earlier,setEarlier]=useState(false)
  const old=q.jobs.length-currentJobs(s).length
  // What needs a person is always here, also when it is of an earlier pool.
  const list=useMemo(()=>recent(allWork(s).filter(j=>(earlier||j.away||j.pool_sha256===s.pool_sha256||toReview(s,j))&&(!changes||j.status==='verified'))),[s,earlier,changes])
  const parts:Record<string,Job[]>=useMemo(()=>{
    const All=list.filter(j=>matches(app.query,j.id,jobName(j.id),j.writer,...j.calling?.workers??[],j.action,j.status,j.reason,toReview(s,j)?'review':''))
    const is=(...states:string[])=>All.filter(j=>states.includes(j.status)&&!toReview(s,j))
    return {All,Active:is('running',...waits),Review:All.filter(j=>toReview(s,j)),Failed:is('failed','abandoned'),Verified:is('verified')}
  },[s,list,app.query])
  const jobs=parts[filter],of=filter+app.query,every=filter==='All'&&!app.query
  const [review,now,later,over]=useMemo(()=>{
    const go=jobs.filter(j=>!toReview(s,j)),now=go.filter(j=>j.status==='running')
    return [jobs.filter(j=>toReview(s,j)),now.sort((a,b)=>since(a)-since(b)),waiting(s,go),go.filter(j=>j.status!=='running'&&!waits.includes(j.status))]
  },[s,jobs])
  const plans=q.other_pool_pending-q.jobs.filter(j=>j.pool_sha256!==s.pool_sha256&&(j.status==='running'||toReview(s,j))).length
  const [says,more]=changes?[count(list.length,'change')+' passed','Each passed its check. Open one to read it and save it as a patch.']:queueSays(s)
  const part=(title:string,n:number,body:React.ReactNode)=>n>0&&<section><div className="sectionHead"><h2>{title}</h2><span className="secondary">{formatNum(n)}</span><span className="push"/></div>{body}</section>
  return <div className="view">
    <div className="intro"><div><h1>{changes?'Changes':'Queue'}</h1><p className="lead">{says}</p>{more&&<p>{more}</p>}</div>
      {!changes&&<button className="btn" onClick={()=>app.control(q.paused?'resume':'pause')}>{q.paused?'Allow new work':'Pause new work'}</button>}
    </div>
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
      !jobs.length?<Empty icon={changes?FileDiff:ListTodo} title={app.query?'No matches':changes?'No changes here':'No jobs here'}
        body={app.query?'Try another job, agent or status.':changes?'A change appears once it passed its check.':'Say what to change and how to check it. An agent does the rest.'}>
        {!app.query&&<button className="btn" onClick={()=>app.open({type:'add'})}><Plus size={15}/>New job</button>}</Empty>:
      changes?<section><Some app={app} name="Changes" jobs={jobs} of={of} changes/></section>:<>
        {part('Needs your review',review.length,<Some app={app} name="Needs your review" jobs={review} of={of}/>)}
        {part('Working now',now.length,<Some app={app} name="Working now" jobs={now} of={of}/>)}
        {part('Waiting',later.reduce((n,w)=>n+w.jobs.length,0),later.map(wait=><div className="waits" key={wait.says}><WaitLine wait={wait}/>
          <Some app={app} name={'Waiting '+wait.says} jobs={wait.jobs} few={wait.jobs.length>8?5:8} of={of}/></div>))}
        {every&&<Timeline s={s} now={app.now}/>}
        {part('Done',over.length,<Some app={app} name="Done" jobs={over} of={of}/>)}</>}
  </div>
}

/** Which allowance is gone first, and what else is to know. */
function lasts(s:Snapshot,now:number):[string,string?]|undefined{
  const all=(s.accounts??[]).filter(a=>a.limits.some(l=>l.state==='current'||l.state==='used_up'))
  const soon=all.flatMap(a=>a.limits.flatMap(l=>l.runs_out_at?{name:a.name,at:l.runs_out_at}:[])).sort((a,b)=>a.at-b.at)
  const gone=all.filter(a=>a.limits.some(l=>l.state==='used_up')),more=new Set(soon.map(x=>x.name)).size-1
  if(soon.length)return [soon[0].name+' runs out in '+roughly(soon[0].at-now),[more>0&&formatNum(more)+' more '+(more===1?'runs':'run')+' out early.',gone.length>0&&usedUpSays(gone)+'.'].filter(Boolean).join(' ')]
  return all.length?[gone.length?usedUpSays(gone):'Nothing runs out early']:undefined
}
const usedUpSays=(gone:Account[])=>gone.length>1?gone.length+' accounts are used up':gone[0].name+' is used up'

export function Usage({app,children,show=true,showRefresh=true}:{app:App;children?:React.ReactNode;show?:boolean;showRefresh?:boolean}){
  const s=app.snapshot!,mix=Object.entries(s.mix.calls),most=Math.max(...mix.map(x=>x[1]))
  const [says,more]=lasts(s,app.now)??[],windows=Object.values(s.windows),read=Math.max(0,...windows.map(r=>r.observed_at??0))
  const own=Object.entries(s.groups).flatMap(([id,g])=>{
    const limit=ownLimit(g),workers=Object.keys(s.workers).filter(w=>s.workers[w].group===id)
    return limit&&workers.length?[{id,workers,names:workers.map(workerName),...limit}]:[]
  }).sort((a,b)=>a.share-b.share)
  return <div className="view">
    <div className="intro"><div><h1>Usage</h1>{says&&<p className="lead">{says}</p>}
      {windows.length>0&&<p>{more} {read?'Read '+elapsed(read,app.now).toLowerCase()+'.':'Nothing was read yet.'} {!app.session?.access.autoRefresh&&
        <button className="link" onClick={()=>app.open({type:'access'})}>Keep readings current</button>}</p>}</div>
      {/* Keeps its room, so the tabs below stay where they are. */}
      {windows.length>0&&<button className="btn" style={showRefresh?undefined:{visibility:'hidden'}} disabled={app.refreshing} onClick={()=>app.pull(true)}><RefreshCw size={15} className={app.refreshing?'spin':''}/>{app.refreshing?'Checking…':'Check usage'}</button>}</div>
    {children}
    {show&&!windows.length&&!own.length&&<Empty icon={Gauge} title="No allowance to watch" body="The limits of a plan or a credit show up here once an agent uses it.">
      <button className="btn" onClick={()=>app.open({type:'factory'})}>Connect an account</button></Empty>}
    {show&&<>
    {windows.length>0&&<SpoolRack s={s} now={app.now}/>}
    {own.length>0&&<section><div className="sectionHead"><h2>Spool’s own limits</h2></div>
      <div className="mixList">{own.map(({id,workers,names,share,text})=><div key={id}>
        <button className="rowButton inlineName" title={names.join(', ')} onClick={()=>app.navigate('agents','"'+id+'"')}><WorkerMark id={workers[0]} size={19}/>
          <span>{names.length<3?names.join(', '):ownName(id)+', '+names.length+' agents'}</span></button>
        <MetricBar value={share}/><b className={share<=10?'warn':''}>{text} left</b>
      </div>)}</div>
      <p className="caption">The pool file sets them. Each call counts, and they do not start over.</p></section>}
    {mix.length>0&&<section><div className="sectionHead"><h2>Next hour</h2></div>
      <div className="mixList">{mix.map(([id,n])=><div key={id}>
        <WorkerLabel id={id}/><MetricBar value={n*100/most}/><b>{rangeCount(n,'call')}</b>
      </div>)}</div>
      <p className="caption">At this rate nothing is left over when the limits start over.</p></section>}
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
