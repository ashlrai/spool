import { Fragment, useCallback, useMemo, useState } from 'react'
import { ChevronRight, ClipboardCheck, FileDiff, Gauge, Hourglass, ListTodo, MessageSquareText, Plus, RefreshCw, TriangleAlert } from 'lucide-react'
import { absolute, clock, count, currentJobs, duration, elapsed, elsewhere, ended, failing, formatNum, headline, jobName, jobSays, ofPool, ownName, recent, running, toReview, until, views, waiting, waitingJobs, waits, workerName, type Wait } from './model'
import { allWork, countAtWork, inputSizes, isVerdict, pretty, sizeHeading, splitAdvice, staleQueue } from './model'
import { useLasting } from './lasting'
import { Count, Slide } from './motion'
import type { Account, Job, Page, Snapshot } from './types'
import { mateActive, mood, roughly, wholeWindow, windowContext } from './accounts'
import type { App } from './useSpool'
import { Bars } from './Bars'
import { atWork, inventory, ownLimit, tally, type Row } from './inventory'
import { Empty, JobName, JobWorkers, MetricBar, SearchBox, Status, useMore, WorkerLabel, WorkerMark } from './ui'
import { FleetMap, mapAccount } from './Topology'
import { asks, Calm, Inbox } from './Inbox'
import { Loop } from './Loop'
import { outsideWorking } from './Outside'
import { reportedCloudWorking } from './reportedCloud'
import { Leftovers } from './Leftovers'
import { Shares } from './Share'
import { Standstill } from './Factories'
import { SpoolRack } from './Spools'
import { doing, PersistentEvidence, WorkingNow } from './Live'
import type { Panel } from './layout'

function More({app,page}:{app:App;page:Page}){
  return <button className="link" aria-label={'View all in '+views[page]} onClick={()=>app.navigate(page)}>View all</button>
}
function matches(query:string,...items:(string|null|undefined)[]){
  return items.join(' ').toLowerCase().includes(query.trim().toLowerCase())
}
function rangeCount(n:number,single:string){return n+' '+single+(n===1?'':'s')}
// The judge checks a change already counted. A piece of a split job only shows that it changed something, and the
// whole job is the one that passes its check or fails it.
const passed=(job:Job)=>job.status==='verified'&&!job.piece&&!isVerdict(job)
// Count and open the same receipts.
const result=(job:Job,changes:boolean,since:number)=>job.updated_at>=since&&
  (changes?passed(job):job.status==='failed'&&!job.piece)
/** What came out while nobody looked. `left` is 0 for a person who took no break. */
function Summary({app,left}:{app:App;left:number}){
  const jobs=allWork(app.snapshot!),since=left||app.now-86400
  function button(changes:boolean){
    const rows=jobs.filter(j=>result(j,changes,since)),n=rows.length
    // A receipt can be newer than the last tick of the display clock.
    const open=()=>app.navigate({page:changes?'changes':'queue',since,left:!!left,pool:app.snapshot!.pool_sha256,
      through:rows.reduce((at,j)=>Math.max(at,j.updated_at),app.now)})
    return <button onClick={open}><span>{changes?'Verified':'Failed'}</span><b><Count n={n}>{formatNum(n)}</Count></b></button>
  }
  if(!jobs.length)return null
  return <div className="summary">
    <p>{left?<><span>Since you left</span><b>{elapsed(left,app.now)}</b></>:<><span>In the last</span><b>24 hours</b></>}</p>
    <div>{button(true)}{button(false)}</div>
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
  return <div className="tableWrap"><table className="results" aria-label="Recent work"><Slide as="tbody">{rows.map(j=><tr key={j.id} onClick={()=>{if(app.requireTrust())app.open({type:'job',id:j.id})}}>
    <td><button className="rowButton" title={j.id} aria-description="Open job details, including model evidence"><JobName id={j.id}/></button></td><td><Status state={j.status}/></td><td><JobWorkers job={j} unassigned/></td>
    <td title={absolute(j.updated_at)}>{elapsed(j.updated_at,app.now)}</td></tr>)}</Slide></table></div>
}

/** One line for all jobs that wait for the same. */
function WaitLine({wait:{says,worker,first,jobs:{length:n}}}:{wait:Wait}){
  return <p className="markLine">{worker?<WorkerMark id={worker} of="model" size={20}/>:<Hourglass size={16}/>}<span><b>{formatNum(n)+(n===1?' waits ':' wait ')+says}</b>
    {first&&', and '+(n===1?'':'the first ')+'should be done in about '+first.text}</span></p>
}

/** A receipt can name both roles. Keep their measurements separate, even when the limits differ. */
function InputSizes({sizes,total}:{sizes:NonNullable<Wait['sizes']>;total:number}){
  const range=(values:number[])=>{
    let low=Infinity,high=0
    for(const value of values){low=Math.min(low,value);high=Math.max(high,value)}
    return formatNum(low)+(low===high?'':'–'+formatNum(high))+' bytes'
  }
  return <div className="waitSizes">
    <p>{splitAdvice}</p>
    {['reader','writer'].map(role=>{
      const rows=sizes.filter(r=>r.role===role)
      return rows.length>0&&<dl key={role}>
        <div><dt>{pretty(role)} minimum request{rows.length!==total&&' ('+count(rows.length,'job')+')'}</dt>
          <dd>{range(rows.map(r=>r.bytes))}</dd></div>
        <div><dt>Largest rejected limit</dt><dd>{range(rows.map(r=>r.limit))}</dd></div>
      </dl>
    })}
  </div>
}

function WaitGroup({app,wait,home,of}:{app:App;wait:Wait;home:boolean;of:string}){
  const [expanded,setExpanded]=useState(false),{jobs,sizes}=wait,n=jobs.length
  const toggle=expanded?'Hide jobs':'Show '+count(n,'job')
  return <div className="waits">
    <div className="waitHead">
      {sizes?<p className="markLine"><TriangleAlert size={16} className="warn"/><b>{sizeHeading}</b>{(!home||expanded)&&<span>{count(n,'job')}</span>}</p>:<WaitLine wait={wait}/>}
      {home&&<button className="link" aria-expanded={expanded} aria-label={toggle+' waiting '+wait.says} onClick={()=>setExpanded(!expanded)}>{toggle}</button>}
    </div>
    <div className="waitRows">
      {sizes&&<InputSizes sizes={sizes} total={n}/>}
      {(!home||expanded)&&<Some app={app} name={'Waiting '+wait.says} jobs={jobs} few={home?25:n>8?5:8} of={of+wait.says}/>}
    </div>
  </div>
}

function Waiting({app,groups,home=false,of=''}:{app:App;groups:Wait[];home?:boolean;of?:string}){
  if(!groups.length)return null
  const s=app.snapshot!,routes=s.eligible_actions,checked=groups.some(w=>w.route),stale=staleQueue(s,app.readError)
  const known=routes&&typeof routes==='object'&&!Array.isArray(routes)&&Object.values(routes).every(r=>r&&Number.isInteger(r.free_slots)&&r.free_slots>=0)
  const eligible=known?count(Object.keys(routes).length,'route')+' eligible before mission checks':'Route eligibility unknown'
  const {running=0}=s.queue.counts
  const activity=Number.isSafeInteger(running)&&running>=0?count(running,'job')+(s.queue.unreadable?' recorded as':'')+' running in this queue':'Running job count unknown'
  return <section aria-label="Waiting" className="waitingJobs">
    <div className="sectionHead"><h2>Waiting</h2><span className="secondary">{formatNum(groups.reduce((n,w)=>n+w.jobs.length,0))}</span><span className="push"/>
      {(checked||stale)&&<button className="link" onClick={()=>void app.pull()}>Refresh status</button>}
      {home&&<More page="queue" app={app}/>}</div>
    {stale&&<p className="warn" role="status">Last reading only. Current status unknown.</p>}
    {checked&&<p className="routeReading">{eligible}. {activity}.{s.live===false&&' No live probes.'}</p>}
    {home&&s.queue.unreadable>0&&<p className="warn">{count(s.queue.unreadable,'job receipt')} could not be read.</p>}
    {groups.map(wait=><WaitGroup key={wait.says} app={app} wait={wait} home={home} of={of}/>)}
  </section>
}

export function Home({app,left,panels,customize}:{app:App;left:number;panels:Panel[];customize:()=>void}){
  const s=app.snapshot!,{navigate}=app
  const rows=useMemo(()=>inventory(s,null).filter(r=>r.worker),[s]),agents=rows.filter(r=>!r.disabled)
  const observed=useMemo(()=>{const seen=new Set<string>();return atWork(s,rows).filter(w=>{const key=w.row.worker+':'+w.job.run;if(seen.has(key))return false;seen.add(key);return true})},[s,rows])
  const stale=staleQueue(s,app.readError),all=stale?[]:observed
  // Outside observations have no canonical identity linking them to a queue run.
  // A coincidentally identical ID is not proof that two providers share a session.
  const outside=outsideWorking(app.outside,app.now),cloudReports=reportedCloudWorking(app.cloudReports,app.now)
  const accounts=[...new Map((s.accounts??[]).map(a=>[a.id,a])).values()]
  const mates=accounts.filter(a=>a.teammate?.state==='working'),accountWorks=(a:Account)=>all.some(w=>a.workers.includes(w.row.worker!))
  const local=accounts.filter(a=>mateActive(a,app.now)&&!accountWorks(a))
  const recentReports=mates.filter(a=>!local.includes(a)&&!accountWorks(a)&&mood(a,app.now)==='reported work')
  const unconfirmed=mates.filter(a=>!local.includes(a)&&!accountWorks(a)&&!recentReports.includes(a))
  const active=all.length,total=agents.length+new Set([...mates,...local].map(a=>a.id)).size+outside.length+cloudReports.length+new Set(observed.filter(w=>w.row.disabled).map(w=>w.row.worker)).size
  const later=useMemo(()=>waiting(s,s.queue.jobs),[s])
  const blocked=later.some(w=>w.route),stalled=blocked&&!active&&!local.length&&!outside.length&&!cloudReports.length&&!recentReports.length&&!countAtWork(s)
  const waitsHere=<Waiting key="waiting" app={app} groups={later} home/>
  const pick=useCallback((query:string)=>navigate('agents',query),[navigate]),queue=useCallback(()=>navigate('queue'),[navigate])
  const here=agents.filter(r=>!s.workers[r.worker!].target),computer=agents.filter(r=>s.workers[r.worker!].target?.kind==='computer').length,cloud=agents.length-here.length-computer
  const where=[here.length&&rangeCount(here.length,'agent')+' on '+rangeCount(new Set(here.map(r=>r.host)).size,'computer'),cloud&&rangeCount(cloud,'agent')+' configured for cloud execution',computer&&rangeCount(computer,'agent')+' with a computer use target']
  const finishing=new Set(all.filter(w=>w.row.disabled).map(w=>w.row.worker)).size
  const states=[stale?'Last queue reading; current status unknown':working(agents,all.filter(w=>!w.row.disabled).length),finishing&&rangeCount(finishing,'disabled agent')+' still finishing observed work',local.length&&rangeCount(local.length,'persistent agent')+' with owner-local activity reports',recentReports.length&&rangeCount(recentReports.length,'persistent agent')+' with recent reported evidence',unconfirmed.length&&rangeCount(unconfirmed.length,'persistent agent')+' with unconfirmed activity',outside.length&&rangeCount(outside.length,'session')+' with activity observed outside Spool',cloudReports.length&&rangeCount(cloudReports.length,'owner-local external cloud activity report')+' (provider unverified)'].filter(Boolean)
  const busy=!stale&&(running(s)||app.working||all.some(w=>w.job.away))||outside.length>0||local.length>0||cloudReports.length>0,loop=<Loop app={app} agents={agents} all={all} local={local} outside={outside} cloudReports={cloudReports} reported={recentReports} stale={stale}/>,out=<Summary app={app} left={left}/>
  const sections:Record<Panel,React.ReactNode>={
    map:(agents.length>0||s.accounts?.some(mapAccount))&&<section aria-label="Fleet map"><div className="sectionHead"><h2>Fleet map</h2><More page="agents" app={app}/></div>
      <FleetMap app={app} s={s} outside={app.outside} onPick={pick} onQueue={queue}/></section>,
    allowances:<section><div className="sectionHead"><h2>Resource pool</h2><More page="usage" app={app}/></div>
      <SpoolRack s={s} now={app.now}/></section>,
    work:<section><div className="sectionHead"><h2>Recent work</h2><More page="queue" app={app}/></div>
      <p className="caption">Queue results. <button className="link" onClick={()=>navigate('improve')}>See landed changes</button></p><Results app={app}/></section>,
  }
  const questions=asks(app), entry=questions[0]
  const passive=questions.length===1&&entry.kind==='page'&&entry.account==='claude-duet'&&entry.provider==='claude'&&entry.waiting===0&&entry.due==null&&entry.job==null&&entry.from==null&&entry.text==null&&entry.doing==null
  const ordinaryHero=<div className="intro hero">
      <div><h1>{stalled?stale?'Last queue reading':count(later.reduce((n,w)=>n+w.jobs.length,0),'job')+' waiting':
        active?<><Count n={active}>{formatNum(active)}</Count> {active===1?'work entry':'work entries'}</>:local.length?'Local activity':outside.length?'Outside activity':cloudReports.length?'Reported cloud activity':stale?'Last queue reading':recentReports.length?'Reported activity':unconfirmed.length?'Persistent activity unconfirmed':headline(total,0)}</h1>
        {total?<>{passive?out:<Calm app={app} blocked={blocked}>{out}</Calm>}<p>{where.some(Boolean)&&where.filter(Boolean).join(' and ')+'. '}<span>{states.join(', ')}.</span></p></>:
          <><p>Connect an account, or turn one on in Resources.</p>
            <button className="btn primary" onClick={()=>app.open({type:'factory'})}>Connect an account</button>
            {out}</>}</div>
      {loop}
    </div>
  return <div className="view">
    <Standstill app={app}/>
    {questions.length?<Inbox app={app} compact={passive}>{passive?ordinaryHero:<>{loop}{out}</>}</Inbox>:ordinaryHero}
    {stalled&&waitsHere}
    {busy&&<WorkingNow app={app} all={all} local={local} outside={outside} cloudReports={cloudReports}/>}
    {stale&&observed.length>0&&<section aria-label="Last observed work"><div className="sectionHead"><h3>Last observed work</h3></div><p className="caption" role="status">Current status unknown. These work entries are from the last queue reading.</p><ul>{observed.map(w=><li key={w.key}><b>{w.row.tool}</b> — <JobName id={w.job.id}/>{w.job.away?' (hosted session)':''}</li>)}</ul></section>}
    <PersistentEvidence app={app} mates={mates}/>
    {!stalled&&waitsHere}
    {panels.map(id=><Fragment key={id}>{sections[id]}</Fragment>)}
    {!panels.length&&<Empty title="Every Home panel is hidden" body="Choose which panels to show and in what order."><button className="btn" onClick={customize}>Customize</button></Empty>}
  </div>
}

const since=(j:Job)=>j.calling?.at??j.updated_at
/** A line for each job. One at work says who is on it, one that waits how long it has, and one that is over how it went. */
function Jobs({app,jobs,name,changes=false}:{app:App;jobs:Job[];name:string;changes?:boolean}){
  const s=app.snapshot!
  return <div className="tableWrap"><table className="jobs" aria-label={name}><Slide as="tbody">{jobs.map(j=>{
    const works=j.status==='running',later=waits.includes(j.status),says=jobSays(s,j),sizes=j.pool_sha256===s.pool_sha256&&inputSizes(j)
    const at=works?since(j):later&&j.submitted_ns?j.submitted_ns/1e9:j.updated_at
    return <tr key={j.id} title={later?says:undefined} onClick={()=>{if(app.requireTrust())app.open({type:'job',id:j.id,diff:changes})}}>
      <td><button className="rowButton" title={j.id} aria-description="Open job details, including model evidence"><JobName id={j.id}/></button>
        {!!j.notes&&<span className="noteCount" title={j.notes+(j.notes===1?' note':' notes')+' to its agents'}><MessageSquareText size={12}/>{j.notes}</span>}
        {toReview(s,j)&&<small title={says}>{says}</small>}</td>
      {sizes?<td className="requestBytes">{sizes.map(r=><span key={r.role}>{pretty(r.role)} {formatNum(r.bytes)} bytes</span>)}</td>:<>
      <td>{works?doing(j.calling):!later&&!changes&&<Status state={j.status}/>}</td>
      <td><JobWorkers job={j}/></td>
      <td>{!works&&!later&&count(j.units,'unit')}</td></>}
      <td title={absolute(at)}>{works?duration(app.now-at):elapsed(at,app.now)}</td>
    </tr>})}</Slide></table></div>
}
/** The first of them, and more on request. The browser styles every row again when a dialog opens. */
function Some({few=25,of,jobs,...rest}:Parameters<typeof Jobs>[0]&{few?:number;of:string}){
  const [shown,more]=useMore(few,50,of)
  return <><Jobs jobs={jobs.slice(0,shown)} {...rest}/>{more(jobs.length)}</>
}

function Timeline({s,now}:{s:Snapshot;now:number}){
  const end=Math.floor(now/1800),say=clock()
  const bins=useMemo(()=>{
    const bins=Array.from({length:48},(_,i)=>({at:(end-47+i)*1800,verified:0,failed:0}))
    for(const {status,updated_at,piece} of allWork(s)){
      const bin=bins[Math.floor(updated_at/1800)-(end-47)]
      if(bin&&!piece&&(status==='verified'||status==='failed'))bin[status]++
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
function queueSays(s:Snapshot,stale=false):[string,string?]{
  const q=s.queue, at=countAtWork(s), left=waitingJobs(s), wait=left===1?' waits':' wait'
  if(q.paused)return ['New work is paused','Jobs at work go on, and no other starts.']
  if(q.hold&&q.hold.until>s.as_of)return ['New jobs wait while a program is updated','Jobs at work go on, for '+until(q.hold.until,s.as_of)+' at the latest.']
  const other=elsewhere(s)
  if(other)return ['Another computer has the queue',other]
  if(failing(s))return ['The queue failed','Spool keeps trying until you stop it: '+failing(s)]
  const prefix=stale?'Last recorded: ':q.unreadable?'Recorded: ':''
  if(!running(s)){
    const states=['queued','blocked','paused','uncertain','interrupted','held']
    const counts=states.map(state=>q.counts[state]===undefined?0:q.counts[state]!)
    if(counts.some(n=>!Number.isSafeInteger(n)||n<0))return ['The queue is not running','Queue state counts unknown.']
    const others=states.slice(1).flatMap((state,i)=>counts[i+1]?[count(counts[i+1],state+' job')]:[])
    const queued=counts[0]?count(counts[0],'queued job')+'.':'No queued jobs.'
    const summary=!counts[0]&&!others.length&&!prefix?'No job waits.':prefix+queued+(others.length?' '+others.join(', ')+'.':'')
    return ['The queue is not running',summary]
  }
  if(!at&&!left){
    const review=allWork(s).filter(j=>toReview(s,j)).length
    if(review)return [prefix+count(review,'job')+(review===1?' needs':' need')+' your review','Open a job in Review to see what it needs.']
    return ['Nothing to do',q.kept?'The queue waits for a job, and runs until you stop it.':'The queue waits for a job.']
  }
  return [(at?formatNum(at):'Nothing')+' at work'+(left?', '+formatNum(left)+wait:''),q.stopping?'The queue stops once the agents at work are done.':q.kept?'The queue runs until you stop it.':undefined]
}
export function Work({app,changes=false}:{app:App;changes?:boolean}){
  const s=app.snapshot!, q=s.queue, {results}=app
  const [saved,setFilter]=useLasting('queue.filter','All'), filter=results?'All':saved
  // What Home counted can be from before the pool changed. The whole queue hides that until somebody asks for it.
  const [inQueue,setInQueue]=useLasting('queue.earlier',false),[inResults,setInResults]=useLasting('home.earlier',true)
  const [earlier,setEarlier]=results?[inResults,setInResults]:[inQueue,setInQueue]
  function showAll(){setFilter('All');setInQueue(true);app.navigate(changes?'changes':'queue')}
  const old=q.jobs.length-currentJobs(s).length
  // The full queue always includes a pending review, even from an earlier pool.
  const list=useMemo(()=>recent(allWork(s).filter(j=>(earlier||j.away||ofPool(s,j)||toReview(s,j))&&
    (results?result(j,changes,results.since)&&j.updated_at<=results.through:!changes||passed(j)))),
    [s,earlier,changes,results])
  const parts:Record<string,Job[]>=useMemo(()=>{
    const All=list.filter(j=>matches(app.query,j.id,jobName(j.id),j.writer,...j.calling?.workers??[],j.action,j.status,j.reason,toReview(s,j)?'review':''))
    const is=(...states:string[])=>All.filter(j=>states.includes(j.status)&&!toReview(s,j))
    return {All,Active:is('running',...waits),Review:All.filter(j=>toReview(s,j)),Failed:is('failed','abandoned'),Verified:is('verified')}
  },[s,list,app.query])
  const jobs=parts[filter],of=filter+app.query,every=!results&&filter==='All'&&!app.query
  const [review,now,later,over]=useMemo(()=>{
    const go=jobs.filter(j=>!toReview(s,j)),now=go.filter(j=>j.status==='running')
    return [jobs.filter(j=>toReview(s,j)),now.sort((a,b)=>since(a)-since(b)),waiting(s,go),go.filter(j=>j.status!=='running'&&!waits.includes(j.status))]
  },[s,jobs])
  const plans=q.other_pool_pending-q.jobs.filter(j=>!ofPool(s,j)&&(j.status==='running'||toReview(s,j))).length
  const [says,more]=changes?[count(list.length,'change')+' passed','Each passed its check. Open one to read it and save it as a patch.'+(list.some(j=>j.id.startsWith('improve-'))?' Improve says what became of its own.':'')]:
    results?[count(list.length,'job')+' failed']:queueSays(s,staleQueue(s,app.readError))
  const last=!changes&&later.length>0&&staleQueue(s,app.readError)
  const part=(title:string,n:number,body:React.ReactNode)=>n>0&&<section><div className="sectionHead"><h2>{title}</h2><span className="secondary">{formatNum(n)}</span><span className="push"/></div>{body}</section>
  return <div className="view">
    <div className="intro"><div><h1>{changes?'Changes':'Queue'}</h1>{last&&<p className="warn">Last queue reading</p>}
      <p className="lead">{says}</p>{more&&<p>{more}</p>}</div>
      {!changes&&<button className="btn" onClick={()=>app.control(q.paused?'resume':'pause')}>{q.paused?'Allow new work':'Pause new work'}</button>}
    </div>
    {!changes&&q.unreadable>0&&<p className="errorBox">{count(q.unreadable,'job')} cannot be read. <code>spool queue status</code> says which.</p>}
    {!!q.older&&<p className="hint">{count(q.older,'older job')} are not in this list. <code>spool queue status --all</code> shows them.</p>}
    {!changes&&plans>0&&<p className="hint warn">{count(plans,'plan')} of an earlier pool will not start. <code>spool queue status</code> says which.</p>}
    <div className="filterRow">
      {results?<div className="between">
        <span className="secondary" title={absolute(results.since)+' – '+absolute(results.through)}>{results.left?'Since you left':'Last 24 hours'}</span>
        <button className="link" onClick={showAll}>Show all {changes?'changes':'jobs'}</button>
      </div>:!changes&&<div className="segmented">{Object.entries(parts).map(([id,jobs])=>
        <button key={id} aria-pressed={filter===id} onClick={()=>setFilter(id)}>{id}<span>{formatNum(jobs.length)}</span></button>)}</div>}
      {old>0&&<label className="inlineCheck" title="Also show jobs from before the pool changed"><input type="checkbox" checked={earlier} onChange={e=>setEarlier(e.target.checked)}/>Earlier jobs</label>}
      <SearchBox app={app} what={changes?'changes':'jobs'}/>
    </div>
    {!list.length&&old>0&&!earlier?<Empty icon={ListTodo} title="Nothing since the pool changed" body={count(old,'job')+' from before can still be read.'}>
        <button className="btn" onClick={()=>setEarlier(true)}>Show earlier jobs</button></Empty>:
      !jobs.length&&results&&!app.query?null:
      !jobs.length?<Empty icon={changes?FileDiff:ListTodo} title={app.query?'No matches':changes?'No changes here':'No jobs here'}
        body={app.query?'Try another job, agent or status.':changes?'A change appears once it passed its check.':'Say what to change and how to check it. An agent does the rest.'}>
        {!app.query&&<button className="btn" onClick={()=>app.open({type:'add'})}><Plus size={15}/>New job</button>}</Empty>:
      changes?<section><Some app={app} name="Changes" jobs={jobs} of={of} changes/></section>:<>
        {part('Needs your review',review.length,<Some app={app} name="Needs your review" jobs={review} of={of}/>)}
        {part('Working now',now.length,<Some app={app} name="Working now" jobs={now} of={of}/>)}
        <Waiting app={app} groups={later} of={of}/>
        {every&&<Timeline s={s} now={app.now}/>}
        {part('Done',over.length,<Some app={app} name="Done" jobs={over} of={of}/>)}</>}
  </div>
}

/** Which allowance is gone first, and what else is to know. */
function lasts(s:Snapshot,now:number):[string,string?]|undefined{
  // The clock can cross a reset before the next snapshot. Other windows keep their own readings.
  const accounts=s.accounts??[]
  const all=accounts.flatMap(a=>{
    const limits=a.limits.filter(l=>(l.state==='current'||l.state==='used_up')&&(l.resets_at??l.ends_at??Infinity)>now)
    return limits.length?[{...a,limits}]:[]
  })
  const soon=all.filter(a=>!a.limits.some(l=>l.state==='used_up'&&wholeWindow(s,a,l))).flatMap(a=>a.limits.flatMap(l=>l.state==='current'&&l.runs_out_at&&l.runs_out_at>now&&!windowContext(s,l.id,now)?.skipForecast?{name:wholeWindow(s,a,l)?a.name:a.name+' '+l.name,at:l.runs_out_at}:[])).sort((a,b)=>a.at-b.at)
  const gone=all.filter(a=>a.limits.some(l=>l.state==='used_up'&&wholeWindow(s,a,l))),partial=all.filter(a=>!gone.includes(a)&&a.limits.some(l=>l.state==='used_up')),more=new Set(soon.map(x=>x.name)).size-1
  const some=partial.length?'Some scoped limits are used up.':''
  if(soon.length)return [soon[0].name+' runs out in '+roughly(soon[0].at-now),[more>0&&formatNum(more)+' more '+(more===1?'runs':'run')+' out early.',gone.length>0&&usedUpSays(gone)+'.',some].filter(Boolean).join(' ')]
  if(gone.length)return [usedUpSays(gone),some]
  if(partial.length)return ['Some scoped limits are used up']
  const reset=accounts.some(a=>a.limits.some(l=>l.state==='started_over'||
    l.resets_at!=null&&l.resets_at<=now&&['current','old','used_up'].includes(l.state)))
  if(reset)return ['A limit has reset','The new amount is unknown.']
  return all.length?['Nothing runs out early']:undefined
}
const usedUpSays=(gone:Account[])=>gone.length>1?gone.length+' accounts are used up':gone[0].name+' is used up'

export function Usage({app,children,show=true,showRefresh=true}:{app:App;children?:React.ReactNode;show?:boolean;showRefresh?:boolean}){
  const s=app.snapshot!,mix=Object.entries(s.mix.calls),most=Math.max(...mix.map(x=>x[1]))
  const [says,more]=lasts(s,app.now)??[],windows=Object.values(s.windows),read=Math.max(0,...windows.map(r=>r.observed_at??0))
  const own=Object.keys(s.groups).flatMap(id=>{
    const limit=ownLimit(s,id),workers=Object.keys(s.workers).filter(w=>s.workers[w].group===id)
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
    {app.session?.access.allIn&&<><Shares app={app} s={s}/><Leftovers app={app} s={s}/></>}
    {own.length>0&&<section><div className="sectionHead"><h2>Your limits for Spool</h2></div>
      <div className="mixList">{own.map(({id,workers,names,share,text})=><div key={id}>
        <button className="rowButton inlineName" title={names.join(', ')} onClick={()=>app.navigate('agents','"'+id+'"')}><WorkerMark id={workers[0]} of={names.length<3?'model':'account'} size={20}/>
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
  const [all,setAll]=useLasting('community.all',false)
  const catalog=app.catalog
  const challenges=catalog?.challenges.filter(c=>(all||c.status==='open')&&matches(app.query,c.title,c.description,c.id))??[]
  return <div className="view">
    <h1>Contribute</h1>
    <div className="intro"><div><p className="lead">{!catalog?'Reading the challenges…':catalog.open?count(catalog.open,'challenge')+(catalog.open===1?' is':' are')+' open':'No challenge is open'}</p>
      <p>Test how Spool shares scarce compute, with your own team or another assistant. Spool checks the result on this computer. You share only four numbers and their evidence.</p></div>
      <button className="btn" onClick={()=>app.perform(async()=>{
        const item=await app.call<import('./types').Case|null>({op:'checkCase'})
        if(item)app.open({type:'case',item})
      })}><ClipboardCheck size={16}/>Check a case</button></div>
    <div className="filterRow"><div className="segmented">
      <button aria-pressed={!all} onClick={()=>setAll(false)}>Open <span>{catalog?.open}</span></button>
      <button aria-pressed={all} onClick={()=>setAll(true)}>All <span>{catalog?.challenges.length}</span></button>
    </div><span className="push"/><SearchBox app={app} what="challenges"/></div>
    {challenges.length>0&&<div className="challengeList">{challenges.map(c=><button key={c.id} title={c.id} onClick={()=>app.open({type:'challenge',challenge:c})}>
      <b>{c.title}</b><span>{c.description}</span>{c.status==='covered'&&<span className="good">Covered</span>}<ChevronRight size={16}/>
    </button>)}</div>}
    {!challenges.length&&<Empty icon={FileDiff} title="No open cases here" body="Review covered examples or try a different search."/>}
  </div>
}
