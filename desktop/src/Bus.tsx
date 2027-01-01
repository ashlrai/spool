import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import {
  Activity, BookOpen, Check, CheckCheck, Cloud, Cpu, HardDrive, Inbox, Link2, LockKeyhole,
  Mail, MemoryStick, MessageSquare, Monitor, Network, Pause, Play, RefreshCw, Send, UserRound,
  ChevronDown, Users, X, type LucideIcon,
} from 'lucide-react'
import { Brand, brandKey } from './brands'
import { MemberMark, useMemberName } from './members'
import { absolute, count, elapsed, formatNum, pretty } from './model'
import { useLasting } from './lasting'
import { bytes } from './Storage'
import { DeviceEditor } from './DeviceEditor'
import { SlackReview, type OpenReview } from './SlackReview'
import { pressureTones, type ComputeSample } from './Compute'
import { Dot, Empty, IconButton, Spin, useMore } from './ui'
import type { App } from './useSpool'
import type { InboxThread, Snapshot } from './types'
import { useReport } from './useReport'

export type BusReport={
  version:1; enabled:boolean; share_all:boolean; pool_sha256:string; as_of:number; head:number; oldest:number
  events:{seq:number; at:number; kind:string; from?:string; to?:string; id?:string}[]
  agents:{id:string; provider:string; channel:string; role:string; parent?:string; worker?:string; pending:number}[]
  routes:{agent:string; transport:string; state:string; checked_at?:number; awaiting_review?:number}[]
  outbox?:{id:string; agent:string; transport:string; state:'awaiting_review'; at:number; thread_root?:string}[]
  devices:Device[]
  mailbox?:{messages:number; limit:number; remaining:number}
  deliveries:{id:string; agent:string; transport:string; state:string; at:number; replies?:number; thread_root?:string; more?:boolean; checked_at?:number}[]
}

type Entry=BusReport['events'][number]
type Agent=BusReport['agents'][number]
type Receipt=BusReport['deliveries'][number]
type Device={
  agent:string; shared_by?:string[]; manual_shared_by?:string[]; kind:string; host?:string; state:string; observed_at:number; platform?:string
} & Partial<Pick<ComputeSample,'cpu_threads'|'ram_total_bytes'|'disk_free_bytes'|'cpu_busy_bps'|
  'ram_available_bytes'|'memory_pressure'|'swap_used_bytes'|'swap_total_bytes'>>
type People={agents:Map<string,Agent>; selected:string; choose:(agent:string)=>void}
type Kind={label:string; icon:LucideIcon; tone:string; detail?:string}

const kinds=new Map<string,Kind>([
  ['proposal_offered',{label:'Code requested',icon:Inbox,tone:'blue',detail:'One teammate can read the selected files.'}],
  ['proposal_submitted',{label:'Edits received',icon:Mail,tone:'blue',detail:'Check the diff in Code proposals. The submission is unverified.'}],
  ['proposal_checking',{label:'Checking code',icon:Activity,tone:'warn'}],
  ['proposal_verified',{label:'Checks passed',icon:CheckCheck,tone:'good',detail:'The original failed and the proposed change passed in a private copy.'}],
  ['proposal_failed',{label:'Check failed',icon:Activity,tone:'warn'}],
  ['proposal_closed',{label:'Proposal closed',icon:Check,tone:'dim'}],
  ['queued',{label:'Queued',icon:Inbox,tone:'dim',detail:'It waits on this computer.'}],
  ['awaiting_review',{label:'Awaiting review',icon:Mail,tone:'blue',detail:'A draft on this computer. Nothing was sent yet.'}],
  ['submitted',{label:'Submitted',icon:Send,tone:'warn',detail:'Handed over, but the service has not confirmed it. Spool does not send it again on its own.'}],
  ['delivered',{label:'Delivered',icon:Check,tone:'teal',detail:'The service confirmed it. The recipient may not have read it.'}],
  ['acknowledged',{label:'Acknowledged',icon:CheckCheck,tone:'good',detail:'The recipient confirmed that it has the message.'}],
  ['received',{label:'Received',icon:Mail,tone:'blue'}],
  ['reply_verified',{label:'Verified reply',icon:CheckCheck,tone:'good'}],
  ['route_bound',{label:'Route bound',icon:Link2,tone:'teal'}],
  ['device_observed',{label:'Device observed',icon:Monitor,tone:'good'}],
  ['device_reported',{label:'Device reported',icon:Monitor,tone:'dim'}],
  ['joined',{label:'Joined',icon:Users,tone:'blue'}],
  ['profile_changed',{label:'Profile updated',icon:UserRound,tone:'dim'}],
  ['memory_saved',{label:'Memory saved',icon:BookOpen,tone:'blue'}],
  ['memory_forgotten',{label:'Memory removed',icon:BookOpen,tone:'dim'}],
  ['sharing_enabled',{label:'Sharing enabled',icon:Users,tone:'teal'}],
  ['sharing_disabled',{label:'Sharing disabled',icon:LockKeyhole,tone:'dim'}],
  ['roster_observed',{label:'Roster observed',icon:Users,tone:'blue'}],
])
const transports=new Map([
  ['slack','Slack'],['imessage','iMessage'],['grok-bot','Grok Bot'],
  ['dot','OpenAI Dot'],['duet','Claude Duet'],['mcp','MCP'],
])
const platforms=new Map([['linux','Linux'],['macos','macOS'],['windows','Windows']])
const clock=new Intl.DateTimeFormat(undefined,{hour:'2-digit',minute:'2-digit'})
const time=(at:number)=>clock.format(at*1000)
const labels=new Map([
  ['reported','Reported'],['observed','Observed'],['stale','Stale'],['verified','Verified'],['configured','Configured'],
])

function Transport({id}:{id:string}){
  const label=transports.get(id)
  return <span className="bsTransport">{label&&brandKey(id)?<Brand id={id} size={20}/>:<MessageSquare size={16}/>}
    {label??'External route'}</span>
}
function Person({id,people}:{id:string; people:People}){
  const name=useMemberName()
  const agent=people.agents.get(id)
  if(!agent)return <span className="secondary">Unknown member</span>
  return <button className="bsPerson" aria-label={'Focus '+name(id)} aria-pressed={id===people.selected}
    title={'Focus '+name(id)} onClick={()=>people.choose(id)}>
    <MemberMark id={id} provider={agent.provider} worker={agent.worker} size={20} fallback={16}/>
    <span>{name(id)}</span>
  </button>
}
function State({state}:{state:string}){
  const tone=state==='observed'||state==='verified'?'good':state==='stale'?'warn':'dim'
  return <span className={'status '+tone}><Dot tone={tone}/>{labels.get(state)??'Unknown'}</span>
}

function EventRow({event,people,delivery}:{event:Entry; people:People; delivery?:Receipt}){
  const kind=kinds.get(event.kind)??{label:'Team change',icon:Activity,tone:'dim'}
  // Changing a route later must never relabel a historical delivery.
  const routed=delivery&&((event.kind==='acknowledged'&&delivery.agent===event.from)||
    (['submitted','delivered'].includes(event.kind)&&delivery.agent===event.to))
  return <div className="bsEvent">
    <kind.icon size={16} className={kind.tone} aria-hidden/>
    <span className="bsMain"><b title={kind.detail}>{kind.label}</b>
      {routed&&<Transport id={delivery.transport}/>}
      {event.kind==='roster_observed'&&<Transport id="grok-bot"/>}
    </span>
    <span className="bsActors">
      {event.from&&<Person id={event.from} people={people}/>}
      {event.to&&event.from&&<small>{['joined','profile_changed'].includes(event.kind)?'reports to':'to'}</small>}
      {event.to&&<Person id={event.to} people={people}/>}
      {!event.from&&!event.to&&<span className="secondary">Team</span>}
    </span>
    <time title={absolute(event.at)+', #'+event.seq}>{time(event.at)}</time>
  </div>
}

type CheckResult={state:string; matched?:number; imported?:number; more?:boolean; id?:string}
type PageCheck={at:number; matched:number; imported:number; more:boolean}
type ReplyState={last?:PageCheck; error?:string; held?:string}
type ReplyControls={
  shared:boolean; stale:boolean; now:number; active:string; results:Map<string,ReplyState>
  read:(id:string)=>void; openInbox:(row:Receipt)=>void; review:(row:Receipt)=>void
  attempt:(root:Receipt,id:string)=>Receipt|undefined
}
const slackThread=(d:Receipt)=>d.transport==='slack'&&d.thread_root==null&&(d.state==='delivered'||d.state==='acknowledged')
function failureMessage(code:string){
  switch(code){
    case 'missing_oauth':return 'Set SPOOL_SLACK_TOKEN in the environment that launches Spool, then restart the desktop app. Keep the token out of your pool and mailbox.'
    case 'token_revoked':case 'invalid_auth':return 'Slack rejected the grant. Update SPOOL_SLACK_TOKEN outside Spool and restart the app.'
    case 'rate_limited':case 'ratelimited':return 'Slack rate limit reached. Check again later.'
    case 'missing_scope':return 'This Slack grant cannot read the approved thread. Review its access in Slack.'
    case 'channel_not_approved':case 'channel_not_found':case 'not_in_channel':case 'different_workspace':
    case 'unknown_sender':return 'Slack could not confirm access to the pinned destination.'
    case 'invalid_receipt':return 'The response could not be verified. Some replies may be missing.'
    case 'page_changed':return 'Another reader updated this thread. Refresh Network to see the latest replies.'
    case 'reconcile_required':return 'A reply may match an earlier submission. Verify that receipt before checking the thread again.'
    case 'mailbox_full':return 'This page would exceed the local mailbox limit. No part of the page was imported.'
    case 'pool_changed':case 'local_hold':return 'Refresh the network and confirm sharing and delivery are still active.'
    case 'busy':return 'Another reply check is in progress.'
    default:return 'Could not check this thread. Local replies may be incomplete.'
  }
}

function SlackReplies({row,controls:c}:{row:Receipt;controls:ReplyControls}){
  const result=c.results.get(row.id)
  const last=result?.last&&(row.checked_at??0)<=result.last.at?result.last:undefined
  const loading=c.active===row.id
  const next=last?.more??row.more??false
  const at=last?.at??row.checked_at
  const attempt=result?.held?c.attempt(row,result.held):undefined
  const recovered=attempt?.state==='delivered'||attempt?.state==='acknowledged'
  return <div className="bsReplies">
    <div className="bsLine">
      <span>{row.replies==null?'Local replies unknown':formatNum(row.replies)+' local '+(row.replies===1?'reply':'replies')}</span>
      {!!row.replies&&<button className="link" onClick={()=>c.openInbox(row)}><Inbox size={16}/>Open thread</button>}
    </div>
    {c.shared?<div className="bsReplyAction">
      <button className="btn" disabled={c.stale||!!c.active} onClick={()=>c.read(row.id)}>
        <RefreshCw size={16} className={loading?'spin':''}/>{loading?'Checking…':next?'Check next page':'Check replies'}
      </button>
      <span className="caption">{c.stale?'Resume a current network view to check Slack.':next?'Continues from the saved position.':'Checks for new replies in this Slack thread.'}</span>
    </div>:<span className="caption">Reply checks require team sharing.</span>}
    {c.shared&&at!=null&&<p role="status" className="caption">
      {(c.stale||c.now-at>300)&&<b className="warn">Stale, </b>}
      {last?<>{last.imported} new, {last.matched} matched, </>:'Last checked '}<time title={absolute(at)}>{elapsed(at,c.now)}</time>
      {next&&<b className="warn">. More replies available</b>}
    </p>}
    {c.shared&&result?.error&&!loading&&(recovered?
      <p role="status" className="caption good">Receipt verified. Check replies to continue.</p>:
      <p role="alert" className="caption warn">{result.error}</p>)}
    {c.shared&&attempt?.state==='submitted'&&!loading&&<button className="btn" disabled={c.stale||!!c.active}
      onClick={()=>c.review(attempt)}>Review held receipt</button>}
  </div>
}

function Delivery({row,people,controls,saved}:{row:Receipt; people:People; controls:ReplyControls; saved:boolean}){
  const name=useMemberName()
  const kind=kinds.get(row.state)
  const agent=people.agents.has(row.agent)?name(row.agent):'unknown member'
  return <div className="bsDelivery" role="group" aria-current={saved||undefined}
    aria-label={(saved?'Your saved reply. ':'')+'Delivery for '+agent+', '+absolute(row.at)}>
    <div className="bsMain">
      {saved&&<strong className="bsSaved">Your saved reply</strong>}
      <span className={'status '+(kind?.tone??'dim')}><Dot tone={kind?.tone??'dim'}/>{kind?.label??'Unknown'}</span>
      <Transport id={row.transport}/><span className="push"/><time title={absolute(row.at)}>{time(row.at)}</time>
    </div>
    <Person id={row.agent} people={people}/>
    <p className="caption">{kind?.detail}</p>
    {slackThread(row)&&<SlackReplies row={row} controls={controls}/>}
    {row.transport==='slack'&&controls.shared&&['awaiting_review','submitted'].includes(row.state)&&
      <button className="btn" disabled={controls.stale||!!controls.active} onClick={()=>controls.review(row)}
        title="Open the private message and check the connected Slack account. Sends nothing.">
        <Brand id="slack" size={20}/>{row.state==='submitted'?'Review Slack receipt':'Review Slack draft'}
      </button>}
    {row.transport==='slack'&&row.thread_root!=null&&row.state!=='awaiting_review'&&
      <p className="caption">Reply in an existing Slack thread. Check replies on the original delivery.</p>}
  </div>
}

const percent=new Intl.NumberFormat(undefined,{style:'percent',maximumFractionDigits:2})
const pageSize=6

function Gauge({label,value,ratio}:{label:string; value:string; ratio?:number}){
  return <div className="bsMetric">
    <dt>{label}</dt><dd>{ratio!=null&&<span aria-hidden><i style={{width:ratio*100+'%'}}/></span>}<b>{value}</b></dd>
  </div>
}

function Measurements({row}:{row:Device}){
  const {cpu_busy_bps:cpu,ram_available_bytes:ram,ram_total_bytes:total,memory_pressure:pressure,
    swap_total_bytes:swap,swap_used_bytes:used}=row
  return <>
    <div className="bsSpecs">
      {row.cpu_threads!=null&&<span><Cpu size={16}/>{formatNum(row.cpu_threads)} {row.cpu_threads===1?'thread':'threads'}</span>}
      {total!=null&&<span><MemoryStick size={16}/>{bytes(total)} RAM</span>}
      {row.disk_free_bytes!=null&&<span title="Disk space available"><HardDrive size={16}/>{bytes(row.disk_free_bytes)} free</span>}
    </div>
    <dl className="bsReadings">
      {cpu!=null&&<Gauge label="CPU busy" value={percent.format(cpu/10000)} ratio={cpu/10000}/>}
      {ram!=null&&<Gauge label="RAM available" value={bytes(ram)} ratio={total?ram/total:undefined}/>}
      {pressure&&<div><dt>Memory pressure</dt><dd className={pressureTones[pressure]}>{pretty(pressure)}</dd></div>}
      {swap!=null&&<div><dt>{swap&&used!=null?'Swap used':'Swap capacity'}</dt>
        <dd>{swap&&used!=null?bytes(used)+' / '+bytes(swap):bytes(swap)}</dd></div>}
    </dl>
  </>
}

function DeviceMembers({row,people,label}:{row:Device; people:People; label:string}){
  const name=useMemberName()
  const [open,setOpen]=useState(false)
  const [page,setPage]=useState(0)
  const members=row.shared_by??[]
  const sharing=members.length>0
  const end=Math.max(0,Math.ceil(members.length/pageSize)-1)
  const index=Math.min(page,end)
  const offset=index*pageSize
  return <>
    <div className="bsLine bsOwner">
      {sharing&&<small>{row.kind==='hosted'?'Owner':'Agent'}</small>}<Person id={row.agent} people={people}/>
      {sharing&&<button className="bsCount" aria-expanded={open}
        aria-label={formatNum(members.length+1)+' agents on '+label+' including '+name(row.agent)}
        onClick={()=>{setOpen(!open);setPage(0)}}>
        <Users size={16}/>{formatNum(members.length+1)} agents<ChevronDown size={16}/>
      </button>}
    </div>
    {open&&sharing&&<div className="bsShared" role="group" aria-label={'Sharing '+label}>
      <div className="bsLine"><small>Shared with</small>
        {end>0&&<small aria-live="polite">{offset+1}–{Math.min(offset+pageSize,members.length)} of {formatNum(members.length)}</small>}
      </div>
      {members.slice(offset,offset+pageSize).map(id=><Person key={id} id={id} people={people}/>)}
      {end>0&&<div className="bsLine">
        <button className="link" disabled={index===0} onClick={()=>setPage(index-1)}>Previous</button>
        <button className="link" disabled={index===end} onClick={()=>setPage(index+1)}>Next</button>
      </div>}
    </div>}
  </>
}

function DeviceRow({row,people,now,edit}:{row:Device; people:People; now:number; edit?:()=>void}){
  const name=useMemberName()
  const hosted=row.kind==='hosted'
  const Icon=hosted?Cloud:Monitor
  const platform=row.platform&&platforms.get(row.platform)
  const label=hosted?'Hosted session':row.host==='local'?'This computer':row.host??'Connected host'
  // Match the engine's sample lifetime even while polling is paused or offline.
  const age=now-row.observed_at
  const state=row.state==='observed'&&(age<0||age>45)?'stale':row.state
  const focused=people.selected&&people.selected!==row.agent
  return <div className="bsDevice" role="group" aria-label={label+', '+name(row.agent)}>
    <div className="bsLine">
      <div className="bsMain"><Icon size={16}/><span><b>{label}</b>{platform&&' on '+platform}</span></div>
      <State state={state}/>
    </div>
    <DeviceMembers row={row} people={people} label={label}/>
    {state==='observed'&&<Measurements row={row}/>}
    <div className="bsLine">
      <small title={absolute(row.observed_at)}>{focused?'Shared access, ':''}
        {state==='reported'?'Reported access':state==='stale'?'Last sample':'Sampled'} {elapsed(row.observed_at,now)}
      </small>
      {hosted&&<button className="link" disabled={!edit} aria-label={'Edit links for '+name(row.agent)} onClick={edit}>Edit links</button>}
    </div>
  </div>
}

function Slice<T>({rows,step,render,empty}:{rows:T[]; step:number; render:(row:T)=>ReactNode; empty:string}){
  const [shown,more]=useMore(step)
  if(!rows.length)return <p className="caption bsNone">{empty}</p>
  return <>
    <div>{rows.slice(0,shown).map(render)}</div>
    {more(rows.length)}
  </>
}

// This factory's local observations have no bus message ID. Keep the two
// namespaces separate. Use the pool alias, since two accounts can have the same provider.
type Work={key:string; name:string; label:string; at?:number; warn:boolean}
function teammateWork(mates:Snapshot['teammates'],now:number){
  const rows=new Map<string,Work>()
  const observed=(at?:number):at is number=>at!=null&&Number.isSafeInteger(at)&&at>0&&at<=now
  for(const [name,mate] of Object.entries(mates??{})){
    if(!/^[A-Za-z0-9_-]{1,96}$/.test(name)||!mate)continue
    const add=(source:string,label:string,at?:number,warn=false)=>{
      const key=name+':'+source
      rows.set(key,{key,name,label,at,warn})
    }
    if(mate.closed===true)add('blocked','Messages read blocked',undefined,true)
    if(mate.talk===name&&mate.seen==='Answered in Messages'&&observed(mate.seen_at))add('reply:'+mate.seen_at,'Messages reply',mate.seen_at)
    if(mate.failed){
      add('failed','GitHub read failed',undefined,true)
      continue
    }
    if(!observed(mate.checked_at)||!Array.isArray(mate.open))continue
    for(const item of mate.open){
      // Only typed GitHub observations can identify work. Never inspect the reply or display a title or URL.
      const match=typeof item?.url==='string'&&/^https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/(pull|issues)\/([1-9]\d*)$/.exec(item.url)
      if(!match||!Number.isSafeInteger(item.number)||String(item.number)!==match[2])continue
      add(match[1]+':'+match[2],(match[1]==='pull'?'Pull request':'Issue')+' #'+item.number,mate.checked_at)
    }
  }
  return [...rows.values()].sort((a,b)=>Number(b.warn)-Number(a.warn)||(b.at??0)-(a.at??0))
}

function TeammateWork({rows,now}:{rows:Work[];now:number}){
  const [shown,more]=useMore(5,5,'teammateWork')
  if(!rows.length)return null
  const groups=new Map<string,Work[]>()
  for(const row of rows.slice(0,shown)){
    const group=groups.get(row.name)??[]
    group.push(row)
    groups.set(row.name,group)
  }
  return <section aria-label="Teammate work">
    <div className="sectionHead"><h2>Teammate work</h2></div>
    <p className="caption">Seen in this factory. Replies have no confirmed link to open GitHub work.</p>
    <div>{[...groups].map(([name,items])=><div className="bsRoute" key={name} role="group" aria-label={name}>
      <span className="bsMain"><b>{name}</b></span>
      {items.map(row=><div className="bsLine" key={row.key}>
        <span className={row.warn?'caption warn':'caption'}>{row.label}</span>
        {row.at&&<small title={absolute(row.at)}>{elapsed(row.at,now)}</small>}
      </div>)}
    </div>)}</div>
    {more(rows.length)}
  </section>
}

type NetworkProps={app:App; openInbox:(target:InboxThread)=>void; initialThread?:InboxThread}
export function Bus({app,openInbox,initialThread}:NetworkProps){
  if(!app.session?.access.trusted)return <Empty icon={Network} title="Not trusted yet" body="Review the access of this factory to see what its agents tell each other.">
    <button className="btn" onClick={()=>app.open({type:'access'})}>Review access</button></Empty>
  return <NetworkView key={JSON.stringify([app.session.token,app.snapshot?.pool_sha256])} app={app} openInbox={openInbox} initialThread={initialThread}/>
}

function NetworkView({app,openInbox,initialThread}:NetworkProps){
  const name=useMemberName()
  const {data,busy,error,load}=useReport<BusReport>(app,{op:'bus'},5000)
  const [pause,setPause]=useState<{report:BusReport; work:Work[]}|null>(null)
  const paused=pause?.report
  const [person,setPerson]=useLasting('bus.person','')
  const [kind,setKind]=useLasting('bus.kind','')
  const [receipts,setReceipts]=useLasting('bus.receipts',!!initialThread)
  const [review,setReview]=useState<OpenReview|null>(null)
  const [editor,setEditor]=useState<{initial:BusReport; owner?:string}|null>(null)
  const [checks,setChecks]=useState(()=>new Map<string,ReplyState>())
  const [checking,setChecking]=useState('')
  const lock=useRef(false)
  const report=data?.enabled&&paused&&data.head>=paused.head?paused:data
  // A restored project can restart its cursor. Never revive the old pause
  // when the new activity stream eventually catches up with that sequence.
  useEffect(()=>{
    if(paused&&data&&(!data.enabled||data.head<paused.head))setPause(null)
  },[paused,data])
  const agents=useMemo(()=>new Map((report?.agents??[]).map(a=>[a.id,a])),[report])
  const ledger=useMemo(()=>new Map((report?.deliveries??[]).map(d=>[d.id,d])),[report])
  const check=()=>void load({op:'bus'})
  if(!data||!report)return error?<Empty icon={Network} title="Network unavailable" body="Could not read activity from this factory.">
    <button className="btn" disabled={busy} onClick={check}>Retry network</button></Empty>:<Spin text="Reading agent activity…"/>
  const frozen=paused===report
  const bound=app.reportedFactsBound&&!app.loading&&!app.readError&&!app.barred&&app.snapshot?.pool_sha256===report.pool_sha256
  const work=!bound?[]:frozen&&pause?pause.work:teammateWork(app.snapshot?.teammates,app.now)
  if(!report.enabled)return <div className="bs">
    <TeammateWork rows={work} now={app.now}/>
    <Empty icon={Network} title="No team network yet"
      body="Once agents form a team, this page shows who writes to whom and which computers they use.">
      <button className="btn" onClick={()=>app.navigate('memory')}>Set up a team</button></Empty>
  </div>
  const now=frozen?report.as_of:app.now
  const selected=agents.has(person)?person:''
  const agent=agents.get(selected)
  const people={agents,selected,choose:setPerson}
  const visible=(row:{agent:string})=>!selected||row.agent===selected
  const entries=report.events.filter(e=>!selected||e.from===selected||e.to===selected)
  const counts=new Map<string,number>()
  for(const entry of entries)counts.set(entry.kind,(counts.get(entry.kind)??0)+1)
  const events=entries.filter(e=>!kind||kind===e.kind).reverse()
  const outbox=report.share_all&&data.share_all?report.outbox??[]:[]
  const drafts=outbox.filter(visible).sort((a,b)=>b.at-a.at)
  const deliveries=[...drafts,...report.deliveries.filter(visible).sort((a,b)=>b.at-a.at)]
  // Highlight only the exact local reply. Opening this list never requests a
  // private preview or a Slack account check, even when several drafts match.
  const target=initialThread
  const root=target?.draftId?ledger.get(target.root):undefined
  const saved=target?.draftId&&target.session===app.session?.token&&target.pool===report.pool_sha256&&
    report.share_all&&data.share_all&&root&&slackThread(root)&&root.agent===target.agent?
    deliveries.find(d=>d.id===target.draftId&&d.agent===target.agent&&d.thread_root===target.root&&d.transport==='slack'):undefined
  if(saved&&deliveries[0]!==saved){
    deliveries.splice(deliveries.indexOf(saved),1)
    deliveries.unshift(saved)
  }
  const latest=report.events.at(-1)
  const routes=report.routes.filter(visible)
  const devices=report.devices.filter(d=>visible(d)||d.shared_by?.includes(selected))
  const delta=Math.max(0,data.head-report.head)
  const missed=frozen&&(delta>data.events.length||data.oldest>report.head+1)
  const delayed=app.now-data.as_of>15
  const active=frozen?'Paused':error?'Disconnected':delayed?'Delayed':'Live'
  const tone=frozen||error||delayed?'warn':'good'
  const title=receipts?'Delivery receipts':'Network events'
  const stale=frozen||!!error||delayed
  const shared=report.share_all===true&&data.share_all===true
  async function read(id:string){
    const row=ledger.get(id)
    const last=checks.get(id)?.last
    if(!row||!slackThread(row)||!shared||stale||!app.session?.access.trusted||!report||
      lock.current)return
    lock.current=true;setChecking(id)
    let result:ReplyState
    try{
      const value=await app.call<CheckResult>({op:'slackReplies',poolSha256:report.pool_sha256,id})
      const {matched,imported}=value
      if(value.state==='checked'&&matched!=null&&Number.isSafeInteger(matched)&&matched>=0&&matched<=15&&
        imported!=null&&Number.isSafeInteger(imported)&&imported>=0&&imported<=matched&&
        typeof value.more==='boolean'&&(!value.more||matched>0)){
        result={last:{matched,imported,more:value.more,at:Math.floor(Date.now()/1000)}}
      }else{
        result={last:value.state==='pool_changed'?undefined:last,error:failureMessage(value.state),
          held:value.state==='reconcile_required'?value.id:undefined}
      }
    }catch{result={last,error:failureMessage('unavailable')}}
    setChecks(prev=>new Map(prev).set(id,result))
    // Only a fresh local receipt determines how many replies can be opened.
    try{await load({op:'bus'})}finally{lock.current=false;setChecking('')}
  }
  const controls:ReplyControls={shared,stale,now:app.now,active:checking,results:checks,read,
    attempt:(root,id)=>{
      const d=ledger.get(id)
      return d?.transport==='slack'&&d.agent===root.agent&&d.thread_root===root.id?d:undefined
    },
    review:item=>{
      if(review||lock.current||stale||!shared||!app.session?.access.trusted||item.transport!=='slack')return
      const pool=report.pool_sha256
      const result=app.call<Awaited<OpenReview['result']>>({op:'slackReview',poolSha256:pool,id:item.id})
        .catch(()=>({state:'unavailable'}))
      setReview({pool,item,result})
    },
    openInbox:row=>openInbox({root:row.id,agent:row.agent,pool:report.pool_sha256,session:app.session!.token})}
  const reviewing=review&&deliveries.find(d=>d.id===review.item.id)
  const changed=!!review&&(stale||!shared||review.pool!==report.pool_sha256||!reviewing||
    reviewing.transport!=='slack'||reviewing.agent!==review.item.agent||reviewing.at!==review.item.at||
    reviewing.state!==review.item.state||reviewing.thread_root!==review.item.thread_root)
  return <section className="bs" aria-label="Agent network">
    <div className="intro">
      <div>
        <p className="lead">{outbox.length?count(outbox.length,'draft')+(outbox.length===1?' waits':' wait')+' for you':
          latest?'Last event '+elapsed(latest.at,now):'No event yet'}</p>
        <p><span className={'status '+tone}><Dot tone={tone}/>{active}</span> <span title={absolute(report.as_of)}>at {time(report.as_of)}.</span> Who writes to whom, without the text of the messages.</p>
      </div>
      <div className="bsButtons">
        <button className="btn" title={frozen?'Show latest activity. Count includes all new network events.':'Freeze this view while agents continue working'}
          onClick={()=>setPause(frozen?null:{report,work})}>
          {frozen?<><Play size={16}/>Resume{delta>0?', '+formatNum(delta)+' new':''}</>:<><Pause size={16}/>Pause view</>}
        </button>
        <IconButton icon={RefreshCw} text="Refresh network" busy={busy} run={check}/>
      </div>
    </div>
    {report.mailbox&&report.mailbox.remaining<Math.max(15,report.mailbox.limit/10)&&
      <p className="hint" role="status">Local mailbox: {formatNum(report.mailbox.remaining)} of {formatNum(report.mailbox.limit)} spaces left.
        {' '}Each page must fit in full. Acknowledging a message keeps its history.</p>}
    {error&&<p className="errorBox" role="alert">Network refresh failed. Last available snapshot shown.</p>}
    {!error&&delayed&&!frozen&&<p className="hint" role="status">Last network update {elapsed(data.as_of,app.now)}. Counts reflect that snapshot.</p>}
    {missed&&<p className="hint" role="status">More events arrived than fit in the latest page. Resume to view the newest {data.events.length} events.</p>}
    <div className="filterRow">
      <div className="segmented" aria-label="Activity type">
        <button aria-pressed={!receipts} onClick={()=>setReceipts(false)}>Events <span>{events.length}</span></button>
        <button aria-pressed={receipts} onClick={()=>setReceipts(true)}>Deliveries <span>{deliveries.length}</span></button>
      </div>
      <span className="push"/>
      {!receipts&&<select aria-label="Event kind" value={kind} onChange={e=>setKind(e.target.value)}>
        <option value="">All event kinds</option>
        {[...kinds].filter(([id])=>counts.has(id)||kind===id).map(([id,item])=>
          <option key={id} value={id}>{item.label} ({counts.get(id)??0})</option>)}
      </select>}
      <select aria-label="Focus agent" value={selected} onChange={e=>setPerson(e.target.value)}>
        <option value="">All agents ({agents.size})</option>
        {report.agents.map(a=><option value={a.id} key={a.id}>{name(a.id)}, {pretty(a.role).toLowerCase()}</option>)}
      </select>
    </div>
    {agent&&<div className="bsFocus">
      <Person people={people} id={agent.id}/>
      <span>{pretty(agent.role)}</span>
      {agent.parent&&<span className="bsMain">Reports to <Person people={people} id={agent.parent}/></span>}
      <span>{formatNum(agent.pending)} pending locally</span>
      <span className="push"/>
      <IconButton icon={X} text="Clear agent focus" run={()=>setPerson('')}/>
    </div>}
    <div className="bsGrid">
      <div className="bsStream">
        {receipts&&<p className="caption">Messages to services outside this computer, such as Slack, and how far each one got.
          {drafts.length>0&&' '+drafts.length+' awaiting review.'} {deliveries.filter(d=>d.state==='submitted').length} awaiting a service receipt.</p>}
        <div className="bsRows" role="region" aria-label={title} key={JSON.stringify([receipts,selected,kind])}>
          {receipts?<Slice rows={deliveries} step={18} empty="No team deliveries to show."
            render={d=><Delivery row={d} people={people} controls={controls} saved={d===saved} key={d.id}/>}/>:
            <Slice rows={events} step={24} empty={kind||selected?'Nothing like that happened.':'Nothing happened yet. What agents tell each other shows up here.'}
              render={e=><EventRow key={e.seq} event={e} people={people} delivery={e.id?ledger.get(e.id):undefined}/>}/>}
        </div>
      </div>
      <aside className="bsDirectory" aria-label="Network directory" key={selected}>
        {!selected&&<TeammateWork rows={work} now={now}/>}
        <section>
          <div className="sectionHead"><h2>Routes</h2></div>
          <Slice rows={routes} step={5} empty="No agent has a route yet. A route is how a message reaches it, such as Slack."
            render={r=><div className="bsRoute" key={r.agent}>
              <div className="bsLine"><Person people={people} id={r.agent}/><State state={r.state}/></div>
              <div className="bsLine"><Transport id={r.transport}/>{r.checked_at!=null&&
                <small title={absolute(r.checked_at)}>Checked {elapsed(r.checked_at,now).toLowerCase()}</small>}</div>
              {shared&&!!r.awaiting_review&&<button className="link bsAwaiting"
                onClick={()=>{setPerson(r.agent);setReceipts(true)}}>{formatNum(r.awaiting_review)} awaiting review</button>}
            </div>}/>
        </section>
        <section>
          <div className="sectionHead"><h2>Devices</h2>
            <button className="link" disabled={stale} onClick={()=>setEditor({initial:report})}>Link computer</button>
          </div>
          <Slice rows={devices} step={5} empty="No computer is linked yet. Link one to say which agents can use it."
            render={d=><DeviceRow row={d} people={people} now={Math.max(app.now,data.as_of)} key={JSON.stringify([d.agent,d.kind,d.host])}
              edit={stale?undefined:()=>setEditor({initial:report,owner:d.agent})}/>}/>
          {devices.length>0&&<p className="caption">Reported means that a teammate said so. Measurements are of the whole computer and disappear after 45 seconds.</p>}
        </section>
      </aside>
    </div>
    {editor&&<DeviceEditor {...editor} app={app} label={name} stale={stale||data.head!==editor.initial.head}
      close={()=>setEditor(null)} refresh={check}/>}
    {review&&<SlackReview initial={review} app={app} stale={changed} close={()=>setReview(null)} refresh={check}/>}
  </section>
}
