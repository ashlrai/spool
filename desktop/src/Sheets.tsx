import { useEffect, useState } from 'react'
import { ArrowRight, Check, ChevronRight, Clipboard, Copy, Download, FileDiff, GitFork, ListTodo, Play, Search, Settings2 } from 'lucide-react'
import { absolute, currentJobs, duration, elapsed, formatNum, jobName, meterName, otherCapabilities, pretty, recent, shortId, targetLabel, targetReady, time, views, workerName } from './model'
import { AddJob, LeaderOrder, NewFactory, Review, Settings, SetupGuide, WorkControls } from './Factory'
import { CheckRow, Detail, Empty, Host, Kbd, Modal, Spin, State, Status, WorkerLabel, WorkerMark, WorkerNames, ResourceName } from './ui'
import { PhoneAccess } from './Phone'
import { NoteBar, NoteList, takesNotes, useNotes } from './Notes'
import { Markdown } from './Reading'
import type { App } from './useSpool'
import type { Case, Challenge, Details, Job, Page, Sheet, Trace } from './types'

function AgentDetail({app,id}:{app:App;id:string}){
  const s=app.snapshot!, w=s.workers[id]
  if(!w)return <Modal app={app} title="Agent unavailable"><p className="body">Reopen the pool to see its current agents.</p></Modal>
  const jobs=currentJobs(s).filter(j=>j.writer===id)
  const routes=Object.entries(s.actions).filter(([,a])=>a.writer===id||a.readers.includes(id))
  const g=s.groups[w.group]
  const capabilities=otherCapabilities(w)
  return <Modal app={app} title={workerName(id)}>
    <div className="body">
      <div className="between"><WorkerLabel id={id}/><State id={id} s={s}/></div>
      {w.blocked&&<p className="hint">{pretty(w.blocked)}</p>}
      <Detail label="Launch host"><Host name={w.peer}/></Detail>
      {w.target&&<Detail label="Execution target">{targetLabel(w.target)}</Detail>}
      {w.target?.accelerator&&<Detail label="Hardware request">{w.target.accelerator} · {targetReady(s,w)?'Matched by probe':'Unconfirmed'}</Detail>}
      <Detail label="Group"><ResourceName id={w.group}/> · {pretty(w.billing)}</Detail>
      {!!capabilities.length&&<Detail label="Capabilities">{capabilities.join(', ')}</Detail>}
      {w.channel&&<Detail label="Model"><code>{w.model||'Awaiting qualification'}</code> · {w.channel}</Detail>}
      <Detail label="Context">{formatNum(w.context_bytes)} bytes per request</Detail>
      <Detail label="Cost">{w.units} {w.units===1?'unit':'units'} per call</Detail>
      <Detail label="Group slots">{w.funding.free_slots} of {w.slot_limit} free</Detail>
      <Detail label="Funded calls">{formatNum(w.funding.funded)} before other claims</Detail>
      {g&&<Detail label="Group spend">{formatNum(g.used)} local units</Detail>}
      <Detail label="Allowances">{w.windows.length?<span className="resourceNames">{w.windows.map(k=><ResourceName key={k} id={k}>{meterName(k)}</ResourceName>)}</span>:'Local ledger'}</Detail>
      <Detail label="Last probe">{w.observation?pretty(w.observation.evidence)+' · '+elapsed(w.observation.checked_at,app.now):w.probe?'No fresh probe':'Unsupported'}</Detail>
      <div className="formSection"><h3>Routes</h3>
        {routes.map(([name,a])=><div className="routeSummary" key={name}><b>{name}</b>
          <span className="resourceNames">{a.readers.length?<><WorkerNames ids={a.readers}/> → </>:null}<WorkerLabel id={a.writer}/></span>
          {s.eligible_actions[name]&&<Check size={15} className="good"/>}</div>)}
      </div>
      <Detail label="Writer jobs">{jobs.filter(j=>j.status==='verified').length} verified of {jobs.length}</Detail>
    </div>
    <div className="modalActions"><button className="btn" onClick={()=>app.navigate('usage')}>Inspect usage</button>
      <button className="btn primary" onClick={()=>{app.navigate('queue');app.setQuery(id)}}>View work <ArrowRight size={15}/></button></div>
  </Modal>
}

function Diff({patch}:{patch:string}){
  const lines=patch.split('\n')
  return <div className="diff" role="region" aria-label="Verified Git patch" tabIndex={0}>
    <pre>{lines.slice(0,4000).map((line,i)=><div key={i} className={line.startsWith('diff ')||line.startsWith('@@')?'hunk':line.startsWith('+')?'insert':line.startsWith('-')?'remove':''}>{line||' '}</div>)}</pre>
    {lines.length>4000&&<p className="caption">Showing 4,000 lines. Save the patch for the complete diff.</p>}
  </div>
}
function TraceRows({events}:{events:Trace[]}){
  return <div className="events">{[...events].reverse().map(e=><details key={e.seq}>
    <summary><ChevronRight size={13}/><time title={absolute(e.at)}>{time(e.at)}</time><b>{pretty(e.event)}</b>
      {Array.isArray(e.detail.workers)&&<WorkerNames ids={e.detail.workers}/>}
      {Array.isArray(e.detail.notes)&&<span className="brandText">With {e.detail.notes.length===1?'your note':e.detail.notes.length+' notes'}</span>}
      {typeof e.detail.passed==='boolean'&&<span className={e.detail.passed?'good':'bad'}>{e.detail.passed?'Passed':'Failed'}</span>}
      {typeof e.detail.elapsed_ms==='number'&&<span>{(e.detail.elapsed_ms/1000).toFixed(1)}s</span>}
    </summary>
    <pre>{JSON.stringify(e.detail,null,2)}</pre>
  </details>)}</div>
}

function JobSheet({app,job:j,diff}:{app:App;job:Job;diff:boolean}){
  const [tab,setTab]=useState(diff&&j.status==='verified'?'diff':'details')
  const [details,setDetails]=useState<Details>()
  const [trace,setTrace]=useState<Trace[]>()
  const [patch,setPatch]=useState<string>()
  const [failure,setFailure]=useState('')
  const {notes,failure:noteFailure,setNotes}=useNotes(app,j)
  const loaded=tab==='notes'||(tab==='details'?!!details:tab==='trace'?!!trace:!!patch)
  const call=app.call
  useEffect(()=>{
    let alive=true
    let timer: ReturnType<typeof setTimeout>
    async function get(){
      setFailure('')
      if(tab==='notes')return
      try{
        if(tab==='details'){
          const d=await call<Details>({op:'describe',id:j.id});if(alive)setDetails(d)
        }else if(tab==='trace'){
          const rows=await call<Trace[]>({op:'trace',run:j.run})
          if(alive){setTrace(rows);if(j.status==='running')timer=setTimeout(get,1800)}
        }else{
          const data=await call<{patch:string}>({op:'patch',id:j.id});if(alive)setPatch(data.patch)
        }
      }catch(e){if(alive)setFailure(String(e))}
    }
    void get()
    return()=>{alive=false;clearTimeout(timer)}
  },[call,tab,j.id,j.run,j.status])
  const save=()=>app.perform(async()=>{
    const out=await call<{file:string}|null>({op:'save',kind:'patch',id:j.id})
    if(out){app.close();app.tell('Saved '+out.file)}
  })
  const community=details?.family==='community-pace'||j.id.startsWith('community-')
  return <Modal app={app} title={jobName(j.id)} wide>
    <div className="body">
      <div className="jobMeta"><Status state={j.status}/>
        {j.calling?<><WorkerNames ids={j.calling.workers}/><span>{j.calling.role==='reader'?'reviewing':'writing'}, attempt {j.calling.step}, {duration(app.now-j.calling.at)}</span></>:
          <WorkerLabel id={j.writer}/>}
        <span>{j.units} {j.units===1?'unit':'units'}</span>{j.handoffs>0&&<span>{j.handoffs} {j.handoffs===1?'handoff':'handoffs'}</span>}</div>
      <div className="segmented">
        <button aria-pressed={tab==='details'} onClick={()=>setTab('details')}>Mission</button>
        {(takesNotes(j)||!!j.notes)&&<button aria-pressed={tab==='notes'} onClick={()=>setTab('notes')}>Notes{!!j.notes&&<span>{j.notes}</span>}</button>}
        <button disabled={!j.binding} aria-pressed={tab==='trace'} onClick={()=>setTab('trace')}>Trace</button>
        {j.status==='verified'&&<button aria-pressed={tab==='diff'} onClick={()=>setTab('diff')}><FileDiff size={14}/>Patch</button>}
      </div>
      {j.pending&&j.status!=='running'&&<div className="hint">This job has an outstanding reservation. Confirm that the worker stopped before manual settlement.</div>}
      {j.reason&&<p className="hint">{pretty(j.reason)}</p>}
      {failure?<div className="errorBox">{failure}</div>:!loaded?<Spin text="Reading receipt…"/>:
      tab==='notes'?<NoteList app={app} job={j} notes={notes} failure={noteFailure}/>:tab==='diff'?<Diff patch={patch!}/>:tab==='trace'?<TraceRows events={trace!}/>:details&&<>
        <div className="statement"><Markdown app={app} text={details.goal} title="Goal"/></div>
        <Detail label="Job ID"><code>{j.id}</code></Detail>
        <Detail label="Family">{details.family}</Detail>
        <Detail label="Writable">{details.writable.join(', ')}</Detail>
        <Detail label="Resources">{details.resources?.length?<WorkerNames ids={details.resources}/>:'All eligible workers'}</Detail>
        <Detail label="Budget">{j.units} of {details.budget} units · up to {details.attempts} attempts</Detail>
        <Detail label="Updated">{absolute(j.updated_at)}</Detail>
        <Detail label="Evidence">{j.evidence_recorded?'Recorded':j.learned?'Learned':'No learning receipt'}</Detail>
        {j.candidate_sha256&&<Detail label="Candidate"><code>{j.candidate_sha256}</code></Detail>}
        <Detail label="Pool revision"><code>{j.pool_sha256}</code></Detail>
      </>}
    </div>
    {takesNotes(j)&&!community&&<NoteBar app={app} job={j} notes={notes} sent={n=>{setNotes(n);setTab('notes')}}/>}
    <div className="modalActions">
      {j.status==='verified'&&community&&<button className="btn" onClick={()=>app.perform(async()=>{
        const item=await call<Case>({op:'export',id:j.id});app.open({type:'case',item,job:j.id})
      })}><GitFork size={15}/>Public case</button>}
      {j.status==='verified'&&<button className="btn primary" disabled={app.pendingOp} onClick={save}><Download size={15}/>Save patch</button>}
      {j.status==='held'&&<button className="btn" onClick={()=>app.control('retry',j.id)}>Reconsider held job</button>}
      {['queued','blocked'].includes(j.status)&&!j.binding&&<button className="btn" onClick={()=>app.control('cancel',j.id)}>Cancel unclaimed job</button>}
      {j.status!=='verified'&&<button className="btn" onClick={app.close}>Close</button>}
    </div>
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
  return <Modal app={app} title={c.title}>
    <div className="body">
      <p className="statement">{c.description}</p>
      <div className="hint">{c.goal}</div>
      <p>Anyone can solve this prompt. Copy it to a teammate or use a connected worker. The result must pass a local replay.</p>
      <button className="btn" onClick={async()=>setCopied(await app.copy(c.prompt||c.goal))}><Clipboard size={15}/>{copied?'Prompt copied':'Copy prompt'}</button>
      {c.status==='open'&&connected&&<div className="formSection">
        <h3>Route through this factory</h3>
        <div className="choiceGrid">{agents.map(id=><CheckRow key={id} title={<WorkerLabel id={id}/>} checked={resources.includes(id)}
          onChange={v=>setResources(v?[...resources,id]:resources.filter(k=>k!==id))}/>)}</div>
        <label className="field">Maximum units<input type="number" min={1} max={1000} value={budget} onChange={e=>setBudget(Number(e.target.value))}/></label>
      </div>}
      {c.status==='covered'&&<p className="good">This build already includes a checked example. Replay it offline or choose an open challenge.</p>}
    </div>
    <div className="modalActions"><button className="btn" disabled={app.pendingOp} onClick={demo}><Play size={14}/>Run local example</button>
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
      <div className="miniHeader good"><Check size={18}/><b>{item.challenge}</b> · {evidence.change}</div>
      <div className="tableWrap"><table><thead><tr><th>Call allocation</th><th>Worker A</th><th>Worker B</th><th>Shared units</th></tr></thead>
        <tbody>{(['before','after'] as const).map((side,i)=><tr key={side}><td>{pretty(side)}</td><td>{evidence[side][0]}</td><td>{evidence[side][1]}</td><td>{evidence.shared_units[i]}</td></tr>)}</tbody></table></div>
      <p>The four values <code>[{item.values.join(', ')}]</code> and their replay evidence stay on this device until you share them.</p>
      {status==='open'?<p>Save JSON for independent replay. With Git installed, you can also save a patch for the public test suite. Check it against the latest checkout before submitting.</p>:
        status==='covered'&&<p>This build already covers the challenge. You can still save JSON for independent replay.</p>}
      <pre className="packet">{JSON.stringify(item,null,2)}</pre>
    </div>
    <div className="modalActions">
      {saved&&<span className="secondary" role="status">{saved}</span>}
      <button className="btn" onClick={async()=>setCopied(await app.copy(JSON.stringify(item,null,2)))}><Copy size={15}/>{copied?'Copied':'Copy case'}</button>
      <button className="btn" disabled={app.pendingOp} onClick={()=>save('json')}>Save JSON</button>
      {status==='open'&&<button className="btn primary" disabled={app.pendingOp} onClick={()=>save('patch')}>Save contribution patch</button>}
    </div>
  </Modal>
}

function CommandMenu({app}:{app:App}){
  const [value,setValue]=useState('')
  const [index,setIndex]=useState(0)
  const actions=Object.entries(views).map(([page,name],i)=>({name,key:i<10?String((i+1)%10):'',run:()=>app.navigate(page as Page)}))
  const list=[...actions,{name:'New job',key:'N',run:()=>{if(app.requireTrust())app.open({type:'add'})}},
    {name:'Settings',key:',',run:()=>app.open({type:'access'})},
    {name:'Phone access',key:'',run:()=>{if(app.requireTrust())app.open({type:'phone'})}},
    {name:'Refresh usage and probes',key:'R',run:()=>{app.close();void app.pull(true)}},
    {name:'Message the leader',key:'L',run:()=>{app.close();app.setPanel(true);requestAnimationFrame(()=>document.getElementById('leader-message')?.focus())}},
    ...Object.keys(app.snapshot?.workers??{}).map(id=>({worker:id,name:workerName(id)+' · '+id,key:'',run:()=>app.open({type:'agent',id})})),
    ...recent(app.snapshot?.queue.jobs??[]).map(j=>({name:jobName(j.id)+' · '+shortId(j.id)+' · '+j.status,key:'',run:()=>{if(app.requireTrust())app.open({type:'job',id:j.id})}}))
  ].filter(a=>a.name.toLowerCase().includes(value.toLowerCase())).slice(0,14)
  return <Modal app={app} title="Search and commands">
    <div className="body">
      <label className="search wideSearch"><Search size={16}/><input type="search" aria-label="Search views, agents and jobs" placeholder="Search views, agents and jobs…" data-focus value={value} onChange={e=>{setValue(e.target.value);setIndex(0)}}
        onKeyDown={e=>{
          // The same key press must not reach the button that gets focus back.
          if(e.key==='Enter'){e.preventDefault();list[index]?.run()}
          if((e.key==='ArrowDown'||e.key==='ArrowUp')&&list.length){e.preventDefault()
            const next=(index+(e.key==='ArrowDown'?1:-1)+list.length)%list.length;setIndex(next)
            document.getElementById('option-'+next)?.scrollIntoView({block:'nearest'})
          }
        }}/></label>
      <div className="commands">{list.map((item,i)=><button type="button" key={i} id={'option-'+i} className={index===i?'focused':''} onMouseMove={()=>setIndex(i)} onClick={item.run}>
        {'worker' in item?<WorkerMark id={String(item.worker)} size={20}/>:item.name==='Settings'?<Settings2 size={15}/>:item.key?<ArrowRight size={15}/>:<ListTodo size={15}/>}<span>{item.name}</span>
        {item.key&&<Kbd command>{item.key}</Kbd>}</button>)}</div>
      {!list.length&&<Empty title="No matches" body="Try a worker name or job ID."/>}
    </div>
  </Modal>
}

export function Sheets({app,sheet}:{app:App;sheet:Sheet}){
  switch(sheet.type){
    case 'factory':return <NewFactory app={app} starter={sheet.starter}/>
    case 'access':return <Settings app={app}/>
    case 'route':return <LeaderOrder app={app}/>
    case 'phone':return <PhoneAccess app={app}/>
    case 'add':return <AddJob app={app}/>
    case 'setup':return <SetupGuide app={app} setup={sheet.setup}/>
    case 'work':return <WorkControls app={app}/>
    case 'draft':return <Review app={app} draft={sheet.draft}/>
    case 'agent':return <AgentDetail app={app} id={sheet.id}/>
    case 'case':return <CaseDetail app={app} item={sheet.item} job={sheet.job}/>
    case 'challenge':return <ChallengeDetail app={app} challenge={sheet.challenge}/>
    case 'command':return <CommandMenu app={app}/>
    case 'job':{
      const job=app.snapshot?.queue.jobs.find(j=>j.id===sheet.id)
      return job?<JobSheet app={app} job={job} diff={!!sheet.diff}/>:<Modal app={app} title="Missing job"><p className="body">This job is missing from the latest queue receipt.</p></Modal>
    }
  }
}
