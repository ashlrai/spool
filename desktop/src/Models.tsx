import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react'
import { AlertCircle, ArrowUpRight, CheckCheck, ChevronDown, Copy, Download, FlaskConical, GitBranch, LoaderCircle, RefreshCw, Search, ShieldCheck } from 'lucide-react'
import { useLasting } from './lasting'
import { absolute, duration, elapsed, ownName, pretty, shortId, until, workerName } from './model'
import { readable } from './MacAccess'
import { Providers, type ProviderReport } from './Providers'
import { Dot, Empty, IconButton, ResourceName, Spin, WorkerLabel } from './ui'
import { useReport } from './useReport'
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
  return <ResourceName id={id}>{ownName(id)}</ResourceName>
}
function State({tone,children}:{tone:string;children:string}){
  return <span className={'status '+tone}><Dot tone={tone}/>{children}</span>
}
const outcomes:Record<string,string>={
  verified:'Passed',already_checked:'Checked before',no_candidate:'No new model',waiting_for_idle:'Waits until nothing runs',
  failed:'Did not pass',paused:'Paused',held:'Needs a look',started:'Started',uncertain:'Broke off',
  requires_permission:'Needs all-in',unavailable:'No room now',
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

const needsAllIn='A check needs all-in'
/** Why a new model cannot be checked now. Null where it can, empty where there is none. */
function blockReason(app:App,report:Report,id:string){
  const {snapshot:s,now,session:ws}=app
  const track=report.tracks[id], source=report.sources[track.source]
  if(track.disabled)return 'This agent is off.'
  if(!usable(source,now))return 'The list of its account is too old. Check models first.'
  if(!track.candidate)return 'Its account offers no model on this channel.'
  if(!track.pending||track.candidate===track.model)return ''
  const prior=track.last_check
  if(prior?.model===track.candidate){
    const open=['started','uncertain'].includes(prior.status)
    if(open&&now-prior.at<3660)return prior.status==='started'?'This check has started and not ended yet.':
      'This check broke off, and its agent may still work.'
    if(open||prior.status==='failed')return 'It did not pass. Read its run before you try again in a terminal.'
    if(prior.status==='verified')return 'Its earlier check no longer counts.'
  }
  if(!ws?.access.trusted||!ws.access.allIn)return needsAllIn
  if(!s||!s.all_in||s.pool_sha256!==report.pool_sha256)return 'Waits for the current settings.'
  const worker=s.workers[id]
  if(!worker||worker.channel!==track.channel||!s.model_sources.includes(track.source)
    ||!source.models.some(row=>row.id===track.candidate&&row.channels.includes(track.channel)))return 'The pool file and the list of its account do not match.'
  const pause=s.groups[worker.group]?.paused_until
  if(pause&&pause>now)return 'Its account is paused for '+until(pause,now)+' more.'
  if(s.pending_reservations>0)return 'Waits until no call is open.'
  return null
}

function Evidence({app,track:t}:{app:App;track:Track}){
  const prior=t.last_check
  if(!prior&&!t.verified_run)return null
  return <details className="modelEvidence">
    <summary><ShieldCheck size={14}/>How it was checked<ChevronDown size={13}/></summary>
    {t.verified_run&&<div>
      <span>Passed</span><code>{t.model}</code><Run app={app} id={t.verified_run}/>
    </div>}
    {prior&&<div>
      <span>Last check</span><code>{prior.model}</code>
      <Result status={prior.status}/><time title={absolute(prior.at)}>{absolute(prior.at)}</time>
      {prior.run!==t.verified_run&&<Run app={app} id={prior.run}/>}
    </div>}
    {prior?.status==='paused'&&prior.at+retry>app.now&&
      <p className="caption">Spool may try it again by itself in {duration(prior.at+retry-app.now)}.</p>}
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
  const last=t.last_check, toggle=useRef<HTMLButtonElement>(null)
  return <article className="modelRoute" aria-label={workerName(id)+' model channel'}>
    <div className="modelRow">
      <div className="modelWorker">
        {worker?<button title={'Open '+workerName(id)} onClick={()=>app.open({type:'agent',id})}><WorkerLabel id={id}/><ArrowUpRight size={13}/></button>:
          <WorkerLabel id={id}/>}
        <small>{t.channel==='default'?'Follows the default model':'Follows '+t.channel}{worker?.peer&&', '+worker.peer}</small>
      </div>
      <div className="modelChoice">
        <small>Uses now</small>
        <code>{active?t.model:'—'}</code>
        {t.disabled?<State tone="dim">Off</State>:active?<State tone="good">{'Checked, good for '+age}</State>:
          <span className="secondary">{t.model?'Its check has expired':'No model has passed yet'}</span>}
      </div>
      <div className="modelChoice">
        <small>New model</small>
        {candidate&&active&&candidate===t.model?<span className="secondary">None</span>:<>
          <code>{candidate??'—'}</code>
          {last&&candidate===last.model?<Result status={last.status}/>:t.pending?<State tone="blue">Not checked yet</State>:null}
        </>}
      </div>
      <div className="modelRouteAction">
        {t.pending&&candidate&&reason===null&&<button ref={toggle} className="btn" disabled={busy} aria-expanded={reviewing}
          aria-label={'Check the new model of '+workerName(id)} onClick={()=>onReview(reviewing?null:{worker:id,candidate})}>
          <FlaskConical size={14}/>Check it
        </button>}
      </div>
    </div>
    {(t.verified_run||last||reason||receipt)&&<div className="modelFooter">
      <Evidence app={app} track={t}/>
      {reason===needsAllIn?<button className="link" onClick={()=>app.open({type:'access'})}>{reason}</button>:
        reason&&<span className="caption">{reason}</span>}
      {receipt&&<span className="modelReceipt" role="status"><Result status={receipt.status}/>
        {receipt.units!=null&&<small>{count(receipt.units,'unit')}</small>}
      </span>}
    </div>}
    {reviewing&&<div className="modelConfirm">
      <div>
        <b>Check {review.candidate} with {workerName(id)}?</b>
        <p>It repairs a small Python program that comes with Spool. That uses up to one call{worker?' ('+count(worker.units,'unit')+')':''} of {worker?.group??'its account'}.
          {' '}If it passes, {workerName(id)} works with it from then on.</p>
      </div>
      <div className="modelButtons">
        <button className="btn" disabled={busy} onClick={()=>{onReview(null);toggle.current?.focus()}}>Cancel</button>
        <button className="btn primary" disabled={busy||reason!==null} onClick={()=>onRun(review)}>
          {running?<LoaderCircle className="spin" size={14}/>:<CheckCheck size={15}/>}{running?'Checking…':'Start the check'}
        </button>
      </div>
    </div>}
  </article>
}

type RoutesProps=Omit<RouteProps,'id'>
function Routes(props:RoutesProps){
  const {app,report}=props
  // What waits for a check stands first.
  const waits=(t:Track)=>!t.disabled&&t.pending&&usable(report.sources[t.source],app.now)
  const tracks=Object.entries(report.tracks).sort(([,a],[,b])=>Number(waits(b))-Number(waits(a)))
  return <section>
    <div className="sectionHead"><h2>Agents that follow new models</h2></div>
    {!tracks.length?<Empty icon={GitBranch} title="No agent follows new models" body="Each one stays with the model of its tool, or the one in the pool file. To follow new ones, choose Follow new models when you create a factory."/>:
      <div className="modelRoutes">{tracks.map(([id])=><Route key={id} {...props} id={id}/>)}</div>}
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
    {!rows.length&&<span className="secondary">{items.length?'No model matches.':'It named no models.'}</span>}
    {rows.map((row,i)=><div key={i} className="modelEntry">
      <code>{row.id}</code>
      {row.channels.length>0&&<span>{row.channels.join(' · ')}</span>}
    </div>)}
  </div>
}

function Catalogs({report,now}:{report:Report;now:number}){
  const sources=Object.entries(report.sources)
  const release=report.releases
  const releaseFresh=report.release_fresh&&recent(release?.observed_at??null,now)
  return <>
    {sources.length>0&&<section>
      <div className="sectionHead"><h2>What your accounts offer</h2></div>
      <div className="modelSources">
        {sources.map(([id,s])=><Listing key={id} summary={<>
            <span className="modelName"><SourceName id={id}/></span>
            <span className="secondary">{count(s.models.length,'model')}</span>
            <span className="modelAge">
              {s.failed?<State tone="warn">Check failed</State>:!s.observed_at?<State tone="dim">Not checked</State>:!usable(s,now)&&<State tone="dim">Too old</State>}
              {s.observed_at&&<small>Read {saved(s.observed_at,now)}</small>}
            </span>
          </>}>
          <Inventory items={s.models}/>
        </Listing>)}
      </div>
    </section>}
    <section>
      <div className="sectionHead"><h2>What the makers announced</h2>
        {report.release_checked_at>0&&<small>Read {saved(report.release_checked_at,now)}</small>}
      </div>
      {report.release_failed&&<p className="modelWarning">Some of their pages could not be read.</p>}
      {release?<div className="modelSources">
        {Object.entries(release.providers).map(([id,feed])=><Listing key={id} summary={<>
            <span className="modelName"><SourceName id={id}/></span>
            <span className="secondary">{count(feed.ids.length,'model')}</span>
            <span className="modelAge">{!feed.ok?<State tone="warn">Could not be read</State>:!releaseFresh&&<State tone="dim">Too old</State>}</span>
          </>}>
          <Inventory items={feed.ids.map(name=>({id:name,channels:[]}))}/>
        </Listing>)}
      </div>:<p className="modelNoMatch">Check models reads their public pages.</p>}
    </section>
  </>
}

function Browser({app}:Props){
  const {call,session,snapshot,pull}=app
  // Devin and Grok tell their own tools what they offer, and what it costs.
  const makers=['devin','grok'].filter(id=>[...Object.values(snapshot!.workers),...Object.values(snapshot!.disabled_workers)].some(w=>w.provider===id))
  const [chosen,setOwn]=useLasting('models.own',false),own=chosen&&makers.length>0
  const lists=useReport<ProviderReport>(app,own?{op:'providers',refresh:false}:null)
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
      if(result.version!==1)throw Error('This list comes from another version of Spool.')
      update(result)
      if(live){
        const check=result.checks[next.worker]
        if(!check||check.model&&check.model!==next.candidate)throw Error('The result does not belong to this check. Read it again before you go on.')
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
      <div><h1>Models</h1><p>{own?'What each computer offers, and at what price.':'An agent that follows new models gets one once it has passed a small repair.'}</p></div>
      <div className="modelButtons">
        {!own&&<button className="btn" onClick={()=>app.navigate('updates')}><Download size={15}/>Updates</button>}
        <button className="btn" disabled={own?lists.busy:busy||mismatch} title="Asks which models there are. No model runs."
          onClick={()=>!trusted?app.open({type:'access'}):void(own?lists.load({op:'providers',refresh:true,cloud:false}):read('refresh'))}>
          <RefreshCw size={15} className={(own?lists.busy:request==='refresh')?'spin':''}/>{(own?lists.busy:request==='refresh')?'Checking…':'Check models'}
        </button>
      </div>
    </div>
    {makers.length>0&&<div className="segmented" role="group" aria-label="Model views">
      <button aria-pressed={!own} onClick={()=>setOwn(false)}>New models</button>
      <button aria-pressed={own} onClick={()=>setOwn(true)}>{makers.map(ownName).join(' and ')}</button></div>}
    {!trusted&&<div className="modelPolicy"><span>Review this factory to check models.</span>
      <button className="link" onClick={()=>app.open({type:'access'})}>Review access</button></div>}
    {own?<>
      {lists.error&&<div className="fleetError" role="alert">{lists.error}</div>}
      <Providers data={lists.data} snapshot={snapshot!} busy={lists.busy} allIn={allIn}
        onCloud={()=>void lists.load({op:'providers',refresh:true,cloud:true})} onWorker={id=>app.open({type:'agent',id})}
        onSettings={()=>app.open({type:'access'})} onGrok={readable(app).grok?()=>app.navigate('usage','Grok'):undefined} onCopy={app.copy}/>
    </>:<>
      {(error||mismatch)?<div className="modelError" role="alert"><AlertCircle size={16}/>
        <span>{mismatch?'The factory changed. Read its models again.':error}</span>
        <button className="btn" disabled={busy} onClick={()=>void read('read')}>Read again</button>
      </div>:message&&<div className="modelPolicy" role="status">{message}</div>}
      {!report?!error&&<Spin text="Reading models…"/>:!mismatch&&<>
        <Routes app={app} report={report} busy={busy||!!error} request={request} review={review} onReview={choose} onRun={qualify}/>
        <Catalogs report={report} now={app.now}/>
      </>}
    </>}
  </div>
}

export function Models({app}:Props){
  return <Browser key={[app.session?.token,app.session?.access.trusted,app.session?.access.allIn].join('/')} app={app}/>
}
