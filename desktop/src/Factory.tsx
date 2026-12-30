import { useEffect, useRef, useState } from 'react'
import { ArrowDown, ArrowUp, Check, ChevronRight, Copy, FileCode, FolderOpen, Gauge, Layers3, Play, Plus, Server, ShieldCheck, Users, X } from 'lucide-react'
import { commandLine, count, displayName, running, soloWriters, waitingJobs, workerName } from './model'
import { TextSizes } from './Customize'
import { CheckRow, Detail, IconButton, Modal, RadioItem, State, WorkerLabel, WorkerNames, ResourceName } from './ui'
import { chosenLook, keepLook, type LookName } from './looks/look'
import { Tell } from './Inbox'
import { mac } from './MacAccess'
import { Markdown, Phrase } from './Reading'
import type { App } from './useSpool'
import type { Draft, Setup, StarterProvider } from './types'

function toggle<T>(list:T[],item:T){return list.includes(item)?list.filter(x=>x!==item):[...list,item]}

const bar=mac?'menu bar':'system tray'
/** It belongs to the app and not to a factory, so it changes at once. */
function MenuBar({app:{call,report}}:{app:App}){
  const [on,setOn]=useState<boolean>()
  useEffect(()=>{call<boolean>({op:'menuBar'}).then(setOn,()=>undefined)},[call])
  return <CheckRow title={'Show Spool in the '+bar} checked={!!on} disabled={on===undefined}
    onChange={on=>void call<boolean>({op:'menuBar',on}).then(setOn,report)}
    detail={'See what runs and what needs you without this window.'+(mac?' Closing the window then keeps Spool open.':'')+' Changes at once, for every factory.'}/>
}
/** For every factory too, as it is about what this person does beside Spool. */
function Beside({app:{lookOutside,report}}:{app:App}){
  const [on,setOn]=useState<boolean>()
  useEffect(()=>{lookOutside().then(setOn,()=>undefined)},[lookOutside])
  return <CheckRow title="Show what you work on outside Spool" checked={!!on} disabled={on===undefined}
    onChange={on=>void lookOutside(on).then(setOn,report)}
    detail="Finds the sessions you have in Claude Code, Codex, Grok and Antigravity on this computer: which project, since when and how many helpers. What you say there is never shown or sent. Changes at once, for every factory."/>
}
/** Its window opens and closes at once, whatever this one does. */
function Companion({app:{call,report}}:{app:App}){
  const [on,setOn]=useState<boolean>()
  const [look,setLook]=useState<LookName>(chosenLook)
  useEffect(()=>{call<boolean>({op:'companion'}).then(setOn,()=>undefined)},[call])
  const choose=(name:LookName)=>{keepLook(name);setLook(name);window.dispatchEvent(new StorageEvent('storage',{key:'spool.companion-look'}))}
  return <><CheckRow title="Show the companion on the desktop" checked={!!on} disabled={on===undefined}
    onChange={on=>void call<boolean>({op:'companion',on}).then(setOn,report)}
    detail="A small spool above your other windows. Each job at work is a thread, a change that passed ends in a knot and one that failed in a frayed end. Drag it where you like."/>
    <div className="choice"><span>Look</span><div className="segmented" role="group" aria-label="Companion look">
      <button type="button" aria-pressed={look==='characters'} onClick={()=>choose('characters')}>Characters</button>
      <button type="button" aria-pressed={look==='drawn'} onClick={()=>choose('drawn')}>Drawn</button>
    </div></div></>
}
export function Settings({app}:{app:App}){
  const ws=app.session!
  const s=app.snapshot
  const [trusted,setTrust]=useState(ws.access.trusted)
  const [allIn,setAllIn]=useState(ws.access.allIn)
  const [autoRefresh,setAuto]=useState(ws.access.autoRefresh)
  const [monitor,setMonitor]=useState(!!ws.access.monitorCompute)
  const [offers,setOffers]=useState(!!ws.access.monitorOffers)
  const [redeem,setRedeem]=useState(!!ws.access.redeemFree)
  const disabled=app.pendingOp||app.working||app.sending||app.refreshing, kept=!!s?.queue.kept
  return <Modal app={app} title="Factory settings">
    <div className="body">
      {!!s?.updates&&<button className="noticeRow" onClick={()=>app.navigate('updates')}>{s.updates===1?'1 update waits':s.updates+' updates wait'} for you.<ChevronRight size={16}/></button>}
      <div className="miniHeader"><Layers3 size={16}/><b>{displayName(ws)}</b></div>
      <code className="wrap">{ws.file}</code>
      <section className="formSection"><h3>Access</h3>
      <p>A pool file names the programs that Spool runs. Trust it only if you control the file and those programs. When it changes, you are asked again, unless only limits went down.</p>
      <CheckRow title="Trust this pool" detail="Lets Spool run its agents and checks, read usage and show the details of jobs." checked={trusted} disabled={kept} onChange={setTrust}/>
      <CheckRow title="All-in mode" checked={trusted&&allIn} disabled={!trusted||kept} onChange={setAllIn}
        detail="Also uses your subscriptions, credits and other computers. Each job keeps its limits. An API that charges for each call stays out."/>
      {(app.working||kept)&&<p>Stop the active queue before switching its access.</p>}</section>
      <section className="formSection"><h3>Readings</h3>
      <CheckRow title="Monitor connected computers" checked={trusted&&monitor} disabled={!trusted} onChange={setMonitor}
        detail="Reads processor, memory and disk every 20 seconds while Spool is open. With all-in, on your other computers too."/>
      {s?.windows['claude-week']&&mac&&<>
        <CheckRow title="Watch Claude offers" checked={trusted&&offers} disabled={!trusted} onChange={setOffers}
          detail="Reads the usage panel of Claude in Chrome on this Mac and compares it with Claude Code. Needs Accessibility access."/>
        <CheckRow title="Use free weekly resets" checked={trusted&&allIn&&offers&&redeem} disabled={!trusted||!allIn||!offers} onChange={setRedeem}
          detail="After two checks that agree, uses a free weekly reset once nothing is left, or in the last hour of the offer. It never buys credits."/>
      </>}
      <CheckRow title="Keep readings current" checked={trusted&&autoRefresh} disabled={!trusted} onChange={setAuto}
        detail={`Checks usage up to once a minute and sign-ins up to once an hour while Spool is open, even in the ${bar}.`}/>
      {ws.grokBinding&&<p>{trusted?'Regular checks of Grok are set under Usage, Grok.':'Saving also stops the regular checks of Grok.'}</p>}
      {(ws.grantBindings?.anthropic||ws.grantBindings?.openai)&&<p>{trusted?'Regular checks of API credits are set under Usage, Grants.':'Saving also stops the regular checks of API credits.'}</p>}
      </section>
      <section className="formSection"><h3>This app</h3><div className="choice textSize"><span>Text size</span><TextSizes app={app}/></div><MenuBar app={app}/><Companion app={app}/><Beside app={app}/><Tell app={app}/></section>
    </div>
    <div className="modalActions"><button className="link" onClick={()=>app.navigate('updates')}>Updates</button><button className="link" onClick={()=>app.navigate('community')}>Contribute</button><span className="push"/>
      <button className="btn" onClick={app.choose} disabled={disabled}><FolderOpen size={16}/>Open another pool</button>
      <button className="btn primary" disabled={disabled||(!s&&trusted)} onClick={()=>app.settings({trusted,allIn:trusted&&allIn,autoRefresh:trusted&&autoRefresh,monitorCompute:trusted&&monitor,monitorOffers:trusted&&offers,redeemFree:trusted&&allIn&&offers&&redeem})}>Save access</button></div>
  </Modal>
}

const options=[
  ['claude','Claude Code','A Claude plan. Needs Node.js 22'],
  ['fable','Claude Fable','A Claude plan that counts Fable apart'],
  ['codex','Codex','A ChatGPT plan'],
  ['agy','Google Antigravity','A Google plan'],
  ['grok','Grok','A Grok plan'],
  ['devin','Devin CLI','Pro or Max'],
  ['glm','GLM subscription','Your Z.ai plan, in Claude Code'],
  ['openai','OpenAI credits','A key. The credit is read from its page'],
  ['anthropic','Anthropic credits','A key. The credit is read from its page'],
]
const windows=navigator.platform.startsWith('Win')
export function NewFactory({app,starter}:{app:App; starter?:StarterProvider}){
  const access=useRef<HTMLDivElement>(null)
  const [name,setName]=useState(starter?starter+'-factory':'my-factory')
  const [model,setModel]=useState('')
  const [port,setPort]=useState('')
  const [peers,setPeers]=useState('')
  const [allIn,setAllIn]=useState(false)
  const [providers,setProviders]=useState<string[]>(()=>starter?[starter]:[])
  const [dual,setDual]=useState(false)
  const [claudeDual,setClaudeDual]=useState(false)
  const [opus,setOpus]=useState(false)
  const [devinPlan,setDevinPlan]=useState('')
  const [metered,setMetered]=useState(false)
  const [pins,setPins]=useState<Record<string,string>>({})
  const enabled=allIn&&providers.length>0
  const has=(id:string)=>providers.includes(id)
  const active=(id:string)=>enabled&&has(id)
  function select(id:string){
    const next=toggle(providers,id)
    if(id==='fable'&&next.includes('fable')&&!next.includes('claude'))next.push('claude')
    const chosen=next.includes('claude')?next:next.filter(x=>x!=='fable')
    setProviders(chosen)
    if(!chosen.length)setAllIn(false)
    if(!chosen.includes('claude'))setOpus(false)
    if(!chosen.includes('devin'))setMetered(false)
  }
  function pin(id:string,title:string,placeholder:string,pattern:string){
    return <label className="field">{title}
      <input autoComplete="off" spellCheck={false} required maxLength={id==='glm'?128:127}
        value={pins[id]??''} pattern={pattern} placeholder={placeholder}
        onChange={e=>setPins({...pins,[id]:e.currentTarget.value})}/>
    </label>
  }
  function submit(){
    const track=providers.map(id=>{
      // Windows has no such terminal to read their own screens in.
      if(id==='devin')return devinPlan==='devin-max'&&!windows?'devin-max-cli':devinPlan
      if(id==='grok')return windows?id:'grok-cli'
      if(id==='claude')return claudeDual?'claude-cli-dual':'claude-cli'
      return id==='codex'&&dual?'codex-dual':id
    })
    const connect=enabled?[...providers]:[]
    if(active('claude')&&opus)connect.push('opus')
    const selected=(id:string)=>active(id)?pins[id]?.trim()??'':''
    void app.create({name,model:model.trim(),port:model&&port?Number(port):null,peers:model?peers.trim().split(/\s+/).filter(Boolean):[],
      track,connect,allIn:enabled,glmModel:selected('glm'),
      openaiModel:selected('openai'),anthropicModel:selected('anthropic'),devinModel:metered?selected('devin'):''})
  }
  const hasWorker=enabled||!!model.trim()
  return <Modal app={app} title="Create a factory" wide>
    <form onSubmit={e=>{e.preventDefault();submit()}}>
      <div className="body">
        {starter?<p>Your current factory and team stay as they are.</p>:
          app.session&&<RadioItem icon={FolderOpen} title="Open an existing pool" description="Choose its pool.json file." onClick={app.choose}/>}
        <label className="field">New folder name<input required pattern="[a-zA-Z0-9_][a-zA-Z0-9_\-]{0,63}" value={name} onChange={e=>setName(e.target.value)}/></label>
        <p>You choose where to put it next.</p>
        <div className="formSection"><h3>Your accounts</h3>
          <p>Spool uses the tools on this computer that you are signed in to.</p>
          <div className="choiceGrid">{options.map(([id,title,detail])=>
            <CheckRow key={id} title={<ResourceName id={id==='claude'||id==='fable'?'claude-code':id}>{title}</ResourceName>} detail={detail}
              checked={has(id)} onChange={()=>select(id)}/>)}</div>
        </div>
        {providers.length>0&&<div className="formSection" ref={access}>
          <CheckRow title="Let these agents work"
            detail="This is all-in: they get the jobs you queue and may use each plan or credit to its end. A provider that sells extra usage may charge for the call that crosses the line. Without it, Spool only shows what is left."
            checked={enabled} onChange={setAllIn}/>
          {has('devin')&&<label className="field">Devin plan
            <select value={devinPlan} required onChange={e=>setDevinPlan(e.currentTarget.value)}>
              <option value="" disabled>Choose the signed-in plan</option>
              <option value="devin-pro">Pro, daily and weekly usage</option>
              <option value="devin-max">Max, weekly usage</option>
            </select>
          </label>}
          {has('codex')&&<CheckRow title="Codex also has a limit for a few hours" detail="If its usage shows two limits." checked={dual} onChange={setDual}/>}
          {has('claude')&&<CheckRow title="Claude also has a limit for a few hours" detail="If its usage shows two limits." checked={claudeDual} onChange={setClaudeDual}/>}
          {(has('openai')||has('anthropic'))&&<p>Keep the key in the environment of this computer. Set a hard limit at the provider before agents use the credit.</p>}
          {active('claude')&&<CheckRow title={<ResourceName id="opus">Include Claude Opus</ResourceName>}
            detail="A second agent on the same plan." checked={opus} onChange={setOpus}/>}
          {active('devin')&&<>
            <div className="hint">After the location you choose a second, empty folder that Devin already trusts. The agent uses SWE High and checks before each prompt that it is still free.</div>
            <CheckRow title="Use a metered Devin model" checked={metered} onChange={setMetered}
              detail="It uses up your plan. Check first what Devin charges beyond it."/>
            {metered&&pin('devin','Devin model UID','Copy a UID from the Devin catalog','[a-z0-9][a-z0-9._\\-]*')}
          </>}
          {active('glm')&&pin('glm','Included GLM model','Exact name on your Coding Plan','[gG][lL][mM]-[a-zA-Z0-9.\\-]+')}
          {active('openai')&&pin('openai','OpenAI grant model','gpt-…','gpt-[a-z0-9][a-z0-9._\\-]*')}
          {active('anthropic')&&pin('anthropic','Anthropic grant model','claude-…','claude-[a-z0-9][a-z0-9._\\-]*')}
        </div>}
        <div className="formSection"><h3>A model on this computer</h3>
          <div className="inputRow">
            <label className="field">Model ID<input value={model} onChange={e=>setModel(e.target.value)} placeholder="Its name in Ollama or your local server"/></label>
            <label className="field">Local port<input type="number" min={1} max={65535} disabled={!model} value={port} onChange={e=>setPort(e.target.value)} placeholder="Empty for Ollama"/></label>
          </div>
          {model&&<label className="field">Other computers, one per line<textarea rows={2} value={peers} onChange={e=>setPeers(e.target.value)} placeholder="alias=model or alias@port=model"/></label>}
        </div>
      </div>
      <div className="modalActions"><span className="secondary" role="status">
        {hasWorker?'Nobody is contacted yet.':!providers.length?'No agent yet.':<>These agents may not work yet. <button type="button" className="link"
          onClick={()=>access.current?.querySelector('input')?.focus()}>Let them work</button></>}
      </span><button className="btn primary" disabled={app.pendingOp}><Plus size={15}/>Choose location</button></div>
    </form>
  </Modal>
}

export function SetupGuide({app,setup}:{app:App;setup:Setup}){
  const hasWorkers=setup.enabled.length>0
  // The app has a button for every other step.
  const installs=setup.steps.filter(step=>step.id.startsWith('install'))
  return <Modal app={app} title="Factory created">
    <div className="body">
      <div className="hint"><strong>{hasWorkers?'Configured agents':'No agent may work yet'}</strong>
        <p>{hasWorkers?<WorkerNames ids={setup.enabled}/>:
          setup.tracking?'Spool shows what is left of your plans. For agents that work, create a factory and choose “Let these agents work”.':
          'You can keep notes for your team here. For agents that work, create a factory with an account or a local model.'}</p>
        {hasWorkers&&<p>These workers are enabled in the pool. This setup has not confirmed that they can run yet.</p>}</div>
      <Detail label="Pool file"><code>{setup.workspace.file}</code></Detail>
      {installs.length>0&&<p>This is left to do in a terminal:</p>}
      {installs.map(step=><div key={step.id} className="codeBlock"><div className="between">
        <b>{step.why}</b><IconButton text="Copy step" icon={Copy} run={()=>app.copy(step.command)}/></div>
        <code>{step.command}</code><small>{step.contacts.length?'Contacts '+step.contacts.join(', '):'Runs locally'}</small></div>)}
    </div>
    <div className="modalActions"><button className="btn" onClick={app.close}>Open fleet</button>
      {hasWorkers?<button className="btn primary" onClick={()=>app.preview({op:'firstMission'})}>Preview first job</button>:
        setup.tracking?<button className="btn primary" onClick={()=>app.navigate('usage')}>View usage</button>:
        <button className="btn primary" onClick={()=>app.open({type:'factory'})}>Create another factory</button>}</div>
  </Modal>
}

export function LeaderOrder({app}:{app:App}){
  const s=app.snapshot!
  const [order,setOrder]=useState(app.leaders)
  const available=soloWriters(s)
  const others=available.filter(id=>!order.includes(id))
  function move(id:string,offset:number){
    const i=order.indexOf(id),copy=[...order]
    copy.splice(i,1);copy.splice(i+offset,0,id);setOrder(copy)
  }
  return <Modal app={app} title="Leader order">
    <div className="body">
      <p>The first one here that can work answers you. Only the agents in this list may see your messages, the history you choose and the totals of your fleet. With all-in, the next one takes over when one cannot go on.</p>
      {order.map((id,index)=><div className="orderRow" key={id}>
        <span className="index">{index+1}</span><WorkerLabel id={id}/><State s={s} id={id}/><span className="push"/>
        <IconButton icon={ArrowUp} text={'Prioritize '+workerName(id)} disabled={index===0} run={()=>move(id,-1)}/>
        <IconButton icon={ArrowDown} text={'Lower '+workerName(id)} disabled={index===order.length-1} run={()=>move(id,1)}/>
        <IconButton icon={X} text={'Remove '+workerName(id)} run={()=>setOrder(order.filter(k=>k!==id))}/>
      </div>)}
      {!!others.length&&<h3>Available to add</h3>}
      {others.map(id=><button className="orderRow clickable" key={id} disabled={order.length>=16} onClick={()=>setOrder([...order,id])}>
        <Plus size={15}/><WorkerLabel id={id}/><State s={s} id={id}/></button>)}
      {!available.length&&<div className="hint">No agent can answer you yet. It has to be turned on, may write alone in the pool file, and can be checked by Spool. One of a subscription or on another computer also needs all-in.</div>}
    </div>
    <div className="modalActions"><button className="btn" onClick={()=>app.open({type:'access'})}>Review access</button>
      {available.length?<button className="btn primary" onClick={()=>app.saveRouting(order)}>Save order</button>:<button className="btn primary" onClick={()=>app.open({type:'factory'})}>Connect a model</button>}</div>
  </Modal>
}

export function AddJob({app}:{app:App}){
  return <Modal app={app} title="New job">
    <div className="body">
      <p>A mission file says what to change, which files an agent may touch and which check decides. <Phrase app={app} text="[Copy link to an example](https://github.com/ashlrai/spool/blob/main/docs/queue.md)"/></p>
      <RadioItem icon={FileCode} title="Open mission" description="Choose the file. You see all of it before an agent gets the job." onClick={()=>app.preview({op:'chooseMission'})}/>
      <RadioItem icon={ShieldCheck} title="Preview starter job" description="The file mission.json beside this pool." onClick={()=>app.preview({op:'firstMission'})}/>
      <RadioItem icon={Users} title="Take a public challenge" description="Write a test for Spool that nobody has written yet." onClick={()=>app.navigate('community')}/>
      <p>A check fails in one of your projects? <code>spool queue repair --help</code> shows how to hand it over in one command.</p>
    </div>
  </Modal>
}
export function Review({app,draft:d}:{app:App;draft:Draft}){
  const [id,setId]=useState(d.id), [priority,setPriority]=useState(0)
  const [confirmed,setConfirmed]=useState(false)
  return <Modal app={app} title="Review mission">
    <form onSubmit={e=>{e.preventDefault();if(confirmed&&!app.pendingOp)void app.submit(d,id,priority)}}>
      <div className="body">
        {d.handoff&&<div className="tmRun">
          <b>From your request {d.handoff.id}</b>
          <span><WorkerNames ids={[d.handoff.worker]}/>, team revision {d.handoff.revision}</span>
          <p className="caption">Queueing acknowledges the request. Spool uses this mission and its checks. It can choose any eligible route from the workers below.</p>
          <p className="caption">Turning off sharing leaves submitted jobs in the queue. You can cancel a waiting job there.</p>
        </div>}
        <div className="statement"><Markdown app={app} text={d.goal} title="Goal"/></div>
        {d.handoff?<Detail label="Bound job"><code>{d.id}</code></Detail>:
          <div className="inputRow"><label className="field">Job ID<input required pattern="[a-z0-9_][a-z0-9_\-]{0,93}" value={id} onChange={e=>setId(e.target.value)} data-focus/></label>
            <label className="field">Priority<input type="number" min={0} max={255} required value={priority} onChange={e=>setPriority(Number(e.target.value))}/></label></div>}
        <Detail label="Kind of work">{d.family}</Detail><Detail label="Budget">{count(d.budget,'unit')}, up to {count(d.attempts,'attempt')}</Detail>
        <Detail label="Agents">{d.resources?.length?<WorkerNames ids={d.resources}/>:'Any that can do it'}</Detail>
        <Detail label="Source folder"><code>{d.root}</code></Detail>
        <Detail label="May read">{d.files.join(', ')}</Detail><Detail label="May change">{d.writable.join(', ')}</Detail>
        <Detail label="Check"><code>{commandLine(d.verify)}</code></Detail>
        {d.guardCommands.map((cmd,i)=><Detail key={i} label={'Guard '+(i+1)}><code>{commandLine(cmd)}</code></Detail>)}
        {!!d.verifyFiles.length&&<Detail label="Files of the check">{d.verifyFiles.join(', ')}</Detail>}
        <CheckRow title="I trust this mission and its checks" detail="The agent gets these files. The checks run on this computer and may do whatever you may. If the queue is running, the job can start at once." checked={confirmed} onChange={setConfirmed}/>
      </div>
      <div className="modalActions"><button type="button" className="btn" onClick={app.close}>Cancel</button>
        <button className="btn primary" disabled={!confirmed||app.pendingOp}><Check size={15}/>Queue job</button></div>
    </form>
  </Modal>
}

export function WorkControls({app}:{app:App}){
  const jobKey='queueJobs:'+app.session?.token
  const [jobs,setJobs]=useState<number|null>(()=>{
    try{const saved=Number(localStorage.getItem(jobKey));return Number.isInteger(saved)&&saved>=1&&saved<=16?saved:null}catch{return null}
  })
  const [time,setTime]=useState('0'), keep=time==='keep'
  const s=app.snapshot!, q=s.queue, busy=app.working||running(s)
  if(busy)return <Modal app={app} title="Stop the queue">
    <div className="body">
      <RadioItem icon={Server} title="Stop after this step" description="Agents at work give their answer, and Spool saves how far each job is. It goes on from there next time." onClick={()=>app.control('checkpoint')}/>
      <RadioItem icon={Gauge} title="Finish the jobs at work" description="They go on until they are done. No other job starts." onClick={()=>app.control('drain')}/>
      {q.kept&&<p>Then it stays off, also after a restart, until you start it again.</p>}
      <p>To hold back new jobs for a while and keep the queue running, choose Pause new work on the Queue page.</p>
    </div>
  </Modal>
  if(q.paused)return <Modal app={app} title="Allow new work">
    <div className="body"><p>New work is paused, so no job starts. Allow it, then run the queue.</p></div>
    <div className="modalActions"><button className="btn primary" onClick={()=>app.control('resume')}>Allow new work</button></div>
  </Modal>
  return <Modal app={app} title="Run queue">
    <form onSubmit={e=>{e.preventDefault()
      try{if(jobs===null)localStorage.removeItem(jobKey);else localStorage.setItem(jobKey,String(jobs))}catch{/* A remembered preference is optional. */}
      void app.work(jobs,keep?0:Number(time),keep)}}>
      <div className="body">
        <p>Agents take the jobs that wait, and go on with those that stopped in the middle. Each change counts only once it passes the check of its job.</p>
        <Detail label="Waiting">{count(waitingJobs(s),'job')}{q.ready_plans>0&&' and '+count(q.ready_plans,'plan')}</Detail>
        <Detail label="Agents">{s.all_in?'All that are ready: subscriptions, credits, other computers and local models':'Local models only'}</Detail>
        <div className="inputRow"><label className="field">Accept work<select value={time} onChange={e=>setTime(e.target.value)}>
          <option value={0}>Until no job can start</option><option value={900}>For 15 minutes</option><option value={3600}>For 1 hour</option>
          <option value={14400}>For 4 hours</option><option value={28800}>For 8 hours</option><option value={86400}>For 24 hours</option>
          <option value="keep">Until I stop it</option></select></label>
          <label className="field">Jobs at a time<select value={jobs??'auto'} onChange={e=>setJobs(e.target.value==='auto'?null:Number(e.target.value))}>
          <option value="auto">Automatic</option>{Array.from({length:16},(_,i)=><option key={i+1} value={i+1}>{i+1}</option>)}</select></label></div>
        {jobs===null&&<p>Spool uses the pool’s available slots and capacity checks. It does not start jobs that exceed their limits.</p>}
        {keep&&<p>The queue goes on while Spool is closed, and after a restart once you sign in. All that time this computer stays awake.</p>}
        <p>{s.all_in?'This can use up allowances of your accounts. ':''}No job gets more than its own budget.</p>
      </div>
      <div className="modalActions"><button type="button" className="btn" onClick={()=>app.open({type:'access'})}>Review access</button>
        <button className="btn primary" disabled={app.refreshing||!!app.readError}><Play size={14}/>Start queue</button></div>
    </form>
  </Modal>
}
