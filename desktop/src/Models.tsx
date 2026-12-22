import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react'
import { AlertCircle, ArrowUpRight, CheckCheck, ChevronDown, Copy, FlaskConical, GitBranch, LoaderCircle, RefreshCw, Search, Settings2, ShieldCheck } from 'lucide-react'
import { absolute, duration, elapsed, pretty, shortId, until, workerName } from './model'
import { Dot, Empty, IconButton, ResourceName, Spin, WorkerLabel } from './ui'
import type { App } from './useSpool'

type Entry={id:string;channels:string[]}
type Source={attempted_at:number|null;observed_at:number|null;fresh:boolean;failed:boolean;models:Entry[]}
type Attempt={status:string;at:number;model:string;run:string}
type Track={
  source:string;channel:string;disabled:boolean;model:string|null;candidate:string|null
  pending:boolean;verified_run:string|null;valid_until:number|null;last_check:Attempt|null
}
type News={observed_at:number;providers:Record<string,{ids:string[];ok:boolean}>}
type Check={status:string;model?:string;run?:string;units?:number|null}
type Report={
  version:1;as_of:number;pool_sha256:string;sources:Record<string,Source>;tracks:Record<string,Track>
  releases:News|null;release_failed:boolean;release_checked_at:number;release_fresh:boolean;checks:Record<string,Check>
}
type Props={app:App}
type Target={worker:string;candidate:string}
type Request='read'|'refresh'|Target
const count=(n:number,noun:string)=>n+' '+noun+(n===1?'':'s')
// Keep time labels honest as the page stays open. The engine separately
// rechecks every candidate, its channel and the allowed resource before use.
const day=86400, retry=900
function recent(at:number|null,now:number){return !!at&&at<=now&&now-at<day}
function usable(source:Source|undefined,now:number){return !!source?.fresh&&recent(source.observed_at,now)}
function approved(t:Track,now:number){
  return !!(t.model&&t.verified_run&&t.valid_until&&now<t.valid_until)
}
function saved(at:number|null,now:number){return at?<time title={absolute(at)}>{elapsed(at,now)}</time>:'Never'}
function SourceName({id}:{id:string}){
  return <ResourceName id={id}>{workerName(id)}</ResourceName>
}
function State({tone,children}:{tone:string;children:string}){
  return <span className={'status '+tone}><Dot tone={tone}/>{children}</span>
}
const outcomes:Record<string,string>={
  verified:'Repair verified',already_checked:'Already checked',no_candidate:'No current candidate',waiting_for_idle:'Waiting for idle',
  failed:'Repair failed',paused:'Paused',held:'Held for review',started:'Started',uncertain:'Uncertain result',
  requires_permission:'Access required',unavailable:'No capacity available',
}
function Result({status}:{status:string}){
  const tone=['verified','already_checked'].includes(status)?'good':status==='failed'?'bad':'warn'
  return <State tone={tone}>{outcomes[status]??pretty(status)}</State>
}
function Run({app,id}:{app:App;id:string}){
  return <span className="modelRun">
    <code title={id}>{shortId(id)}</code>
    <IconButton icon={Copy} text={'Copy run '+shortId(id)} run={()=>void app.copy(id)}/>
  </span>
}

function blockReason(app:App,report:Report,id:string){
  const {snapshot:s,now,session:ws}=app
  const track=report.tracks[id], source=report.sources[track.source]
  if(track.disabled)return 'This worker is disabled.'
  if(!usable(source,now))return 'Refresh the signed-in catalog.'
  if(!track.candidate)return 'No model matches this channel.'
  if(!track.pending||track.candidate===track.model)return ''
  const prior=track.last_check
  if(prior?.model===track.candidate){
    const open=['started','uncertain'].includes(prior.status)
    if(open&&now-prior.at<3660)return prior.status==='started'?'This check has started and not ended yet.':
      'This check broke off, and its agent may still work.'
    if(open||prior.status==='failed')return 'Review the failed repair before retrying through the CLI.'
    if(prior.status==='verified')return 'The saved verification needs review.'
  }
  if(!ws?.access.trusted||!ws.access.allIn)return 'Review all-in access to run a live repair.'
  if(!s||!s.all_in||s.pool_sha256!==report.pool_sha256)return 'Waiting for matching factory settings.'
  const worker=s.workers[id]
  if(!worker||worker.channel!==track.channel||!s.model_sources.includes(track.source)
    ||!source.models.some(row=>row.id===track.candidate&&row.channels.includes(track.channel)))return 'Review the worker and its model source.'
  const pause=s.groups[worker.group]?.paused_until
  if(pause&&pause>now)return 'Account cooldown · '+until(pause,now)+' left'
  if(s.pending_reservations>0)return 'Waiting for active calls to finish.'
  return null
}

function Evidence({app,track:t}:{app:App;track:Track}){
  const prior=t.last_check
  if(!prior&&!t.verified_run)return null
  return <details className="modelEvidence">
    <summary><ShieldCheck size={14}/>Verification evidence<ChevronDown size={13}/></summary>
    {t.verified_run&&<div>
      <span>Approved run</span><code>{t.model}</code><Run app={app} id={t.verified_run}/>
    </div>}
    {prior&&<div>
      <span>Last repair</span><code>{prior.model}</code>
      <Result status={prior.status}/><time title={absolute(prior.at)}>{absolute(prior.at)}</time>
      {prior.run!==t.verified_run&&<Run app={app} id={prior.run}/>}
    </div>}
    {prior?.status==='paused'&&prior.at+retry>app.now&&
      <p className="caption">Automatic qualification can retry in {duration(prior.at+retry-app.now)}.</p>}
  </details>
}

type RouteProps=Props&{
  report:Report;id:string;busy:boolean;request:Request|null;review:Target|null
  onReview:(target:Target|null)=>void;onRun:(target:Target)=>void
}
function Route({app,report,id,busy,request,review,onReview,onRun}:RouteProps){
  const t=report.tracks[id], {now,snapshot}=app
  const active=approved(t,now)&&usable(report.sources[t.source],now)
  const worker=snapshot?.workers[id]
  const reason=blockReason(app,report,id)
  const candidate=t.candidate
  const reviewing=review?.worker===id&&review.candidate===candidate
  const running=typeof request==='object'&&request?.worker===id
  const receipt=report.checks[id]
  const age=t.valid_until&&t.valid_until>now?until(t.valid_until,now):null
  const last=t.last_check
  return <article className="modelRoute" aria-label={workerName(id)+' model channel'}>
    <div className="modelRow">
      <div className="modelWorker">
        {worker?<button title={'Open worker '+id} onClick={()=>app.open({type:'agent',id})}><WorkerLabel id={id}/><ArrowUpRight size={13}/></button>:
          <WorkerLabel id={id}/>}
        <small>{t.source} · {t.channel}{worker?.peer?' · '+worker.peer:''}</small>
      </div>
      <div className="modelChoice">
        <small>Approved model</small>
        <code>{active?t.model:'—'}</code>
        {t.disabled?<State tone="dim">Disabled</State>:active?<State tone="good">{'Verified · '+age+' left'}</State>:
          <span className="secondary">{t.model?'Expired':'No verified model'}</span>}
      </div>
      <div className="modelChoice">
        <small>Channel candidate</small>
        <code>{candidate??'—'}</code>
        {candidate&&active&&candidate===t.model?<State tone="good">Matches approval</State>:
          last&&candidate===last.model?<Result status={last.status}/>:t.pending?<State tone="blue">Needs verification</State>:null}
      </div>
      <div className="modelRouteAction">
        {t.pending&&candidate&&reason===null&& !reviewing&&<button className="btn" disabled={busy}
          aria-label={'Review qualification for '+id} onClick={()=>onReview({worker:id,candidate})}>
          <FlaskConical size={14}/>Qualify
        </button>}
      </div>
    </div>
    {(t.verified_run||last||reason||receipt)&&<div className="modelFooter">
      <Evidence app={app} track={t}/>
      {reason&&<span className="caption">{reason}</span>}
      {receipt&&<span className="modelReceipt" role="status"><Result status={receipt.status}/>
        {receipt.units!=null&&<small>{count(receipt.units,'unit')}</small>}
      </span>}
    </div>}
    {reviewing&&<div className="modelConfirm">
      <div>
        <b>Run a live repair with {workerName(id)}?</b>
        <p>This can spend up to one writer call{worker?' ('+count(worker.units,'unit')+')':''} from {worker?.group??'the worker account'}.
          {' '}Spool tests <code>{review.candidate}</code> on a bundled Python repair. A verified result approves it for future work.</p>
      </div>
      <div className="modelButtons">
        <button className="btn" disabled={busy} onClick={()=>onReview(null)}>Cancel</button>
        <button className="btn primary" disabled={busy||reason!==null} onClick={()=>onRun(review)}>
          {running?<LoaderCircle className="spin" size={14}/>:<CheckCheck size={15}/>}{running?'Verifying…':'Run live repair'}
        </button>
      </div>
    </div>}
  </article>
}

type RoutesProps=Omit<RouteProps,'id'>
function Routes(props:RoutesProps){
  const {app,report}=props
  const [filter,setFilter]=useState<'All'|'Pending'|'Verified'>('All')
  const tracks=Object.entries(report.tracks)
  const verified=tracks.filter(([,t])=>!t.disabled&&approved(t,app.now)&&usable(report.sources[t.source],app.now))
  const pending=tracks.filter(([,t])=>!t.disabled&&t.pending&&usable(report.sources[t.source],app.now))
  const choices={All:tracks,Pending:pending,Verified:verified}
  const visible=choices[filter]
  return <section>
    <div className="sectionHead">
      <h2>Worker channels</h2>
      <div className="segmented" role="group" aria-label="Show channels">
        {(['All','Pending','Verified'] as const).map(key=><button key={key} aria-pressed={filter===key}
          onClick={()=>{props.onReview(null);setFilter(key)}} disabled={!!props.request&&typeof props.request==='object'}>
          {key} <span>{choices[key].length}</span>
        </button>)}
      </div>
    </div>
    {!tracks.length?<Empty icon={GitBranch} title="No model channels configured" body="Workers keep their existing model settings. Add a model source and a follow rule in the pool, or enable model tracking when creating a factory."/>:
      <>
        <p className="caption">Recommendations need a verified repair. A previous model can keep serving while it remains listed and verified.</p>
        {!visible.length?<p className="modelNoMatch">No {filter.toLowerCase()} channels.</p>:
          <div className="modelRoutes">{visible.map(([id])=><Route key={id} {...props} id={id}/>)}</div>}
      </>}
  </section>
}

// Keep thousands of uninspected identifiers out of the live DOM. Each
// disclosure mounts its own search input only when someone opens it.
function Listing({children,summary}:{children:ReactNode;summary:ReactNode}){
  const [open,set]=useState(false)
  return <details onToggle={e=>set(e.currentTarget.open)}>
    <summary>{summary}<ChevronDown size={15}/></summary>
    {open&&children}
  </details>
}
function Inventory({items}:{items:Entry[]}){
  const [query,set]=useState('')
  const needle=query.trim().toLowerCase()
  const rows=items.filter(row=>[row.id,...row.channels].some(x=>x.toLowerCase().includes(needle)))
  return <div className="modelInventory">
    {items.length>8&&<label className="search"><Search size={14}/><input aria-label="Filter model IDs or channels"
      placeholder="Find model or channel" value={query} onChange={e=>set(e.target.value)}/></label>}
    {!rows.length&&<span className="secondary">{items.length?'No matches.':'No model IDs recorded.'}</span>}
    {rows.map((row,i)=><div key={i} className="modelEntry">
      <code>{row.id}</code>
      {row.channels.length>0&&<span>{row.channels.join(' · ')}</span>}
    </div>)}
  </div>
}

function cooldown(at:number|null,failed:boolean,now:number){
  if(!at)return 'No check yet'
  const next=at+(failed?retry:21600)
  return next<=now?'Eligible now':'Eligible in '+until(next,now)
}
function Catalogs({report,now}:{report:Report;now:number}){
  const sources=Object.entries(report.sources)
  const release=report.releases
  const releaseFresh=report.release_fresh&&recent(release?.observed_at??null,now)
  return <>
    {sources.length>0&&<section>
      <div className="sectionHead">
        <h2>Signed-in catalogs</h2>
        <small>{sources.filter(([,s])=>usable(s,now)).length} of {sources.length} current</small>
      </div>
      <div className="modelSources">
        {sources.map(([id,s])=>{
          const current=usable(s,now)
          const label=s.failed?current?'Saved catalog':'Check failed':current?'Current':s.observed_at?'Expired':'Not checked'
          return <Listing key={id} summary={<>
              <span className="modelName"><SourceName id={id}/><small>{count(s.models.length,'model')}</small></span>
              <span className="modelAge">
                <State tone={s.failed?'warn':current?'good':'dim'}>{label}</State>
                <small>Observed · {saved(s.observed_at,now)}</small>
              </span>
              <span className="modelDue">
                <span>{cooldown(s.attempted_at,s.failed,now)}</span>
                <small>{s.failed?'Failed':'Attempted'} · {saved(s.attempted_at,now)}</small>
              </span>
            </>}>
            <Inventory items={s.models}/>
          </Listing>
        })}
      </div>
      <p className="caption">During scheduled maintenance, Spool checks each catalog at most every six hours and retries failures after 15 minutes. Saved listings expire after 24 hours.</p>
    </section>}
    <section>
      <div className="sectionHead"><h2>Public releases</h2>
        <span className="secondary">Last attempt · {saved(report.release_checked_at,now)}</span>
      </div>
      <p className="caption">Public documentation is advisory. Only a current signed-in listing and a verified repair can approve a model.</p>
      {report.release_failed&&<p className="modelWarning">Some public sources could not be checked.</p>}
      {release?<div className="modelSources modelNews">
        {Object.entries(release.providers).map(([id,feed])=><Listing key={id} summary={<>
            <span className="modelName"><SourceName id={id}/></span>
            <span className="secondary">{count(feed.ids.length,'model')}</span>
            <State tone={!feed.ok?'warn':releaseFresh?'blue':'dim'}>{!feed.ok?'Unavailable':releaseFresh?'Advisory':'Expired'}</State>
          </>}>
          <Inventory items={feed.ids.map(name=>({id:name,channels:[]}))}/>
        </Listing>)}
      </div>:<p className="modelNoMatch">Refresh catalogs to check public releases.</p>}
    </section>
  </>
}

function Browser({app}:Props){
  const {call,session,snapshot,pull}=app
  const [report,update]=useState<Report|null>(null)
  const [request,start]=useState<Request|null>(null)
  const [review,choose]=useState<Target|null>(null)
  const [error,fail]=useState('')
  const [message,say]=useState('')
  const pending=useRef(false),generation=useRef(0)
  const trusted=!!session?.access.trusted
  const allIn=trusted&&!!session?.access.allIn
  const mismatch=!!(report&&snapshot&&report.pool_sha256!==snapshot.pool_sha256)
  const busy=!!request||app.pendingOp
  const read=useCallback(async(next:Request)=>{
    if(pending.current)return
    pending.current=true
    const ticket=++generation.current
    start(next);fail('');say('')
    try{
      const live=typeof next==='object'
      const result=await call<Report>(live?
        {op:'models',refresh:false,qualify:true,resource:next.worker,expectModel:next.candidate}:
        {op:'models',refresh:next==='refresh',qualify:false})
      if(ticket!==generation.current)return
      if(result.version!==1)throw Error('Unsupported model report. Check your Spool version.')
      update(result)
      if(live){
        const check=result.checks[next.worker]
        if(!check||check.model&&check.model!==next.candidate)throw Error('The repair receipt could not be matched. Reload the saved status before continuing.')
        say(workerName(next.worker)+' · '+(outcomes[check.status]??pretty(check.status))+(check.units==null?'':' · '+count(check.units,'unit')))
      }
      if(next!=='read')void pull(false)
    }catch(e){
      if(ticket===generation.current)fail(e instanceof Error?e.message:String(e))
    }finally{
      if(ticket===generation.current){choose(null);pending.current=false;start(null)}
    }
  },[call,pull])
  useEffect(()=>{
    void read('read')
    return ()=>{generation.current++;pending.current=false}
  },[read])
  useEffect(()=>{
    // Observe maintenance receipts without polling providers or changing
    // the candidate under review. Manual runs also pin it in the engine.
    if(review||error||mismatch)return
    const timer=setInterval(()=>{if(!document.hidden)void read('read')},30000)
    return ()=>clearInterval(timer)
  },[read,review,error,mismatch])
  function qualify(target:Target){
    if(!report||!allIn||busy||error||review!==target||target.candidate!==report.tracks[target.worker]?.candidate||
      blockReason(app,report,target.worker)!==null)return
    void read(target)
  }
  return <div className="view modelsView">
    <div className="intro">
      <div><h1>Models</h1><p>Follow provider channels and verify changes before routing work.</p></div>
      <div className="modelButtons">
        <button className="link" onClick={()=>app.navigate('updates')}><Settings2 size={15}/>Maintenance</button>
        <button className="btn" disabled={busy||mismatch} title="Read provider catalogs and public releases without sending prompts"
          onClick={()=>trusted?void read('refresh'):app.open({type:'access'})}>
          <RefreshCw size={15} className={request==='refresh'?'spin':''}/>{request==='refresh'?'Refreshing…':'Refresh catalogs'}
        </button>
      </div>
    </div>
    {!allIn&&<div className="modelPolicy"><span>{trusted?'Refresh checks local catalogs and public releases. Live qualification requires all-in access.':'Viewing saved inventories. Trust this factory to refresh catalogs.'}</span>
      <button className="link" onClick={()=>app.open({type:'access'})}>Review access</button></div>}
    {(error||mismatch)?<div className="modelError" role="alert"><AlertCircle size={16}/>
      <span>{mismatch?'The factory changed. Reload its saved inventory to review the new channels.':error}</span>
      <button className="btn" disabled={busy} onClick={()=>void read('read')}>Reload status</button>
    </div>:message&&<div className="modelPolicy" role="status">{message}</div>}
    {!report?!error&&<Spin text="Reading saved model channels…"/>:!mismatch&&<>
      <Routes app={app} report={report} busy={busy||!!error} request={request} review={review} onReview={choose} onRun={qualify}/>
      <Catalogs report={report} now={app.now}/>
    </>}
  </div>
}

export function Models({app}:Props){
  return <Browser key={[app.session?.token,app.session?.access.trusted,app.session?.access.allIn].join('/')} app={app}/>
}
