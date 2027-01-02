import { useEffect, useRef, useState } from 'react'
import { Check, ChevronRight, Clipboard, Copy, Download, FileDiff, GitFork, Layers3, ListOrdered, ListTodo, MessageSquareText, Play, Plus, RefreshCw, Search, Settings2, Smartphone, type LucideIcon } from 'lucide-react'
import { Brand } from './brands'
import { inventory, isCredit, kinds, linksOf, nodeStates, ownLimit, readAt, ties, timesLeft, why } from './inventory'
import { numbered, placeOf, places } from './layout'
import { absolute, allWork, assignmentWhy, count, currentJobs, duration, elapsed, endOf, formatNum, jobSays, jobsOf, jobTitle, lastUsed, meterName, modelName, otherCapabilities, outdated, percent, pretty, readingValid, recent, runName, running, shortId, staleQueue, targetLabel, targetReady, tones, until, views, waits, workerName, workerState, workName } from './model'
import { hostIn, hostName, isSignIn, loginOf, ownLogin } from './names'
import { ConnectSheet, CreditSheet } from './Connect'
import { OfferSheet } from './Offers'
import { KeySheet } from './Keys'
import { RowMark } from './Resources'
import { AddJob, LeaderOrder, NewFactory, Review, Settings, SetupGuide, WorkControls } from './Factory'
import { SwitchFactory } from './Factories'
import { leaderPart, whoAnswers } from './Leader'
import { CheckRow, Detail, Dot, Empty, Host, JobModels, JobName, JobWorkers, Kbd, MeterName, Modal, Spin, State, Status, Switch, WorkerLabel, WorkerMark, WorkerNames, ResourceName, placeIcons } from './ui'
import { PhoneAccess } from './Phone'
import { Alone, want } from './Inbox'
import { heldQuestion } from './jobResponsibility'
import { useDraft } from './lasting'
import { LeftNote, NoteBar, NoteList, ReviseBar, takesNotes, useLineNotes, useNotes } from './Notes'
import { Diff } from './Diff'
import { TalkSheet } from './Talk'
import { TraceView } from './Trace'
import { Markdown } from './Reading'
import type { App } from './useSpool'
import { LeftoversForm } from './Leftovers'
import type { Case, Challenge, Details, Issue, Job, Page, Sheet, TopologyReport, Worker } from './types'
import type { Did } from './types'
import { useReport, type Report } from './useReport'

function Ties({app,id,report}:{app:App;id:string;report?:TopologyReport|null}){
  const s=app.snapshot!,links=report?linksOf(report).get(id)??[]:[]
  return links.length>0&&<div className="formSection"><h3>Tied to</h3><div className="ties">{links.map(({node,relation,out},i)=>{
    const worker=node.kind==='worker'?node.id.slice(7):'',w=s.workers[worker],state=w?workerState(s,worker,w):nodeStates[node.state]?.[1]
    return <button key={i} onClick={()=>app.open(worker?{type:'agent',id:worker,report}:{type:'node',id:node.id,report:report!})}>
      <span>{ties[relation]?.[out?0:1]??pretty(relation)}</span><b>{worker?<><WorkerMark id={worker} of="model" size={16}/>{workerName(worker)}</>:node.label}</b>{state&&<small>{state}</small>}</button>})}</div></div>
}
function NodeDetail({app,id,report}:{app:App;id:string;report:TopologyReport}){
  const node=report.nodes.find(n=>n.id===id),row=inventory(app.snapshot!,report).find(r=>r.node?.id===id)
  if(!node)return null
  // A provider capability is not the pool's separately declared cloud target.
  const hostedGuide=node.kind==='cloud'&&node.id===`cloud:${node.provider}`&&
    ['claude','codex','devin','grok'].includes(node.provider??'')&&['detected','documented'].includes(node.state)?
    'https://spoolsf.com/docs/hosted#sessions-in-the-cloud':null
  const host=row?.kind==='computer',mode=row?.mode??'idle',{remaining_bps:left,reset_at:end,observed_at:seen}=node
  const facts=[...node.evidence.map(line=>line.replace(/ · /g,', ').replace(/\.$/,'').replace(/^./,c=>c.toUpperCase())),left!=null&&node.state!=='stale'&&percent(left/100)+' left',end&&(node.kind==='account'?'Ends in ':'Resets in ')+until(end,app.now),seen&&'Seen '+elapsed(seen,app.now).toLowerCase()].filter(Boolean)
  return <Modal app={app} own title={row?.name??node.label}>
    <div className="body">
      <div className="between"><span className="inlineName">{row?<RowMark row={row}/>:<Brand id={node.provider||node.label} size={20}/>}{row?kinds[row.kind]:pretty(node.kind)}{row?.host&&' on '+hostIn(row.host)}</span>
        {row&&<span className={'status '+tones[mode]}><Dot tone={tones[mode]}/>{row.state}</span>}</div>
      {mode==='signin'?<SignIn app={app} provider={node.provider} host={row!.host}/>:row?.kind==='api'?
        <p className="hint">{mode==='idle'&&'No agent of this factory uses '}<code>{node.label}</code>{mode==='idle'&&' yet'}. Spool shows only the name of a key, never its value.</p>:
        host&&!seen?<p className="hint">Its load has not been read. Turn on Monitor connected computers in Settings to see it here.</p>:
        node.state==='stale'?<p className="hint">This reading is old. Choose Check now before you rely on it.</p>:
        hostedGuide?<div className="hint">
          <p>{node.state==='detected'?'A CLI on one of your computers advertises this feature.':'The provider documents this.'} Nothing here shows that it is set up. A separate hosted worker must be declared; this is not a configured route, live session or account authorization.</p>
          <p>{node.provider==='claude'||node.provider==='codex'?'The supplied hosted adapter uses subscription billing. Track the plan limits and check paid overflow before using it.':'The supplied hosted adapter uses credit billing. This does not establish included personal usage.'}</p>
          <p className="caption">{hostedGuide}</p><button className="link" onClick={()=>void app.copy(hostedGuide)}>Copy hosted session setup guide</button>
        </div>:node.state==='documented'&&<p className="hint">The provider documents this. Nothing here shows that it is set up.</p>}
      {facts.length>0&&<p>{facts.join('. ')}.</p>}
      <Ties app={app} id={id} report={report}/>
    </div>
    <div className="modalActions"><button className="btn" onClick={()=>app.navigate(host?'compute':'integrations')}>{host?'Open compute':'Open connections'}</button></div>
  </Modal>
}
/** Spool opens a terminal for it where it can. Everywhere else a person types the command. */
function SignIn({app,provider,host,worker}:{app:App;provider?:string|null;host?:string|null;worker?:Worker}){
  const [copied,setCopied]=useState(false),[tried,setTried]=useState<{says?:string;failed?:string}>({}),command=loginOf(provider,host),own=worker&&ownLogin(worker)
  const e=app.snapshot?.inbox?.entries.find(e=>isSignIn(e,provider,host,worker?.sign_in)),press=e?.answers.find(a=>a.id==='signin')
  if(e&&press){
    const doing=tried.says??e.doing?.says,failed=tried.failed??e.failed
    const open=async()=>{
      let failed
      setTried({says:press.doing})
      try{await app.call({op:'answer',ids:e.id,answer:press.id})}catch(e){failed=e instanceof Error?e.message:String(e)}
      await app.pull();setTried({failed})
    }
    return <>{failed&&!doing&&<p className="hint warn" role="alert">That did not work: {failed}</p>}
      <p className="hint" role="status">{doing??<>{e.why} <button className="link" onClick={()=>app.requireTrust()&&void open()}>{press.label}</button></>}</p></>
  }
  if(own)return <p className="hint">Sign in again with <code>{own}</code> in a terminal, in the folder of this factory. Then choose Check now.</p>
  return <p className="hint">Sign in again in a terminal on {hostIn(hostName(host))}, then choose Check now. {command&&<><code>{command}</code> <button className="link" onClick={async()=>setCopied(await app.copy(command))}>{copied?'Copied':'Copy'}</button></>}</p>
}
/** With which model this agent does which kind of work, and what it tries beside that. */
function LatestWork({app,id}:{app:App;id:string}){
  const {data}=useReport<Report&{work:Did[]}>(app,{op:'models'})
  const rows=data?.work.filter(r=>r.worker===id&&r.state!=='left')??[]
  const say=(r:Did)=>(r.model??'Model not known')+': '+formatNum(r.succeeded)+' of '+formatNum(r.jobs)+' went well, about '+duration(r.usual_ms/1000)+' each'
  return rows.length>0&&<div className="formSection"><h3>Latest work</h3>{[...new Set(rows.map(r=>r.kind))].map(kind=>
    <Detail key={kind} label={kind.startsWith('improve-')?'Improve .'+kind.slice(8)+' files':pretty(kind)}>
      {rows.filter(r=>r.kind===kind).map(r=><div key={r.model}>{r.state==='tried'&&'Tries '}{say(r)}</div>)}</Detail>)}</div>
}
function AgentDetail({app,id,report}:{app:App;id:string;report?:TopologyReport|null}){
  const s=app.snapshot!, w=s.workers[id]
  if(!w)return s.disabled_workers[id]?<Modal app={app} own title={workerName(id)}><div className="body"><p>Turned off in the pool file. Remove <code>"disabled": true</code> from <code>{id}</code> there to use it again.</p>
    <Ties app={app} id={'worker:'+id} report={report}/></div></Modal>:<Modal app={app} title="Agent unavailable"><p className="body">Reopen the pool to see its current agents.</p></Modal>
  const jobs=currentJobs(s).filter(j=>j.writer===id)
  // The route of an agent alone, with its own name, says nothing new.
  const routes=Object.entries(s.actions).filter(([name,a])=>(a.readers.length||name!==id)&&(a.writer===id||a.readers.includes(id)))
  const row=inventory(s,null).find(r=>r.worker===id)!,g=s.groups[w.group],near=Object.keys(s.workers).filter(k=>k!==id&&s.workers[k].group===w.group)
  const capabilities=otherCapabilities(w),[reason,help]=why(s,id,w),own=ownLimit(s,w.group),now=jobsOf(s,id)
  const offers=s.accounts?.find(a=>a.workers.includes(id))?.models?.map(m=>m.name)??[]
  const targetKinds={hosted_session:'hosted session',vm:'VM',serverless:'serverless',computer:'computer use'}
  const placement=w.target?' · configured '+targetKinds[w.target.kind]+' target':' on '+hostIn(row.host!)
  const stale=staleQueue(s,app.readError)
  const known=(n:number|undefined):n is number=>typeof n==='number'&&Number.isSafeInteger(n)&&n>=0
  const show=(n:number|undefined)=>known(n)?formatNum(n):'Unknown'
  const free=w.funding?.free_slots, places=w.slot_limit
  return <Modal app={app} own title={workerName(id)}>
    <div className="body">
      <div className="between"><span className="inlineName"><WorkerMark id={id} of="account" size={20}/>{kinds[row.kind]}{placement}</span><span className="inlineName"><State id={id} s={s}/><Switch name={workerName(id)} on={!w.off} run={on=>void app.turn(id,on)}/></span></div>
      {w.off?<p className="hint">Turned off on this computer. It finishes what it is doing and gets no new jobs. The leader may still ask it.</p>:
        row.mode==='signin'?<SignIn app={app} provider={w.provider} host={w.peer} worker={w}/>:reason&&<p className="hint">{reason}. {help}</p>}
      {now.length>0&&<Detail label="Works on"><span className="resourceNames">{now.map(j=><button className="link" key={j.id} title={j.id} onClick={()=>{if(app.requireTrust())app.open({type:'job',id:j.id})}}><JobName id={j.id}/></button>)}</span></Detail>}
      {w.target&&<><Detail label="Launch host"><Host name={w.peer}/></Detail><Detail label="Execution target">{targetLabel(w.target)}</Detail></>}
      {w.target?.accelerator&&<Detail label="Hardware request">{w.target.accelerator}, {targetReady(s,w)?'matched by probe':'unconfirmed'}</Detail>}
      {(w.uses?.words??w.model)&&<Detail label="Model"><span title={w.uses?.model??w.model??undefined}>{w.uses?.words??modelName(w.model!)}</span></Detail>}
      {offers.length>1&&<Detail label="Its account offers">{offers.slice(0,8).join(', ')}{offers.length>8&&' and '+(offers.length-8)+' more'}</Detail>}
      {w.windows.length>0&&<Detail label="Allowances"><span className="resourceNames">{w.windows.map(k=>{
        const r=s.windows[k],used=r?lastUsed(r,app.now):null,end=r&&endOf(r),old=used!==null&&!readingValid(r,app.now)
        return <MeterName key={k} id={k} s={s}>{meterName(k)}{used===null?', no reading':', '+percent(100-used)+' left'+(old?', '+readAt(r,app.now).toLowerCase():'')+(r?.unbegun&&!old?', has not started':end&&end>app.now?(isCredit(k,r)?', ends in ':', resets in ')+until(end,app.now):'')}</MeterName>})}</span></Detail>}
      {own&&<Detail label="Your limit for Spool">{own.text} left</Detail>}
      {near.length>0&&<Detail label="Shares limits with"><WorkerNames ids={near}/></Detail>}
      {jobs.length>0&&<Detail label="Jobs">{formatNum(jobs.filter(j=>j.status==='verified').length)} verified of {formatNum(jobs.length)}</Detail>}
      <LatestWork app={app} id={id}/>
      {routes.length>0&&<div className="formSection"><h3>Routes</h3>
        {routes.map(([name,a])=><div className="routeSummary" key={name}><b>{name}</b>
          <span className="resourceNames">{a.readers.length>0&&<><WorkerNames ids={a.readers}/> → </>}<WorkerLabel id={a.writer}/></span>
          {s.eligible_actions[name]&&<Check size={16} className="good" aria-label="Can start now"/>}</div>)}
      </div>}
      <details className="record"><summary><ChevronRight size={16}/>Details</summary>
        <Detail label="Group"><ResourceName id={w.group}>{w.group}, {pretty(w.billing).toLowerCase()}</ResourceName></Detail>
        {!!capabilities.length&&<Detail label="Capabilities">{capabilities.join(', ')}</Detail>}
        <Detail label="Context">{formatNum(w.context_bytes)} bytes per request</Detail>
        <Detail label="Cost">{w.units} {w.units===1?'unit':'units'} per call</Detail>
        <Detail label="Configured group slots">{show(g?.slots)}</Detail>
        <Detail label="Reserved group places">{stale?'Unknown':show(g?.active)}</Detail>
        <Detail label="Effective group places">{!stale&&known(free)&&known(places)&&free<=places?show(free)+' of '+show(places)+' free':'Unknown'}</Detail>
        <Detail label="Estimated funded calls">{!stale&&known(w.funding?.funded)?timesLeft(w.funding.funded):'Unknown'}</Detail>
        {stale&&<p className="caption warn" role="status">Last reading only. Current places and funding unknown.</p>}
        <p className="caption">Group places include Spool's reservations, not observed provider sessions. Funding is a pool estimate, not a provider concurrency entitlement.</p>
        {g&&<Detail label="Used so far">{formatNum(g.used)} {g.used===1?'unit':'units'}</Detail>}
        <Detail label="Last check">{w.observation?pretty(w.observation.evidence)+', '+elapsed(w.observation.checked_at,app.now).toLowerCase():w.probe?'Not lately':'It has none'}</Detail>
      </details>
      <Ties app={app} id={'worker:'+id} report={report}/>
    </div>
    <div className="modalActions"><button className="btn" onClick={()=>app.navigate('usage')}>Show usage</button>
      <button className="btn primary" onClick={()=>app.navigate('queue',id)}>View work</button></div>
  </Modal>
}

function JobSheet({app,job:j,diff,focus}:{app:App;job:Job;diff:boolean;focus?:string}){
  const [tab,setTab]=useState(diff&&j.status==='verified'?'diff':focus!==undefined?'trace':'details')
  const [details,setDetails]=useState<Details>()
  const [patch,setPatch]=useState<string>()
  const file=app.session?.file,written=useLineNotes(file,j.id),note=useDraft(file,'note.'+j.id)
  const lines=useRef<HTMLDivElement>(null)
  const [failure,setFailure]=useState('')
  const {notes,failure:noteFailure,setNotes}=useNotes(app,j)
  const loaded=tab==='notes'||tab==='trace'||(tab==='details'?!!details:!!patch)
  const call=app.call
  useEffect(()=>{
    let alive=true
    async function get(){
      setFailure('')
      if(tab==='notes'||tab==='trace')return
      try{
        if(tab==='details'){
          const d=await call<Details>({op:'describe',id:j.id});if(alive)setDetails(d)
        }else{
          const data=await call<{patch:string}>({op:'patch',id:j.id});if(alive)setPatch(data.patch)
        }
      }catch(e){if(alive)setFailure(String(e))}
    }
    void get()
    return()=>{alive=false}
  },[call,tab,j.id,j.status])
  const save=()=>app.perform(async()=>{
    const out=await call<{file:string}|null>({op:'save',kind:'patch',id:j.id})
    if(out){app.close();app.tell('Saved '+out.file)}
  })
  const community=details?.family==='community-pace'||j.id.startsWith('community-')
  const s=app.snapshot!, question=!outdated(s,j)&&!j.cancels?heldQuestion(s,j,app.now,app.readError):null,
    says=question&&question.state!=='confirmed'?'The job receipt says held; the current question and decision owner are unconfirmed.':jobSays(s,j),
    // Of a changed file the sentence above says it.
    why=!waits.includes(j.status)&&j.reason!=='input_changed'&&assignmentWhy(s,j),asker=question?.state==='confirmed'?question.entry.from:undefined,
    asked=asker&&(asker===j.writer&&j.uses?workName(asker,j):workerName(asker))
  return <Modal app={app} own title={jobTitle(j.id)} wide>
    <div className="body">
      <div className="jobMeta"><Status state={j.status}/>
        <JobWorkers job={j}/>{j.status==='running'&&!j.away&&j.calling&&<span>{j.calling.role==='reader'?'reviewing':'writing'}, attempt {j.calling.step}, {duration(app.now-j.calling.at)}</span>}
        {j.units>0&&<span>{count(j.units,'unit')}</span>}{j.handoffs>0&&<span>{j.handoffs} {j.handoffs===1?'handoff':'handoffs'}</span>}</div>
      <JobModels job={j}/>
      <div className="segmented">
        <button aria-pressed={tab==='details'} onClick={()=>setTab('details')}>Mission</button>
        {(takesNotes(j)||!!j.notes)&&<button aria-pressed={tab==='notes'} onClick={()=>setTab('notes')}>Notes{!!j.notes&&<span>{j.notes}</span>}</button>}
        <button disabled={!j.binding} aria-pressed={tab==='trace'} onClick={()=>setTab('trace')}>Trace</button>
        {j.status==='verified'&&<button aria-pressed={tab==='diff'} onClick={()=>setTab('diff')}><FileDiff size={16}/>Patch</button>}
      </div>
      {waits.includes(j.status)&&<div className="waitReading">
        {staleQueue(s,app.readError)&&<span className="warn" role="status">Last reading only. Current status unknown.</span>}
        <span>Job receipt from {j.pool_sha256!==s.pool_sha256?'an earlier pool':j.updated_at>0&&j.updated_at<=s.as_of?elapsed(j.updated_at,app.now).toLowerCase():'an unknown time'}</span>
        <button className="link" onClick={()=>void app.pull()}>Refresh job status</button>
      </div>}
      {says&&<p className="hint">{says}{j.pending&&(outdated(s,j)||j.status==='uncertain'&&!j.until)&&<> Once its agent has stopped, <code>spool settle {j.run} --workers-stopped</code> gives it up.</>}</p>}
      {question&&<section aria-label="Decision evidence">
        {question.state==='confirmed'?<>
          <Detail label="Requester">{asker?<span title={asker}>{asker}{asked!==asker&&` (${asked})`}</span>:'Not recorded'}</Detail>
          <Detail label="Asked">{question.at!==null?<span title={absolute(question.at)}>{elapsed(question.at,app.now)}</span>:'Time not recorded'}</Detail>
          <Detail label="Decision needed">Human answer. Named decision owner not recorded.</Detail>
          <p className="hint">{question.entry.ask}</p>
          <p className="hint">{question.entry.why}</p>
          <button className="btn" onClick={()=>{want(question.entry.id);app.navigate('overview')}}>Open question in Inbox</button>
        </>:<>
          <p className="hint">{question.state==='stale'?'The Inbox reading is old or unavailable.':question.state==='ambiguous'?'More than one current question matches this job.':'No current matching question is recorded.'} Refresh the job status before deciding.</p>
          {Number.isSafeInteger(s.as_of)&&s.as_of>0&&s.as_of<=app.now&&<Detail label="Snapshot recorded">{absolute(s.as_of)}</Detail>}
          <button className="btn" disabled={app.working} onClick={()=>void app.pull()}>Refresh job status</button>
        </>}
      </section>}
      {failure?<div className="errorBox">{failure}</div>:!loaded?<Spin text="Reading the job…"/>:
      tab==='notes'?<NoteList app={app} job={j} notes={notes} failure={noteFailure}/>:tab==='diff'?<Diff ref={lines} patch={patch!} marked={written.place?[...written.notes,written.place]:written.notes}
        pick={community?undefined:written.pick}/>:tab==='trace'?<TraceView app={app} run={j.run} live={j.status==='running'} focus={focus}/>:details&&<>
        <div className="statement"><Markdown app={app} text={details.goal} title="Goal"/></div>
        {jobTitle(j.id)!==j.id&&<Detail label="Job ID"><code>{j.id}</code></Detail>}
        {j.revises&&<Detail label="Revises"><code>{j.revises}</code></Detail>}
        <Detail label="Kind of work">{details.family}</Detail>
        <Detail label="May change">{details.writable.join(', ')}</Detail>
        <Detail label="Agents">{details.resources?.length?<WorkerNames ids={details.resources}/>:'Any that can do it'}</Detail>
        {why&&<Detail label={j.reason==='execution_error'?'What broke':'Why this agent'}>{why}</Detail>}
        <Detail label="Budget">{j.units} of {count(details.budget,'unit')}, up to {count(details.attempts,'attempt')}</Detail>
        <Detail label="Updated">{absolute(j.updated_at)}</Detail>
        {j.candidate_sha256&&<Detail label="Hash of the change"><code>{j.candidate_sha256}</code></Detail>}
      </>}
    </div>
    {!takesNotes(j)?<LeftNote app={app} draft={note}/>:!community&&<NoteBar app={app} job={j} notes={notes} draft={note} sent={n=>{setNotes(n);setTab('notes')}}/>}
    {tab==='diff'&&patch&&!community&&<ReviseBar app={app} job={j} lines={written} back={()=>lines.current?.focus()}/>}
    <div className="modalActions">
      {j.status==='verified'&&community&&<button className="btn" onClick={()=>app.perform(async()=>{
        const item=await call<Case>({op:'export',id:j.id});app.open({type:'case',item,job:j.id})
      })}><GitFork size={16}/>Public case</button>}
      {j.status==='verified'&&<button className="btn primary" disabled={app.pendingOp} onClick={save}><Download size={16}/>Save patch</button>}
      {j.status==='held'&&!j.pending&&<button className="btn" onClick={()=>app.control('retry',j.id)}>Try again</button>}
      {!j.cancels&&(j.status==='running'||[...waits,'held'].includes(j.status)&&!j.pending)&&<button className="btn" onClick={()=>app.control('cancel',j.id)}>Cancel job</button>}
      {j.status!=='verified'&&<button className="btn" onClick={app.close}>Close</button>}
      {!running(s)&&!outdated(s,j)&&waits.includes(j.status)&&
        <button className="btn primary" onClick={()=>app.open({type:'work'})}>{s.queue.paused?'Allow new work':'Run queue'}</button>}
    </div>
  </Modal>
}

/** A job that a session does on its maker's computers. What Spool knows of it is on GitHub. */
function SessionSheet({app,job:j,issue}:{app:App;job:Job;issue:Issue}){
  const {calling:c}=j,[copied,setCopied]=useState(''),at=c?.at??j.updated_at
  const knownTime=Number.isSafeInteger(at)&&at>0&&at<=app.now
  return <Modal app={app} own title={jobTitle(j.id)}>
    <div className="body">
      <div className="jobMeta"><span>Recorded status</span><Status state={j.status}/><JobWorkers job={j}/></div>
      <JobModels job={j}/>
      <Detail label={c?'Request recorded':'Ledger time'}>{knownTime?<span title={absolute(at)}>{elapsed(at,app.now)}</span>:'Not recorded'}</Detail>
      <Detail label="Last recorded status">{issue.status}</Detail>
      <p className="hint">Current provider activity is not confirmed by this receipt. A job can stay recorded here whether or not its cloud session is still running.</p>
      {!issue.session&&<p className="hint">No session link is recorded. This does not establish whether the session began.</p>}
      <Detail label={'Issue '+issue.id}>{issue.title}</Detail>
    </div>
    <div className="modalActions">{([['session',issue.session],['pull request',issue.pull]] as const).map(([what,url])=>url&&
      <button className="btn" key={what} onClick={async()=>{if(await app.copy(url))setCopied(what)}}>
        {copied===what?<Check size={14} aria-label="Copied"/>:<Copy size={14}/>}Copy link to {what}</button>)}</div>
  </Modal>
}

function ChallengeDetail({app,challenge:c}:{app:App;challenge:Challenge}){
  const [budget,setBudget]=useState(3)
  const [resources,setResources]=useState<string[]>([])
  const [copied,setCopied]=useState(false)
  const agents=Object.keys(app.snapshot?.workers??{}).filter(id=>id!=='search')
  const connected=app.session?.access.trusted&&agents.length>0
  const demo=()=>app.perform(async()=>{
    const item=await app.call<Case>({op:'demo',challenge:c.id})
    app.open({type:'case',item})
  })
  return <Modal app={app} own title={c.title}>
    <div className="body">
      <p className="statement">{c.description}</p>
      <div className="hint">{c.goal}</div>
      <p>Anyone can solve this prompt. Copy it to a teammate or use a connected worker. The result must pass a local replay.</p>
      <button className="btn" onClick={async()=>setCopied(await app.copy(c.prompt||c.goal))}><Clipboard size={16}/>{copied?'Prompt copied':'Copy prompt'}</button>
      {c.status==='open'&&connected&&<div className="formSection">
        <h3>Route through this factory</h3>
        <div className="choiceGrid">{agents.map(id=><CheckRow key={id} title={<WorkerLabel id={id}/>} checked={resources.includes(id)}
          onChange={v=>setResources(v?[...resources,id]:resources.filter(k=>k!==id))}/>)}</div>
        <label className="field">Maximum units<input type="number" min={1} max={1000} value={budget} onChange={e=>setBudget(Number(e.target.value))}/></label>
      </div>}
      {c.status==='covered'&&<p className="good">This build already includes a checked example. Replay it offline or choose an open challenge.</p>}
    </div>
    <div className="modalActions"><button className="btn" disabled={app.pendingOp} onClick={demo}><Play size={16}/>Run local example</button>
      {c.status==='open'&&connected?
        <button className="btn primary" disabled={!resources.length||!Number.isInteger(budget)||budget<1||budget>1000||app.pendingOp} onClick={()=>app.preview({op:'prepare',challenge:c.id,resources,budget})}>Preview mission</button>:
        !app.session?<button className="btn primary" onClick={()=>app.practice(c.id)}>Try offline</button>:
        c.status==='open'?<button className="btn primary" onClick={()=>app.open({type:'factory'})}>Connect workers</button>:null}
    </div>
  </Modal>
}
function CaseDetail({app,item,job}:{app:App;item:Case;job?:string}){
  const [copied,setCopied]=useState(false)
  const [saved,setSaved]=useState('')
  const evidence=item.evidence
  const [first,second]=evidence.counts??['Worker A','Worker B']
  const status=app.catalog?.challenges.find(c=>c.id===item.challenge)?.status
  const save=(format:'json'|'patch')=>app.perform(async()=>{
    setSaved('')
    const out=await app.call<{file:string}|null>(job?
      {op:'save',id:job,kind:format==='json'?'contribution':'contributionPatch'}:
      {op:'saveCheckedCase',caseSha256:item.case_sha256,format})
    if(out)setSaved(format==='json'?'Saved verified JSON.':'Saved contribution patch.')
  })
  return <Modal app={app} title="Verified contribution" wide>
    <div className="body">
      <div className="miniHeader good"><Check size={16}/><b>{item.challenge}</b><span>{evidence.change}</span></div>
      <div className="tableWrap"><table><thead><tr><th>{evidence.counts?'Result':'Call allocation'}</th><th>{first}</th><th>{second}</th>{evidence.shared_units&&<th>Shared units</th>}</tr></thead>
        <tbody>{(['before','after'] as const).map((side,i)=><tr key={side}><td>{pretty(side)}</td><td>{evidence[side][0]}</td><td>{evidence[side][1]}</td>{evidence.shared_units&&<td>{evidence.shared_units[i]}</td>}</tr>)}</tbody></table></div>
      <p>The four values <code>[{item.values.join(', ')}]</code> and their replay evidence stay on this device until you share them.</p>
      {status==='open'?<p>Save JSON for independent replay. With Git installed, you can also save a patch for the public test suite. Check it against the latest checkout before submitting.</p>:
        status==='covered'&&<p>This build already covers the challenge. You can still save JSON for independent replay.</p>}
      <pre className="packet">{JSON.stringify(item,null,2)}</pre>
    </div>
    <div className="modalActions">
      {saved&&<span className="secondary" role="status">{saved}</span>}
      <button className="btn" onClick={async()=>setCopied(await app.copy(JSON.stringify(item,null,2)))}><Copy size={16}/>{copied?'Copied':'Copy case'}</button>
      <button className="btn" disabled={app.pendingOp} onClick={()=>save('json')}>Save JSON</button>
      {status==='open'&&<button className="btn primary" disabled={app.pendingOp} onClick={()=>save('patch')}>Save contribution patch</button>}
    </div>
  </Modal>
}

/** Two can have the same name, and then `of` tells them apart. */
type Command={of?:string;name:string;note?:string;also?:string;key:string;icon?:LucideIcon;worker?:string;run:()=>void}
// What these pages were called before, or hold, so older words still find them.
const before:Partial<Record<Page,string>>={overview:'overview fleet topology map',queue:'work queue jobs',changes:'patches',agents:'agents workers accounts keys',integrations:'integrations sign-ins',memory:'agents team',network:'agents',spend:'costs money tokens prices',community:'challenges'}
function CommandMenu({app}:{app:App}){
  const [value,setValue]=useState('')
  const [chosen,setChosen]=useState({of:'',at:0})
  const list=[...(Object.keys(views) as Page[]).map(page=>{
      const place=placeOf(page),at=numbered.indexOf(page)
      return {name:views[page],icon:place?placeIcons[place]:page==='updates'?RefreshCw:GitFork,note:place&&places[place]!==views[page]?places[place]:'',also:before[page],key:at<0?'':String((at+1)%10),run:()=>app.navigate(page)}}),
    {name:'New job',icon:Plus,key:'N',run:()=>{if(app.requireTrust())app.open({type:'add'})}},
    {name:'Settings',icon:Settings2,key:',',run:()=>app.open({type:'access'})},
    {name:'Switch factory',icon:Layers3,key:'',run:()=>app.open({type:'switch'})},
    {name:'Phone access',icon:Smartphone,key:'',run:()=>{if(app.session?.changed||app.requireTrust())app.open({type:'phone'})}},
    {name:'Leader order',icon:ListOrdered,key:'',run:()=>app.open({type:'route'})},
    {name:'Refresh usage and probes',icon:RefreshCw,key:'R',run:()=>{app.close();void app.pull(true)}},
    {name:'Message the leader',icon:MessageSquareText,key:'L',run:()=>{app.close();leaderPart(app,'leader-message')?.focus()}},
    {name:'Choose who answers',icon:ListOrdered,key:'J',run:()=>{app.close();whoAnswers(app)}},
    ...Object.keys(app.snapshot?.workers??{}).map(id=>({of:'agent '+id,worker:id,name:workerName(id),note:id,key:'',run:()=>app.open({type:'agent',id})})),
    ...recent(app.snapshot?allWork(app.snapshot):[]).map(j=>({of:'job '+j.id,icon:ListTodo,name:jobTitle(j.id),note:[shortId(j.id),pretty(j.status).toLowerCase()].filter(x=>x!==jobTitle(j.id)).join(', '),key:'',run:()=>{if(app.requireTrust())app.open({type:'job',id:j.id})}}))
  ].filter((a:Command)=>{const text=[a.name,a.note,a.also].join(' ').toLowerCase();return value.toLowerCase().split(/\s+/).every(word=>text.includes(word))}) as Command[]
  const more=list.splice(60).length
  // The chosen line stays the same one when jobs begin and end meanwhile, also the first, before anybody pressed a key.
  const idOf=({of,name}:Command)=>of??name,setIndex=(at:number)=>setChosen({of:idOf(list[at]),at})
  const same=list.findIndex(item=>idOf(item)===chosen.of),index=same<0?Math.max(0,Math.min(chosen.at,list.length-1)):same
  if(same<0&&list.length)setIndex(index)
  return <Modal app={app} title="Search and commands">
    <div className="body">
      <label className="search wideSearch"><Search size={16}/><input type="search" aria-label="Search views, agents and jobs" placeholder="Search views, agents and jobs…" data-focus value={value}
        role="combobox" aria-expanded={list.length>0} aria-controls="commands" aria-activedescendant={list.length?'option-'+index:undefined} onChange={e=>{setValue(e.target.value);setChosen({of:'',at:0})}}
        onKeyDown={e=>{
          // The same key press must not reach the button that gets focus back.
          if(e.key==='Enter'){e.preventDefault();list[index]?.run()}
          if((e.key==='ArrowDown'||e.key==='ArrowUp')&&list.length){e.preventDefault()
            const next=(index+(e.key==='ArrowDown'?1:-1)+list.length)%list.length;setIndex(next)
            document.getElementById('option-'+next)?.scrollIntoView({block:'nearest'})
          }
        }}/></label>
      <div className="commands" id="commands" role="listbox" aria-label="Results">{list.map(({icon:Icon,...item},i)=><button type="button" role="option" aria-selected={index===i} tabIndex={-1} key={idOf(item)} id={'option-'+i} className={index===i?'focused':''} onMouseMove={()=>setIndex(i)} onClick={item.run}>
        {item.worker?<WorkerMark id={item.worker} of="model" size={20}/>:Icon&&<Icon size={16}/>}<span title={item.name}>{item.name}</span>{item.note&&<small>{item.note}</small>}
        {item.key&&<Kbd command>{item.key}</Kbd>}</button>)}</div>
      {!list.length&&<Empty title="No matches" body="Try a worker name or job ID."/>}
      {more>0&&<p className="caption" role="status">{formatNum(more)} more. Type more of the name.</p>}
    </div>
  </Modal>
}

export function Sheets({app,sheet}:{app:App;sheet:Sheet}){
  switch(sheet.type){
    case 'factory':return <NewFactory app={app} starter={sheet.starter}/>
    case 'switch':return <SwitchFactory app={app}/>
    case 'access':return <Settings app={app}/>
    case 'route':return <LeaderOrder app={app}/>
    case 'leftovers':return <LeftoversForm app={app}/>
    case 'phone':return <PhoneAccess app={app}/>
    case 'add':return <AddJob app={app}/>
    case 'setup':return <SetupGuide app={app} setup={sheet.setup}/>
    case 'connect':return <ConnectSheet key={sheet.account.id} app={app} {...sheet}/>
    case 'offer':return <OfferSheet app={app} {...sheet}/>
    case 'credit':return <CreditSheet app={app} {...sheet}/>
    case 'keys':return <KeySheet app={app} {...sheet}/>
    case 'work':return <WorkControls app={app}/>
    case 'alone':return <Alone app={app}/>
    case 'draft':return <Review app={app} draft={sheet.draft}/>
    case 'agent':return <AgentDetail app={app} id={sheet.id} report={sheet.report}/>
    case 'talk':return <TalkSheet app={app} id={sheet.id}/>
    case 'node':return <NodeDetail key={sheet.id} app={app} id={sheet.id} report={sheet.report}/>
    case 'case':return <CaseDetail app={app} item={sheet.item} job={sheet.job}/>
    case 'challenge':return <ChallengeDetail app={app} challenge={sheet.challenge}/>
    case 'command':return <CommandMenu app={app}/>
    case 'trace':return <Modal app={app} own title={runName(sheet.run)} wide><div className="body"><TraceView app={app} run={sheet.run} focus={sheet.call}/></div></Modal>
    case 'job':{
      const job=app.snapshot&&allWork(app.snapshot).find(j=>j.id===sheet.id)
      return job?.away?<SessionSheet app={app} job={job} issue={job.away}/>:job?<JobSheet key={job.id} app={app} job={job} diff={!!sheet.diff} focus={sheet.call}/>:<Modal app={app} title="Missing job"><p className="body">This job is missing from the latest queue receipt.</p></Modal>
    }
  }
}
