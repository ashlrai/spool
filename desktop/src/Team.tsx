import { useEffect, useRef, useState } from 'react'
import {
  ArrowLeft, ArrowRight, ArrowUpRight, BookOpen, Bot, CheckCheck, ChevronRight, Copy, Eye, FileDiff, FileText, Inbox,
  LockKeyhole, Mail, MessageSquare, Network, Pencil, Plus, RefreshCw, Reply, Search,
  Play, Send, Trash2, UserRound, Users, X,
} from 'lucide-react'
import { Brand, identityMark } from './brands'
import { absolute, elapsed, formatNum, pretty, soloWriters, targetLabel, targetReady, workerName } from './model'
import { Dot, Empty, IconButton, Spin } from './ui'
import { Markdown } from './Reading'
import type { App } from './useSpool'
import { useReport } from './useReport'
import { TeamFocus } from './TeamFocus'
import { TeamRelay } from './TeamRelay'
import { TeamClient } from './TeamClient'
import { ProposalView } from './ProposalView'
import type { ExecutionTarget, InboxThread, Operation } from './types'
import './team.css'

type ReplyReceipt={run:string; writer:string; units:number; handoffs:number}
export type TeamReport={
  version:1; pool_sha256:string; enabled:boolean; share_all:boolean; revision:number
  agents:{id:string; role:string; provider:string; parent?:string; worker?:string; channel:string; pending:number}[]
  memories:{id:string; author:string; source:string; revision:number; updated_at:number; expires_at?:number; bytes:number; sha256:string}[]
  messages:{id:string; from:string; to:string; at:number; acknowledged_at?:number; reply_to?:string; receipt?:ReplyReceipt;job?:string;transport?:string;outbound?:boolean
    relay?:{transport:'slack';source:string;root:string;untrusted:true}}[]
  roster?:{state:string; hierarchy:string; observed_at:number; members:number; links:number; truncated:boolean}
}

type Agent=TeamReport['agents'][number]
type MemoryItem=TeamReport['memories'][number]
type Mail=TeamReport['messages'][number]
type Body={pool_sha256:string; id:string; text:string; sha256:string}
type Page='memory'|'mail'|'members'|'proposals'
type Panel={kind:'memory'; item?:MemoryItem; text?:string; forget?:boolean}|
  {kind:'message'; item?:Mail; text?:string; to?:string; reply?:string; threadRoot?:string; proof?:{sha256:string; revision:number}}
type Change=Extract<Operation,{op:'teamInit'|'teamSharing'|'teamRemember'|'teamForget'|'teamSend'}>|{op:'teamSync'}|{op:'teamAck'; id:string}
const encoder=new TextEncoder()
const validId=(id:string)=>/^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/.test(id)
const validText=(s:string,limit=4096)=>s.trim().length>0&&encoder.encode(s).length<=limit&&!/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(s)
const isExpired=(item:MemoryItem,now:number)=>item.expires_at!=null&&item.expires_at<=now
const channel=(id:string)=>id==='cli'?'CLI':id==='api'?'API':id==='grok-bot'?'Grok Bot':pretty(id)
const pending=(m:Mail)=>m.acknowledged_at==null
const operator='operator'
function alias(id:string){
  if(id===operator)return 'You'
  if(id==='leader')return 'Leader'
  if(/^gb-[a-f0-9]{32}$/.test(id))return 'Grok Bot · '+id.slice(3,9)
  const name=workerName(id)
  return typeof name==='string'?name:id
}

function Identity({id,members}:{id:string; members:Map<string,Agent>}){
  const member=members.get(id)
  const mark=identityMark(member?.provider,member?.worker)
  return <span className="tmIdentity" title={id}>
    {id===operator?<UserRound size={15}/>:mark?<Brand id={mark} size={20}/>:<Bot size={16}/>}
    <span>{alias(id)}</span>
  </span>
}

async function readEntry(app:App,pool:string,kind:'message'|'memory',id:string,limit=4096){
  const value=await app.call<Body>({op:'teamRead',id,kind})
  if(value.pool_sha256!==pool||value.id!==id||!/^[a-f0-9]{64}$/.test(value.sha256)||!validText(value.text,limit))return null
  return value
}

type TeamProps={app:App; thread?:InboxThread; back:(target?:InboxThread)=>void}
export function Team({app,thread,back}:TeamProps){
  if(!app.session?.access.trusted)return <Empty title="Inspect a trusted pool" body="Review this factory to manage local team memory."/>
  return <TeamView key={JSON.stringify([app.session.token,app.snapshot?.pool_sha256])} app={app} thread={thread} back={back}/>
}

function TeamView({app,thread,back}:TeamProps){
  const {data,error,busy,load}=useReport<TeamReport>(app,{op:'team'},10000)
  const [receipt,setReceipt]=useState<TeamReport|null>(null)
  // A poll started before a change may finish after its receipt. Never let
  // that older response hide the new mailbox or undo a sharing decision.
  const report=receipt&&data&&receipt.pool_sha256===data.pool_sha256&&receipt.revision>data.revision?receipt:data
  const [share,setShare]=useState(false)
  const [scope,setScope]=useState<number|null>(null)
  const [page,setPage]=useState<Page>(thread?'mail':'memory')
  const [query,setQuery]=useState('')
  const [filter,setFilter]=useState(thread?'thread':'all')
  const [limit,setLimit]=useState(40)
  const [panel,setPanel]=useState<Panel|null>(null)
  const [client,setClient]=useState(false)
  const [review,setReview]=useState(false)
  const [issue,setIssue]=useState('')
  const [notice,setNotice]=useState('')
  const [savedThread,setSavedThread]=useState<InboxThread>()
  const [working,setWorking]=useState(false)
  const lock=useRef(false)
  useEffect(()=>{
    if(page==='proposals'&&!report?.share_all)setPage('memory')
  },[page,report?.share_all])

  if(!report)return error?<div className="errorBox" role="alert">Team unavailable.
    <button className="link" disabled={busy} onClick={()=>void load({op:'team'})}>Reload team</button></div>:<Spin text="Reading team metadata…"/>
  const members=new Map(report.agents.map(a=>[a.id,a]))
  const inbox=report.messages.filter(m=>pending(m)&&m.to===operator).length
  const match=(...fields:(string|undefined)[])=>fields.join(' ').toLowerCase().includes(query.trim().toLowerCase())
  const memories=report.memories.filter(m=>match(m.id,m.author,m.source)).sort((a,b)=>b.updated_at-a.updated_at)
  const inThread=(m:Mail)=>thread&&thread.pool===report.pool_sha256&&m.id.startsWith('inbound-')&&
    m.reply_to===thread.root&&m.from===thread.agent&&m.to===operator
  const mail=report.messages.filter(m=>match(m.id,m.from,m.to,m.reply_to)&&
    (filter==='all'||(filter==='thread'&&inThread(m))||(filter==='inbox'&&m.to===operator)||(filter==='sent'&&m.from===operator)||(filter==='pending'&&pending(m))))
    .sort((a,b)=>b.at-a.at)
  const agents=report.agents.filter(a=>match(a.id,a.role,a.provider,a.parent,a.worker,a.channel))
  const total=page==='memory'?memories.length:page==='mail'?mail.length:agents.length
  const disabled=working||busy
  const roster=report.roster
  const mac=navigator.platform.includes('Mac')
  const canWrite=report.share_all&&report.agents.some(a=>a.id!==operator)
  const work=page==='mail'&&filter!=='thread'&&report.share_all?workOptions(app,report,members):[]
  function change(view:Page,folder='all'){
    setPage(view);setQuery('');setFilter(folder);setLimit(40);setIssue('');setNotice('')
  }
  function show(next:Panel|null){setPanel(next);setIssue('');setNotice('');setSavedThread(undefined)}

  // Bodies never enter the polling report or browser storage. Reveal a
  // single version on demand and discard it when the dialog closes.
  async function reveal(row:{kind:'memory';item:MemoryItem}|{kind:'message';item:Mail}){
    if(lock.current)return
    lock.current=true;setWorking(true);show(null)
    try{
      const limit=row.kind==='message'&&row.item.receipt?8192:4096
      const value=await readEntry(app,report!.pool_sha256,row.kind,row.item.id,limit)
      if(!value||(row.kind==='memory'&&value.sha256!==row.item.sha256)){
        setIssue('This entry changed. Refresh team metadata and open the entry again.')
        return
      }
      show({...row,text:value.text,...(row.kind==='message'?{proof:{sha256:value.sha256,revision:report!.revision}}:{})})
    }catch{setIssue('Unable to open this entry. Refresh team metadata and try again.')}
    finally{lock.current=false;setWorking(false)}
  }

  async function save(request:Change,message:string){
    if(lock.current||!data)return
    lock.current=true;setWorking(true);setIssue('');setNotice('')
    try{
      const result=await app.call<TeamReport>(request)
      if(result.pool_sha256!==data.pool_sha256||!result.enabled)throw Error()
      setReceipt(result);setScope(null)
      show(null)
      if(request.op==='teamSend'){
        change('mail','sent')
        const source=result.messages.find(m=>m.id===request.replyTo&&m.transport==='slack'&&m.from===request.to&&m.to===operator)
        const queued=result.messages.find(m=>m.id===request.id&&m.from===operator&&m.to===request.to&&m.reply_to===source?.id)
        if(source?.reply_to&&queued&&app.session)setSavedThread({agent:source.from,root:source.reply_to,
          draftId:queued.id,pool:result.pool_sha256,session:app.session.token})
      }
      if(request.op==='teamRemember'||request.op==='teamForget')change('memory')
      setNotice(message)
      await load({op:'team'})
    }catch{
      setIssue(request.op==='teamRemember'&&request.expect?
        'Update unconfirmed. Check the current revision before trying again.':
        'Change unconfirmed. Check the team metadata before retrying.')
      await load({op:'team'})
    }finally{lock.current=false;setWorking(false)}
  }
  return <section className="tm" aria-label="Team workspace">
    {!panel&&issue&&<div role="alert" className="errorBox">{issue}</div>}
    {error&&<div role="alert" className="errorBox">Team refresh failed. Showing previous metadata.</div>}
    {!report.enabled?<div className="tmSetup">
      <span className="tmSymbol"><BookOpen size={23}/></span>
      <h2>Give agents a shared record</h2>
      <p>Keep project decisions and handoffs with this factory. Choose who can read project memories.</p>
      <fieldset disabled={working}>
        <legend>Memory access</legend>
        <label><input type="radio" name="tmScope" checked={!share} onChange={()=>setShare(false)}/>
          <span><b>Local only</b><small>Keep memories out of provider requests and agent bridges.</small></span></label>
        <label><input type="radio" name="tmScope" checked={share} onChange={()=>setShare(true)}/>
          <span><b>All connected workers</b><small>Every team member can read project memories. Shared text may enter provider requests.</small></span></label>
      </fieldset>
      <button className="btn primary" disabled={disabled} onClick={()=>void save({op:'teamInit',shareAll:share},'Team initialized.')}>
        <Plus size={15}/>Initialize team</button>
      <p className="caption">After initialization, connect a teammate under Members → MCP setup.
        Local delivery and code proposals require sharing with all workers.</p>
    </div>:<>
      <div className="tmHeader">
        <span className="tmSymbol">{report.share_all?<Users size={20}/>:<LockKeyhole size={19}/>}</span>
        <div><h2>{report.share_all?'Shared with all workers':'Local memories'}</h2>
          <p className="caption">{report.share_all?'All team members can read project memories.':'Memories stay outside provider requests and agent bridges.'}</p>
        </div>
        <div className="push"/>
        {inbox>0&&<button className="tmPending" onClick={()=>change('mail','inbox')}><Inbox size={15}/>{inbox} for you</button>}
        <button className="btn" disabled={working} aria-expanded={scope!==null}
          onClick={()=>{show(null);setScope(scope===null?report.revision:null)}}>Sharing</button>
        <IconButton icon={RefreshCw} text="Refresh team metadata" busy={busy} disabled={working} run={()=>void load({op:'team'})}/>
      </div>
      {scope!==null&&<div className="tmSharing">
        <h3>{report.share_all?'Switch to local only?':'Share with all connected workers?'}</h3>
        {scope!==report.revision?<p role="alert">The team changed. Close and reopen Sharing to review the latest revision.</p>:
          report.share_all?<p>Stop sharing memories through agent bridges and provider requests. Disable local delivery to other members. Previously shared text cannot be recalled.</p>:
          <p>The team can access existing and future project memories. There are {report.memories.length} saved now. Shared text may enter provider requests. Local mail will be enabled.</p>}
        <div className="tmControls">
          <button className="btn" disabled={working} onClick={()=>setScope(null)}>Cancel</button>
          <button className="btn primary" disabled={disabled||scope!==report.revision||!!error}
            onClick={()=>void save({op:'teamSharing',shareAll:!report.share_all,revision:scope},'Sharing updated.')}>
            {report.share_all?'Keep local':'Share with all workers'}</button>
        </div>
      </div>}
      <div className="tmTabs" role="group" aria-label="Team views">
        <button onClick={()=>change('memory')} aria-pressed={page==='memory'}><BookOpen size={15}/>Memories <span>{report.memories.length}</span></button>
        <button onClick={()=>change('mail')} aria-pressed={page==='mail'}><Mail size={15}/>Local mailbox <span>{report.messages.length}</span></button>
        <button onClick={()=>change('members')} aria-pressed={page==='members'}><Users size={15}/>Members <span>{members.size}</span></button>
        {report.share_all&&<button onClick={()=>change('proposals')} aria-pressed={page==='proposals'}><FileDiff size={15}/>Code proposals</button>}
      </div>
      {notice&&<p className="tmNotice" role="status"><CheckCheck size={16}/>{notice}
        {savedThread&&report.share_all&&<button className="link" onClick={()=>back(savedThread)}>View deliveries <ArrowRight size={13}/></button>}</p>}
      {!report.share_all&&page!=='mail'&&<div className="tmStarter">
        <span>Connect a teammate under Members → MCP setup. To exchange code proposals, review Sharing first.
          Enabling it also shares existing memories with all workers.</span>
        {page!=='members'&&<button className="link" onClick={()=>change('members')}>View members <ArrowRight size={13}/></button>}
      </div>}
      {page==='proposals'?report.share_all&&!error&&<ProposalView app={app} team={report}/>:<>
      <div className="tmControls">
        <div className="search"><Search size={15}/>
          <input value={query} aria-label="Search team metadata" placeholder="Search metadata" onChange={e=>{setQuery(e.target.value);setLimit(40)}}/>
          {query&&<IconButton icon={X} text="Clear metadata search" run={()=>setQuery('')}/>}
        </div>
        {page==='mail'&&<select aria-label="Local mailbox filter" value={filter} onChange={e=>{setFilter(e.target.value);setLimit(40)}}>
          {thread&&<option value="thread">This Slack thread</option>}
          <option value="all">All messages</option><option value="inbox">For me</option>
          <option value="sent">Sent by me</option><option value="pending">Pending</option>
        </select>}
        <div className="push"/>
        {work.length>0&&<button className="btn" disabled={disabled||!!error}
          onClick={()=>{setScope(null);show(null);setReview(true)}}>
          <Play size={14}/>Review worker replies</button>}
        {page==='members'&&<button className="btn primary" disabled={disabled||!!error}
          onClick={()=>setClient(true)}><Brand id="mcp" size={20}/>MCP setup</button>}
        {page==='memory'?<button className="btn primary" disabled={working} onClick={()=>show({kind:'memory'})}>
          <Plus size={15}/>New memory</button>:page==='mail'?
          <button className="btn primary" disabled={working||!canWrite} onClick={()=>show({kind:'message'})}>
            <Pencil size={14}/>New message</button>:
          <button className="btn" disabled={disabled||!mac} onClick={()=>void save({op:'teamSync'},'Grok Bot roster checked.')}>
            <Brand id="grok-bot" size={20}/>Read Grok Bot roster</button>}
      </div>
      {page==='members'&&<div className="tmRoster">
        <Network size={16}/>
        {roster?<span><b>Grok Bot · {pretty(roster.state)}</b> · {roster.members} members · {roster.links} links · Hierarchy {pretty(roster.hierarchy).toLowerCase()}
          {roster.truncated&&' · Partial roster'} · {absolute(roster.observed_at)}</span>:
          <span>{mac?'Read the visible Grok Bot sidebar on this Mac. Only opaque member IDs are recorded.':'The Grok Bot sidebar reader requires macOS.'}</span>}
      </div>}
      {page==='mail'&&thread&&filter==='thread'&&<div className="tmControls tmThread">
        <button className="link" onClick={()=>back()}><ArrowLeft size={14}/>Deliveries</button>
        <Brand id="slack" size={20}/><b>{alias(thread.agent)}</b>
        <span className="caption">{formatNum(mail.length)} {mail.length===1?'reply':'replies'} · {thread.root}</span>
        <div className="push"/><button className="link" onClick={()=>change('mail','inbox')}>All replies for me</button>
      </div>}
      {page==='mail'&&filter!=='thread'&&<p className="caption">{report.share_all?'Local delivery only. You can inspect all mail and acknowledge messages addressed to you.':'Sending is disabled in local-only mode. Review Sharing to enable the mailbox.'}</p>}
      {page==='mail'&&app.snapshot&&Object.keys(app.snapshot.workers).every(id=>id==='search')&&
        <div className="tmStarter">
          <span>{app.snapshot.workers.search?'The offline search worker only solves its practice case.':'This factory has no enabled model.'} To get worker replies, create or open a factory with a local model.</span>
          <button className="link" onClick={()=>app.open({type:'factory'})}>Set up a local model <ArrowUpRight size={14}/></button>
        </div>}
      {!total?<Empty icon={page==='memory'?BookOpen:page==='mail'?Inbox:Users}
        title={query?'No matching metadata':page==='memory'?'No memories yet':page==='mail'?'No messages here':'No members reported'}
        body={query?'Try a different name or ID.':page==='memory'?'Save a decision, a constraint or a handoff for later.':
          page==='mail'?canWrite?'Choose another mailbox filter or write to a team member.':'Delivery requires team sharing and a recipient.':'Check the local roster.'}/>:
        <div className="tmList">
          {page==='memory'&&memories.slice(0,limit).map(item=>{
            const expired=isExpired(item,app.now)
            return <button key={item.id} className="tmRow" disabled={working}
              aria-label={(expired?'Review expired memory ':'Read memory ')+item.id}
              onClick={()=>expired?show({kind:'memory',item,forget:true}):void reveal({kind:'memory',item})}>
              <FileText size={17}/><span className="tmTitle"><b>{item.id}</b>
                <small>{pretty(item.source)} · Revision {item.revision} · {formatNum(item.bytes)} bytes</small></span>
              <Identity members={members} id={item.author}/>
              <span className="tmDate" title={absolute(item.updated_at)}>{expired?'Expired':elapsed(item.updated_at,app.now)}</span>
              {expired?<LockKeyhole size={15}/>:<Eye size={16}/>}
            </button>
          })}
          {page==='mail'&&mail.slice(0,limit).map(item=>
            <button key={item.id} className="tmRow" disabled={working}
              aria-label={'Read message '+item.id} onClick={()=>void reveal({kind:'message',item})}>
              {item.relay?<Brand id="slack" size={21}/>:item.reply_to?<Reply size={17}/>:<Mail size={17}/>}
              <span className="tmTitle"><span className="tmRoute"><Identity members={members} id={item.from}/>
                <ArrowRight size={14}/><Identity members={members} id={item.to}/></span>
                <small>{item.receipt?'Verified reply · ':item.relay?'External Slack copy · ':item.job?'Linked job · ':''}{item.id}{item.reply_to?' · Reply to '+item.reply_to:''}</small></span>
              <span className={'status '+(pending(item)?'blue':'good')}>
                <Dot tone={pending(item)?'blue':'good'}/>{pending(item)?'Pending':'Acknowledged'}</span>
              <span className="tmDate" title={absolute(item.at)}>{elapsed(item.at,app.now)}</span><Eye size={16}/>
            </button>)}
          {page==='members'&&agents.slice(0,limit).map(agent=>
            <div className="tmRow" key={agent.id}>
              <span className="tmTitle"><Identity members={members} id={agent.id}/>
                <small>{alias(agent.id).toLowerCase()!==agent.id.toLowerCase()&&agent.id+' · '}{pretty(agent.role)}{agent.parent?' · Reports to '+alias(agent.parent):''}</small></span>
              <span className="tmTitle"><span>{channel(agent.channel)}</span>
                {agent.worker&&<small>{app.snapshot?.workers[agent.worker]?
                  <button className="link" onClick={()=>app.open({type:'agent',id:agent.worker!})}>
                    {agent.worker}<ArrowUpRight size={13}/></button>:agent.worker}</small>}</span>
              <span className="tmDate">{formatNum(agent.pending)} pending</span>
              {agent.id!==operator?<IconButton icon={MessageSquare} text={'Write to '+agent.id} disabled={working||!canWrite}
                run={()=>show({kind:'message',to:agent.id})}/>:<UserRound size={16}/>}
            </div>)}
        </div>}
      {total>limit&&<button className="link" onClick={()=>setLimit(n=>n+40)}>Show more <ChevronRight size={14}/></button>}
      </>}
      <div className="tmFooter"><span>Metadata only until you open an entry</span><span>Team revision {report.revision}</span></div>
      {review&&<WorkDialog app={app} team={report} items={work} members={members} stale={!!error}
        refresh={()=>load({op:'team'})} close={()=>setReview(false)}
        openReply={item=>{setReview(false);void reveal({kind:'message',item})}}/>}
      {client&&<TeamClient app={app} team={report} accepted={setReceipt} refresh={()=>load({op:'team'})} close={()=>setClient(false)}/>}
      {panel&&<TeamDialog key={panel.kind+(panel.item?.id??'')} panel={panel} team={report} working={working}
        app={app} refresh={()=>load({op:'team'})} openReply={item=>void reveal({kind:'message',item})}
        accepted={setReceipt} save={save} issue={issue} now={app.now} show={show}/>}
    </>}
  </section>
}

type ReplyProps={app:App; team:TeamReport; refresh:()=>Promise<void>; openReply:(item:Mail)=>void}
type DialogProps=ReplyProps&{
  accepted:(team:TeamReport)=>void
  panel:Panel; working:boolean; issue:string; now:number
  save:(request:Change,message:string)=>void; show:(p:Panel|null)=>void
}
function TeamDialog({panel,team,working,issue,now,save,show,app,refresh,openReply,accepted}:DialogProps){
  const dialog=useRef<HTMLDialogElement>(null)
  const [shared]=useState(team.share_all)
  const [edit,setEdit]=useState(!panel.item)
  const [draft,setDraft]=useState(false)
  const [focusRoute,setFocusRoute]=useState<string[]|null>(null)
  const [forget,setForget]=useState(panel.kind==='memory'&&!!panel.forget)
  const [text,setText]=useState(panel.text??'')
  const [id,setId]=useState(()=>panel.item?.id??(panel.kind==='message'?'mail-'+crypto.randomUUID():''))
  const [to,setTo]=useState(panel.kind==='message'?panel.to??'':'')
  const memory=panel.kind==='memory'
  const entry=memory?panel.item:undefined
  const mail=memory?undefined:panel.item
  const reply=memory?undefined:panel.reply
  const threadRoot=memory?undefined:panel.threadRoot
  const slackDraft=!!threadRoot&&!!reply
  const bytes=encoder.encode(text).length
  const recipients=team.agents.filter(a=>a.id!==operator)
  const known=recipients.some(a=>a.id===to)
  const slackMessage=edit&&!memory&&(slackDraft||recipients.some(a=>a.id===to&&a.channel==='slack')||
    !!reply&&team.messages.some(m=>m.id===reply&&m.from===to&&m.transport==='slack'))
  // Slack counts Unicode code points, while the local mailbox limits UTF-8 bytes.
  const characters=slackMessage?Array.from(text).length:0
  const tooLong=characters>4000
  const title=focusRoute?'Ask leader':draft?'Review handoff draft':forget?'Forget memory':slackDraft?'Draft a Slack reply':edit?memory?entry?'Edit memory':'New memory':reply?'Reply locally':'New local message':
    memory?'Project memory':'Local message'
  const same=entry?team.memories.some(m=>m.id===entry.id&&m.sha256===entry.sha256&&m.revision===entry.revision&&(forget||!isExpired(m,now))):true
  const seen=mail?team.messages.find(m=>m.id===mail.id&&m.to===mail.to&&m.from===mail.from):null
  const stale=shared!==team.share_all||!same||!!mail&&!seen||slackDraft&&!team.messages.some(m=>
    m.id===reply&&m.from===to&&m.to===operator&&m.reply_to===threadRoot&&m.transport==='slack')
  const duplicate=!entry&&memory&&team.memories.some(m=>m.id===id)
  const recorded=!memory&&!mail&&team.messages.some(m=>m.id===id)
  const ready=!stale&&!recorded&&validId(id)&&!duplicate&&!tooLong&&validText(text)&&(memory||team.share_all&&known)&&(!entry||text!==panel.text)
  const mine=seen?.to===operator
  const service=seen?.relay?.transport??seen?.transport
  const parent=seen?.reply_to?team.messages.find(m=>m.id===seen.reply_to):undefined
  const replyOrigin=parent?.relay?.transport
  // A teammate's answer belongs to its local relay. Only the original
  // service-confirmed inbound ID can select the external thread.
  const forwarded=parent?.relay
  const source=mine&&team.share_all&&forwarded?.transport==='slack'&&parent?.from===operator&&parent.to===seen.from?
    team.messages.find(m=>m.id===forwarded.source&&m.transport==='slack'&&m.to===operator&&m.reply_to===forwarded.root&&
      team.messages.some(root=>root.id===forwarded.root&&root.from===operator&&root.to===m.from&&!root.reply_to)):undefined
  const waiting=!!focusRoute&&app.sending
  const close=()=>{if(!working&&!waiting)show(null)}
  useEffect(()=>{
    const d=dialog.current!
    d.showModal()
    return ()=>d.close()
  },[])
  useEffect(()=>{if(edit)dialog.current?.querySelector<HTMLElement>('[data-focus]')?.focus()},[edit])
  function submit(){
    if(!ready||working||!edit||forget)return
    if(memory)save({op:'teamRemember',id,text,shareAll:shared,...(entry?{expect:entry.sha256}:{})},entry?'Memory updated.':'Memory saved.')
    else save({op:'teamSend',id,text,to,...(reply?{replyTo:reply}:{})},
      slackDraft?'Saved locally for review. Nothing sent to Slack.':'Delivered to '+alias(to)+' in the local mailbox.')
  }
  return <dialog className="tmDialog" ref={dialog} aria-label={title}
    onKeyDown={e=>e.stopPropagation()} onCancel={e=>{e.preventDefault();close()}}>
    <div className="modalContent">
      <div className="modalTitle"><h2>{title}</h2><IconButton icon={X} text="Close private detail" disabled={working||waiting} run={close}/></div>
      {recorded?<p role="status" className="hint">Message ID {id} is already in the local mailbox. Close this draft to review its receipt.</p>:
        issue&&<div role="alert" className="errorBox">{issue}</div>}
      {stale?<div role="alert" className="errorBox">This entry changed or expired. Reopen it to read the latest version.</div>:
      draft&&seen?<HandoffDraft mail={seen} text={text} back={()=>setDraft(false)}/>:
      <div className="body">
        {forget&&entry?<><h3>{entry.id}</h3>
          <p>Remove revision {entry.revision} from this team’s project memory? Previously dispatched work and frozen requests retain their copies.</p>
        </>:edit?<>
          {memory?<><label className="field">Memory ID<input value={id} disabled={!!entry||working} autoComplete="off"
            spellCheck={false} data-focus={!entry||undefined} placeholder="build-notes" onChange={e=>setId(e.target.value)}/></label>
            {(!entry||duplicate)&&<p className={'caption'+(duplicate||id&&!validId(id)?' bad':'')}>
              {duplicate?'That ID exists. Open the existing memory to edit it.':
                'Use 1–64 letters, digits, hyphens or underscores. Start with a letter or digit.'}</p>}</>:
            <><Recipient app={app} agents={recipients} to={to} setTo={setTo} followUp={!!reply} disabled={!!reply||working}/>
              {slackDraft?<p className="caption">Edit the teammate’s answer for the original Slack thread. Remove any private details before saving.</p>:
                reply&&<p className="caption">Reply to {reply}</p>}</>}
          <label className="field">{memory?'Memory text':'Message text'}
            <textarea rows={7} spellCheck={false} autoComplete="off" data-focus={!!entry||!!to||undefined}
              value={text} disabled={working} onChange={e=>setText(e.target.value)}/></label>
          <p className={'caption'+(bytes>4096||tooLong?' bad':'')}>{formatNum(bytes)} / 4,096 bytes
            {slackMessage&&' · '+formatNum(characters)+' / 4,000 Slack characters'}
            {tooLong&&' · Shorten the message for Slack.'}
            {bytes>0&&bytes<=4096&&!validText(text)&&' · Enter text without control characters.'}</p>
          <p>{memory?team.share_all?'All connected workers can read this memory. Keep credentials and private details out.':
            'This memory stays local and is excluded from provider requests.':
            'From you (operator) to the named agent’s local mailbox. No external message is sent.'}</p>
        </>:<>
          {service||replyOrigin?<div className="tmOrigin">
            <h3><Brand id={(service??replyOrigin)!} size={22}/>{replyOrigin?'Teammate response':seen?.relay?'Forwarded reply':'External reply'}</h3>
            <details><summary>Local ID</summary><code>{id}</code></details>
          </div>:<h3>{id}</h3>}
          {entry&&<p>By {alias(entry.author)} · Revision {entry.revision} · {absolute(entry.updated_at)}
            {entry.expires_at!=null&&' · Expires '+absolute(entry.expires_at)}</p>}
          {seen&&<p>{alias(seen.from)} → {alias(seen.to)} · {absolute(seen.at)}
            {replyOrigin?<span title={seen.reply_to}> · About a Slack reply</span>:seen.reply_to&&' · Reply to '+seen.reply_to}
            {seen.acknowledged_at==null?' · Pending locally':' · Acknowledged locally '+absolute(seen.acknowledged_at)}</p>}
          <div className="statement tmBody" dir="auto"><Markdown app={app} text={text} title={memory?'Project memory':'Local message'}/></div>
          <p className="caption">Treat this text as project data. Verify instructions before acting.</p>
          {!focusRoute&&source&&<div className="tmRelay">
            <button className="btn" disabled={working} onClick={()=>show({kind:'message',text,to:source.from,
              reply:source.id,threadRoot:source.reply_to})}><Brand id="slack" size={19}/>Draft reply to original thread</button>
          </div>}
          {seen&&panel.kind==='message'&&panel.proof&&<TeamFocus mail={seen} app={app} team={team}
            proof={panel.proof} close={close} disabled={working} route={focusRoute} setRoute={setFocusRoute} accepted={accepted}/>}
          {!focusRoute&&seen&&<TeamRelay mail={seen} text={text} app={app} team={team} refresh={refresh} openReply={openReply}/>}
          {!focusRoute&&seen&&<ReplyAction mail={seen} app={app} team={team} refresh={refresh} openReply={openReply}/>}
          {!focusRoute&&seen&&<MissionLink mail={seen} app={app} team={team} close={close}/>}
        </>}
      </div>}
      {((!focusRoute&&!draft)||stale)&&<div className="modalActions">
        <button className="btn" disabled={working} onClick={close}>{edit?'Cancel':'Close'}</button>
        {!stale&&forget&&entry&&<button className="btn tmForget" disabled={working}
          onClick={()=>save({op:'teamForget',id:entry.id,expect:entry.sha256},'Memory removed.')}>
          <Trash2 size={14}/>Confirm removal</button>}
        {!stale&&!forget&&!edit&&entry&&<button className="btn tmForget" disabled={working}
          onClick={()=>setForget(true)}>Forget</button>}
        {!stale&&seen&&<button className="btn" disabled={working} onClick={()=>setDraft(true)}>
          <Pencil size={14}/>Prepare draft</button>}
        {!stale&&!forget&&(edit?<button className="btn primary" onClick={submit} disabled={working||!ready}>
          {memory?<><CheckCheck size={15}/>Save memory</>:slackDraft?<><Pencil size={15}/>Save local draft</>:<><Send size={15}/>Send locally</>}</button>:
          entry?<button className="btn primary" onClick={()=>setEdit(true)}><Pencil size={14}/>Edit memory</button>:
          mine&&seen&&<>
            {pending(seen)&&<button className="btn" disabled={working}
              onClick={()=>save({op:'teamAck',id},'Message acknowledged.')}><CheckCheck size={15}/>Acknowledge</button>}
            {team.share_all&&recipients.some(a=>a.id===seen.from)&&<button className="btn primary" disabled={working}
              onClick={()=>show({kind:'message',to:seen.from,reply:id})}><Reply size={15}/>Reply</button>}
          </>)}
      </div>}
    </div>
  </dialog>
}

// This is a plain-text clipboard export. It never opens a conversation,
// supplies an address, contacts a service or changes mailbox receipts.
function HandoffDraft({mail,text,back}:{mail:Mail; text:string; back:()=>void}){
  const [target,setTarget]=useState('')
  const [content,setContent]=useState(text)
  const [reviewed,setReviewed]=useState(false)
  const [result,setResult]=useState<'ready'|'copying'|'copied'|'failed'>('ready')
  const busy=result==='copying'
  const heading=target==='instinct'?'Spool handoff for Instinct':target==='grok'?'Spool handoff for Grok Bot':'Spool handoff'
  const select=useRef<HTMLSelectElement>(null)
  useEffect(()=>select.current?.focus(),[])
  function reset(){
    setReviewed(false)
    setResult('ready')
  }
  async function copy(){
    if(!target||!reviewed||!validText(content)||busy)return
    setResult('copying')
    try{
      await navigator.clipboard.writeText(heading+'\n\n'+content)
      setResult('copied')
    }catch{setResult('failed')}
  }
  return <>
    <div className="body">
      <button className="link tmReceipt" disabled={busy} onClick={back}>
        <ArrowLeft size={14}/>View local receipt · {mail.id}
      </button>
      <label className="field">Draft for
        <select ref={select} value={target} disabled={busy} onChange={e=>{setTarget(e.target.value);reset()}}>
          <option value="">Choose a destination</option>
          <option value="instinct">Instinct via iMessage</option>
          <option value="grok">Grok Bot</option>
          <option value="other">Another assistant</option>
        </select>
      </label>
      {target&&<>
        <div className="tmPreview">
          <div className="tmPreviewTitle">{target==='grok'?<Brand id="grok-bot" size={20}/>:<MessageSquare size={16}/>}{heading}</div>
          <textarea aria-label="Draft text" rows={6} value={content} spellCheck={false} autoComplete="off"
            disabled={busy} onChange={e=>{setContent(e.target.value);reset()}}/>
        </div>
        {!validText(content)&&<p className="bad">Enter up to 4,096 bytes of plain text.</p>}
        <label className="checkRow">
          <input type="checkbox" checked={reviewed} disabled={busy} onChange={e=>setReviewed(e.target.checked)}/>
          <span><b>I reviewed the heading and text for this destination.</b>
            <small>Remove private details before copying to the system clipboard.</small></span>
        </label>
      </>}
      <p className="caption">Only the heading and draft text are copied. The local message stays unchanged. External delivery and completion remain unverified.</p>
      {result==='copied'&&<p role="status" className="tmNotice"><CheckCheck size={16}/>Draft copied. Nothing was sent.</p>}
      {result==='failed'&&<p role="alert" className="errorBox">Clipboard unavailable. Select the reviewed text to copy it manually.</p>}
    </div>
    <div className="modalActions">
      <button className="btn" disabled={busy} onClick={back}>Back</button>
      <button className="btn primary" disabled={!target||!reviewed||!validText(content)||busy} onClick={()=>void copy()}>
        <Copy size={14}/>Copy draft</button>
    </div>
  </>
}

type ResponseRun={status:string; id:string; units:number; writer?:string; reply_id?:string; handoffs?:number}
// Suppress duplicate clicks across tab changes in this webview. The engine
// owns durable reservation and replay checks. Never retain a message body.
const responseHolds=new Map<string,'running'|'unconfirmed'|'awaiting'>()
function responseKey(app:App,id:string){
  return JSON.stringify([app.session?.token,app.snapshot?.pool_sha256,id])
}

function workerBlock(app:App,worker:string,solo:Set<string>){
  const s=app.snapshot!
  const w=s.workers[worker]
  if(w.billing==='api')return 'API workers are unavailable for local replies.'
  if((w.remote||w.peer||w.billing!=='local')&&(!app.session?.access.allIn||!s.all_in))return 'This worker needs all-in access.'
  if(!solo.has(worker))return 'A solo route with a readiness check is required.'
  const capacity='Waiting for worker capacity. Refresh usage and probes to check again.'
  if(w.funding.paused||!(w.funding.funded>=1&&w.funding.free_slots>=1))return capacity
  if(!w.target)return w.state==='blocked'||w.blocked?capacity:''

  // Offline status stops at health::authorize before it can check a declared
  // target. Allow review only. Both reply commands still require --live.
  const o=w.observation
  const checked=o?.checked_at??s.as_of
  const now=Math.floor(Date.now()/1000)
  if(app.readError||!(checked<=s.as_of&&s.as_of<=now&&now-checked<30))
    return 'The target check is stale. Refresh usage and probes to check again.'
  if(o?.state==='unknown')return 'Target status unknown. Refresh usage and probes to check again.'
  const offline=s.live===false&&w.state==='blocked'&&w.blocked==='execution target requires --live: '+worker
  if(offline&&(!o||o.state==='available'&&o.evidence==='worker_ready'))return ''
  return targetReady(s,w)?'':'Target unavailable or unconfirmed. Refresh usage and probes to check again.'
}

function targetReview(target:ExecutionTarget,live:boolean){
  return targetLabel(target)+(live?' · Will recheck before dispatch':' · Live check required')
}

function Recipient({app,agents,to,setTo,disabled,followUp}:{
  app:App; agents:Agent[]; to:string; setTo:(id:string)=>void; disabled:boolean; followUp:boolean
}){
  const s=app.snapshot!
  const solo=new Set(soloWriters(s))
  function route(agent:Agent){
    if(followUp&&agent.worker)return ['Mailbox only','Thread replies stay in the mailbox. Start a new message to request a worker call.']
    if(agent.id==='leader')return ['Leader context','The next leader turn can include this pending handoff. Sending leaves it in the mailbox.']
    const id=agent.worker
    if(!id||!Object.hasOwn(s.workers,id))return ['Mailbox only','This contact has no enabled worker. A teammate can pick up the message locally.']
    if(id==='search')return ['Practice only','The search worker solves a practice case. It cannot answer messages.']
    const blocked=workerBlock(app,id,solo)
    if(blocked)return ['Mailbox only',blocked]
    const w=s.workers[id]
    const cost=formatNum(w.units)+(w.units===1?' unit':' units')
    const hint='After sending, open the message in Sent by me to review one '+(w.remote||w.peer?'remote ':w.billing==='local'?'local ':'')+'call with '+alias(id)+' for '+cost+'.'
    return w.target?['Live check required',hint+' '+targetReview(w.target,s.live)+'.']:['Worker reply',hint]
  }
  const choices=agents.map(agent=>({agent,info:route(agent)}))
  const current=choices.find(c=>c.agent.id===to)
  return <>
    <label className="field">Recipient<select value={to} disabled={disabled} data-focus={!to||undefined}
      onChange={e=>setTo(e.target.value)} aria-describedby="tm-recipient-hint">
      <option value="">Select a team member</option>
      {choices.map(({agent,info})=><option key={agent.id} value={agent.id}>{agent.id} · {info[0]}</option>)}
    </select></label>
    <p className="caption" id="tm-recipient-hint" role="status">{current?.info[1]??'Worker replies require separate approval. Sending queues a message locally.'}</p>
  </>
}

function MissionLink({mail,app,team,close}:{mail:Mail;app:App;team:TeamReport;close:()=>void}){
  if(!app.session?.access.trusted||app.snapshot?.pool_sha256!==team.pool_sha256)return null
  const job=mail.job
  if(job){
    const status=app.snapshot.queue.jobs.find(j=>j.id===job)?.status
    return <div className="tmRun"><b>Engineering job{status?' · '+pretty(status):''}</b>
      <button className="link" onClick={()=>{close();app.open({type:'job',id:job})}}>Open queue receipt <ChevronRight size={14}/></button>
    </div>
  }
  const worker=team.agents.find(a=>a.id===mail.to)?.worker
  if(!team.share_all||!worker||worker==='search'||!Object.hasOwn(app.snapshot.workers,worker)||
     !pending(mail)||mail.from!==operator||mail.receipt||mail.relay||mail.reply_to||
     mail.id.startsWith('inbound-')||responseHolds.has(responseKey(app,mail.id)))return null
  return <section className="tmRelay" aria-label="Engineering mission">
    <b><FileText size={15}/>Need a verified code change?</b>
    <p className="caption">Choose a trusted mission with <code>{worker}</code> in <code>allow_resources</code>. Review the checks and budget before queueing. The message stays in the mailbox.</p>
    <button className="btn" disabled={app.pendingOp} onClick={()=>{
      void app.preview({op:'chooseTeamMission',poolSha256:team.pool_sha256,messageId:mail.id,revision:team.revision},close)
    }}>Choose mission <ChevronRight size={14}/></button>
  </section>
}

function ReplyAction({mail,app,team,refresh,openReply}:ReplyProps&{mail:Mail}){
  const key=responseKey(app,mail.id)
  const [running,setRunning]=useState(false)
  const hold=responseHolds.get(key)
  const reply=team.messages.find(m=>m.reply_to===mail.id&&m.from===mail.to&&m.to===operator&&m.receipt)
  const receipt=mail.receipt??reply?.receipt
  if(receipt)return <div className="tmRun">
    <span className="tmNotice"><CheckCheck size={16}/>Verified reply · {alias(receipt.writer)}</span>
    <small>{!receipt.handoffs&&'1 call · '}{formatNum(receipt.units)} {receipt.units===1?'unit':'units'} · {receipt.handoffs} {receipt.handoffs===1?'handoff':'handoffs'}</small>
    <p className="caption">Spool checked the response format. Review factual claims independently.</p>
    {reply&&<button className="link" onClick={()=>openReply(reply)}>Open verified reply <ChevronRight size={14}/></button>}
  </div>
  if(mail.from!==operator||mail.reply_to||mail.relay||mail.job)return null
  if(running||hold==='running')return <p role="status" className="hint">Checking one worker reply…</p>
  if(hold)return <p role="status" className="hint">{hold==='awaiting'?'Waiting for the local reply receipt.':
    'Response unconfirmed.'} Refresh team metadata to check this handoff. It will not be run again here.</p>
  const recipient=team.agents.find(a=>a.id===mail.to)
  const worker=recipient?.worker
  const s=app.snapshot,access=app.session?.access
  if(!worker||!s||!pending(mail)||!access?.trusted||!team.share_all||!Object.hasOwn(s.workers,worker))return null
  const w=s.workers[worker]
  const blocked=workerBlock(app,worker,new Set(soloWriters(s)))
  async function run(){
    if(blocked||responseHolds.has(key))return
    responseHolds.set(key,'running');setRunning(true)
    try{
      const result=await app.call<ResponseRun>({op:'teamRespond',id:mail.id})
      responseHolds.set(key,result.status==='verified'&&result.writer===worker&&result.reply_id?'awaiting':'unconfirmed')
    }catch{responseHolds.set(key,'unconfirmed')}
    finally{
      await Promise.all([refresh(),app.pull()])
      setRunning(false)
    }
  }
  return <div className="tmRun">
    {blocked?<small>{blocked}</small>:<>
      <b>1 funded call · {formatNum(w.units)} {w.units===1?'unit':'units'}</b>
      {w.target&&<small>{targetReview(w.target,s.live)}</small>}
      <p className="caption">The worker receives this message, relevant shared memories and a pool and queue summary. Reply only. No tool actions or purchases.</p>
      <button className="btn primary" onClick={()=>void run()}>
        <span className="tmRunMark"><Brand id={identityMark(recipient.provider,worker)??''} size={19}/></span>
        {w.target?'Check and run with':'Run with'} {alias(worker)}</button>
    </>}
  </div>
}

type WorkItem={id:string; agent:string; worker:string; units:number; billing:string; remote:boolean; at:number; target?:ExecutionTarget|null}
type Outcome={message_id:string; agent:string; status:string; reason?:string; reply_id?:string}
type WorkResult={
  pool_sha256:string; revision:number; eligible:number; omitted:number; attempted:number; verified:number
  held:number; deferred:number; restored:number; units:number; results:Outcome[]
}

function workOptions(app:App,team:TeamReport,members:Map<string,Agent>){
  const s=app.snapshot
  if(!team.enabled||!team.share_all||!app.session?.access.trusted||!s||s.pool_sha256!==team.pool_sha256)return []
  const solo=new Set(soloWriters(s))
  const answered=new Set(team.messages.filter(m=>m.receipt&&m.reply_to).map(m=>m.reply_to))
  const options:WorkItem[]=[]
  for(const m of team.messages){
    if(!pending(m)||m.from!==operator||m.to===operator||m.to==='leader'||m.receipt||m.reply_to||m.relay||m.job||
      m.id.startsWith('inbound-')||answered.has(m.id)||responseHolds.has(responseKey(app,m.id)))continue
    const worker=members.get(m.to)?.worker
    if(!worker||!Object.hasOwn(s.workers,worker)||workerBlock(app,worker,solo))continue
    const w=s.workers[worker]
    options.push({id:m.id,agent:m.to,worker,units:w.units,billing:w.billing,remote:!!(w.remote||w.peer),at:m.at,target:w.target})
  }
  return options.sort((a,b)=>a.at-b.at||a.id.localeCompare(b.id))
}

const confirmed=(r:Outcome)=>r.status==='verified'||r.status==='restored'
const preflight=new Set(['probe_required','capacity','access_or_model','no_solo_action','queue_receipt'])
const notStarted=(r:Outcome)=>r.status==='held'&&preflight.has(r.reason??'')
const holdReasons=new Map([
  ['capacity','Waiting for account capacity'],['access_or_model','Check worker access or model'],
  ['probe_required','Readiness check required'],['no_solo_action','Solo route required'],
  ['delivery_pending','Local delivery pending'],['unsettled','Unsettled reservation'],
  ['claimed','Already claimed'],['existing_turn','Existing turn'],['interrupted','Interrupted'],
  ['queue_receipt','Already in the queue. Reopen the factory to restore the link.'],
  ['reply_conflict','Conflicting reply'],['unverified_receipt','Receipt needs verification'],
])

// Deferred IDs are omitted from results. Infer them only when the entire
// reviewed set is accounted for and no historical holds were truncated.
function outcomes(raw:WorkResult,rows:WorkItem[],hash:string,revision:number){
  const expected=new Map(rows.map(r=>[r.id,r.agent]))
  const actual=new Map<string,Outcome>()
  const replies=new Set<string>()
  for(const r of raw.results){
    if(actual.has(r.message_id)||!expected.has(r.message_id)||r.agent!==expected.get(r.message_id)||
      typeof r.status!=='string')throw Error()
    if(confirmed(r)){
      if(typeof r.reply_id!=='string'||!validId(r.reply_id)||replies.has(r.reply_id))throw Error()
      replies.add(r.reply_id)
    }
    actual.set(r.message_id,r)
  }
  const {attempted,verified,restored,held,deferred,units}=raw
  if(raw.pool_sha256!==hash||raw.revision!==revision||raw.eligible!==rows.length||raw.omitted!==0||
    ![attempted,verified,held,deferred,restored,units].every(n=>Number.isSafeInteger(n)&&n>=0)||
    actual.size+deferred!==rows.length||attempted<verified||attempted>verified+held-raw.results.filter(notStarted).length||
    raw.results.filter(r=>r.status==='verified').length!==verified||
    raw.results.filter(r=>r.status==='restored').length!==restored||
    verified+restored+held!==actual.size)throw Error()
  return actual
}

type WorkProps=ReplyProps&{items:WorkItem[]; members:Map<string,Agent>; stale:boolean; close:()=>void}
function WorkDialog({app,team,items,members,stale,refresh,close,openReply}:WorkProps){
  const allIn=!!(app.session?.access.allIn&&app.snapshot?.all_in)
  const [scope]=useState(()=>({revision:team.revision,hash:team.pool_sha256,allIn,items}))
  const [ids,setIds]=useState<string[]>([])
  const [confirm,setConfirm]=useState(false)
  const [query,setQuery]=useState('')
  const [limit,setLimit]=useState(32)
  const [reading,setReading]=useState('')
  const [body,setBody]=useState<{id:string; text?:string}|null>(null)
  const [running,setRunning]=useState(false)
  const [failed,setFailed]=useState(false)
  const [done,setDone]=useState<{summary:WorkResult; results:Map<string,Outcome>}|null>(null)
  const dialog=useRef<HTMLDialogElement>(null)
  const started=useRef(false)
  const selected=scope.items.filter(r=>ids.includes(r.id))
  const available=new Map(items.map(r=>[r.id,r]))
  const matches=(r:WorkItem)=>JSON.stringify(available.get(r.id))===JSON.stringify(r)
  const changed=stale||!team.share_all||!app.session?.access.trusted||team.pool_sha256!==scope.hash||
    team.revision!==scope.revision||scope.allIn!==allIn||selected.some(r=>!matches(r))
  const filtered=scope.items.filter(r=>[r.id,r.agent,r.worker].join(' ').toLowerCase().includes(query.toLowerCase().trim()))
  const rows=confirm?selected:filtered.slice(0,limit)
  const units=selected.reduce((n,r)=>n+r.units,0)
  const count=selected.length
  const locked=running||!!reading
  const ready=!changed&&!locked&&count>0&&count<=8
  const title=done?'Reply results':failed?'Check your mailbox':running?'Running worker replies':confirm?'Confirm worker replies':'Choose worker replies'
  useEffect(()=>{
    const d=dialog.current!
    d.showModal()
    return ()=>d.close()
  },[])
  async function inspect(id:string){
    if(body?.id===id){setBody(null);return}
    setReading(id);setBody(null)
    try{setBody({id,text:(await readEntry(app,scope.hash,'message',id))?.text})}
    catch{setBody({id})}
    finally{setReading('')}
  }
  async function run(){
    if(!confirm||!ready||started.current||selected.some(r=>responseHolds.has(responseKey(app,r.id))))return
    started.current=true
    setRunning(true);setBody(null)
    const messages=selected.map(r=>r.id)
    const agents=[...new Set(selected.map(r=>r.agent))]
    for(const id of messages)responseHolds.set(responseKey(app,id),'running')
    try{
      const summary=await app.call<WorkResult>({op:'teamWork',poolSha256:scope.hash,revision:scope.revision,agents,messages})
      const results=outcomes(summary,selected,scope.hash,scope.revision)
      for(const id of messages){
        const key=responseKey(app,id)
        const row=results.get(id)
        if(!row||notStarted(row))responseHolds.delete(key)
        else responseHolds.set(key,confirmed(row)?'awaiting':'unconfirmed')
      }
      setDone({summary,results})
    }catch{
      for(const id of messages)responseHolds.set(responseKey(app,id),'unconfirmed')
      setFailed(true)
    }finally{
      await Promise.all([refresh(),app.pull()])
      setRunning(false)
    }
  }
  const reviewing=!running&&!done&&!failed
  return <dialog className="tmDialog tmWork" ref={dialog} aria-label={title}
    onKeyDown={e=>e.stopPropagation()} onCancel={e=>{e.preventDefault();if(!running)close()}}>
    <div className="modalContent">
      <div className="modalTitle"><h2>{title}</h2><IconButton icon={X} text="Close worker review" disabled={running} run={close}/></div>
      <div className="body" key={title}>
        <div className="tmWorkScope">
          <b>{scope.allIn?'All-in access':'Local compute only'}</b>
          <span title={scope.hash}>Pool {scope.hash.slice(0,8)} · Revision {scope.revision}</span>
        </div>
        {failed?<p role="alert" className="errorBox">Results unconfirmed. Check the local mailbox and reservations. No automatic retry.</p>:
          done?<WorkSummary summary={done.summary}/>:running?<p role="status" className="hint">Checking {count} selected requests with their assigned workers…</p>:
          changed?<p role="alert" className="errorBox">The team or worker availability changed. Close and reopen the review before running any replies.</p>:
          confirm?<p>Each worker receives its selected message, relevant shared memories and a pool and queue summary. {count===1?'One call can run.':'Up to '+Math.min(count,4)+' calls can run at once.'} Replies only. No tool actions or purchases.</p>:
          <p>Select up to eight pending messages you wrote. Only requests with a funded solo worker appear. View the text locally before running a reply.</p>}
        {reviewing&&!confirm&&!changed&&scope.items.length>8&&<div className="search"><Search size={15}/>
          <input aria-label="Find eligible messages" placeholder="Find a message, agent or worker" value={query}
            onChange={e=>{setQuery(e.target.value);setLimit(32)}}/></div>}
        {(!reviewing||!changed)&&<div className="tmWorkList">
          {rows.map(r=>{
            const checked=ids.includes(r.id)
            const receipt=done?.results.get(r.id)
            const reply=receipt&&confirmed(receipt)?team.messages.find(m=>m.id===receipt.reply_id&&m.receipt&&
              m.from===r.agent&&m.reply_to===r.id&&m.to===operator):undefined
            return <div className="tmRequest" key={r.id} data-selected={checked&&!confirm}>
              <div className="tmWorkLine">
                <label>
                  {!confirm&&<input type="checkbox" checked={checked} aria-label={'Select '+r.id+' for '+r.agent}
                    disabled={locked||!matches(r)||(!checked&&count>=8)}
                    onChange={()=>setIds(old=>old.includes(r.id)?old.filter(id=>id!==r.id):old.length<8?[...old,r.id]:old)}/>}
                  <span><b>{r.id}</b><span className="tmRoute"><Identity id={r.agent} members={members}/>
                    {alias(r.agent).toLowerCase()!==r.agent.toLowerCase()&&<small>{r.agent}</small>}
                    {r.agent!==r.worker&&<small>via {r.worker}</small>}
                    {reviewing&&r.target&&<small>{targetReview(r.target,app.snapshot?.live===true)}</small>}</span></span>
                </label>
                <span className="tmCost">{r.remote?'SSH · ':''}{pretty(r.billing)} · {formatNum(r.units)} {r.units===1?'unit':'units'}</span>
                {reviewing&&<IconButton icon={body?.id===r.id?X:Eye} text={(body?.id===r.id?'Hide':'Inspect')+' message '+r.id}
                  disabled={!!reading} run={()=>void inspect(r.id)}/>}
              </div>
              {reviewing&&body?.id===r.id&&(body.text?<div className="statement tmBody" dir="auto"><Markdown app={app} text={body.text} title="Local message"/></div>:
                <p role="alert" className="bad">Unable to verify this message. Check its local record.</p>)}
              {done&&<div className="tmWorkResult">
                {receipt&&confirmed(receipt)?<>
                  <span className="good"><CheckCheck size={14}/>{receipt.status==='verified'?'Verified':'Restored'}</span>
                  {reply?<button className="link" aria-label={'Open reply to '+r.id} disabled={running} onClick={()=>openReply(reply)}>Open reply <ChevronRight size={14}/></button>:
                    <small>Waiting for local receipt</small>}
                </>:<span className="warn">{receipt?'Held · '+(holdReasons.get(receipt.reason??'')??'Check local state'):'Deferred · No call started'}</span>}
              </div>}
            </div>
          })}
          {!rows.length&&<p className="caption">No matching requests</p>}
          {!confirm&&filtered.length>limit&&<button className="link" onClick={()=>setLimit(n=>n+32)}>Show more requests</button>}
        </div>}
      </div>
      <div className="modalActions">
        {reviewing&&!changed&&<span className="secondary" aria-live="polite">
          {count} of 8 selected · Up to {formatNum(units)} {units===1?'unit':'units'}</span>}
        {reviewing&&confirm&&!changed?<button className="btn" disabled={locked} onClick={()=>{setBody(null);setConfirm(false)}}>Back</button>:
          <button className="btn" disabled={running} onClick={close}>{reviewing&&!changed?'Cancel':'Close'}</button>}
        {reviewing&&!changed&&(confirm?<button className="btn primary" disabled={!ready} onClick={()=>void run()}>
          <Play size={14}/>Run {count} {count===1?'reply':'replies'}</button>:
          <button className="btn primary" disabled={!ready} onClick={()=>{setBody(null);setConfirm(true)}}>Review selected <ArrowRight size={14}/></button>)}
      </div>
    </div>
  </dialog>
}

function WorkSummary({summary:s}:{summary:WorkResult}){
  return <div className="tmWorkSummary" role="status">
    <b>{s.verified} verified · {s.restored} restored · {s.held} held · {s.deferred} deferred</b>
    <span>{s.attempted} attempted · {formatNum(s.units)} {s.units===1?'unit':'units'}</span>
    <p className="caption">Verified replies passed format checks. Review factual claims independently. Nothing retries automatically.</p>
  </div>
}
