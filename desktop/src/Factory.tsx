import { useEffect, useRef, useState } from 'react'
import { ArrowDown, ArrowRight, ArrowUp, Check, CircleCheck, Copy, FileCode, FolderOpen, Gauge, Layers3, Play, Plus, Server, ShieldCheck, Users, X } from 'lucide-react'
import { commandLine, count, displayName, meterName, soloWriters, waitingJobs, workerName } from './model'
import { CheckRow, Detail, IconButton, Modal, RadioItem, State, WorkerLabel, WorkerNames, ResourceName } from './ui'
import { Markdown, Phrase } from './Reading'
import type { App } from './useSpool'
import type { Draft, Setup, StarterProvider } from './types'

function toggle<T>(list:T[],item:T){return list.includes(item)?list.filter(x=>x!==item):[...list,item]}

const mac=navigator.platform.toLowerCase().includes('mac')
const bar=mac?'menu bar':'system tray'
/** It belongs to the app and not to a factory, so it changes at once. */
function MenuBar({app:{call,report}}:{app:App}){
  const [on,setOn]=useState<boolean>()
  useEffect(()=>{call<boolean>({op:'menuBar'}).then(setOn,()=>undefined)},[call])
  return <CheckRow title={'Show Spool in the '+bar} checked={!!on} disabled={on===undefined}
    onChange={on=>void call<boolean>({op:'menuBar',on}).then(setOn,report)}
    detail={'See what runs and what needs you without this window.'+(mac?' Closing the window then keeps Spool open.':'')+' Changes at once, for every factory.'}/>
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
  const [rolling,setRolling]=useState(ws.access.rolling)
  const supported=s?.recovery_windows??[]
  const disabled=app.pendingOp||app.working||app.sending||app.refreshing
  return <Modal app={app} title="Factory settings">
    <div className="body">
      {!!s?.updates&&<button className="noticeRow" onClick={()=>app.navigate('updates')}>{s.updates===1?'1 update waits':s.updates+' updates wait'} for you.<ArrowRight size={15}/></button>}
      <div className="miniHeader"><Layers3 size={19}/><b>{displayName(ws)}</b></div>
      <code className="wrap">{ws.file}</code>
      <p>Your pool defines executable commands. Only trust a file and the programs it points to if you control them. Changes to the pool reset access.</p>
      <CheckRow title="Trust this pool" detail="Allow worker commands, checks, usage collectors and private job details." checked={trusted} onChange={setTrust}/>
      <CheckRow title="All-in mode" checked={trusted&&allIn} disabled={!trusted} onChange={setAllIn}
        detail="Use enabled subscriptions, promotional credits and SSH peers. Each job keeps its limits. Metered API workers stay excluded."/>
      <CheckRow title="Monitor connected computers" checked={trusted&&monitor} disabled={!trusted} onChange={setMonitor}
        detail="Sample CPU, memory, swap and free disk space every 20 seconds while Spool is open. Includes enabled SSH peers when using all resources."/>
      {s?.windows['claude-week']&&mac&&<>
        <CheckRow title="Watch Claude offers" checked={trusted&&offers} disabled={!trusted} onChange={setOffers}
          detail="Read the Chrome Usage dialog on this Mac and compare it with Claude Code. Needs Accessibility access."/>
        <CheckRow title="Use free weekly resets" checked={trusted&&allIn&&offers&&redeem} disabled={!trusted||!allIn||!offers} onChange={setRedeem}
          detail="After two matching checks, use a free weekly reset when exhausted or in its final 30 minutes. Never buys credits."/>
      </>}
      <CheckRow title="Keep readings current" checked={trusted&&autoRefresh} disabled={!trusted} onChange={setAuto}
        detail={`Run configured read-only probes and collectors every minute while this window is visible, or closed with Spool in the ${bar}.`}/>
      {ws.grokBinding&&<p>{trusted?'Manage the separate Grok monitor in Usage → Grok.':'Saving will also stop Grok monitoring.'}</p>}
      {(ws.grantBindings?.anthropic||ws.grantBindings?.openai)&&<p>{trusted?'Manage API credit monitoring by provider in Usage → Grants.':'Saving will also stop API credit monitoring.'}</p>}
      {trusted&&allIn&&supported.length>0&&<section className="formSection">
        <div className="between"><h3>Early resets</h3><button className="link" onClick={()=>setRolling(rolling.length===supported.length?[]:supported)}>
          {rolling.length===supported.length?'Clear':'Select all'}</button></div>
        <p>Restore capacity after two fresh checks confirm the same exhausted subscription has regained units before reset.</p>
        <div className="choiceGrid">{supported.map(id=><CheckRow key={id} title={<ResourceName id={id}>{meterName(id)}</ResourceName>} checked={rolling.includes(id)} onChange={()=>setRolling(toggle(rolling,id))}/>)}</div>
      </section>}
      {app.working&&<p>Stop the active queue before switching its access.</p>}
      <section className="formSection"><h3>This app</h3><MenuBar app={app}/></section>
    </div>
    <div className="modalActions"><button className="link" onClick={()=>app.navigate('updates')}>Updates</button><button className="link" onClick={()=>app.navigate('community')}>Contribute</button><span className="push"/>
      <button className="btn" onClick={app.choose} disabled={disabled}><FolderOpen size={15}/>Open another pool</button>
      <button className="btn primary" disabled={disabled||(!s&&trusted)} onClick={()=>app.settings({trusted,allIn:trusted&&allIn,autoRefresh:trusted&&autoRefresh,monitorCompute:trusted&&monitor,monitorOffers:trusted&&offers,redeemFree:trusted&&allIn&&offers&&redeem,rolling:trusted&&allIn?rolling.filter(id=>supported.includes(id)):[]})}>Save access</button></div>
  </Modal>
}

const options=[
  ['codex','Codex','Weekly usage from the signed-in CLI'],
  ['agy','Google Antigravity','Short and weekly Gemini limits'],
  ['claude','Claude Code','Weekly usage through the Claude SDK'],
  ['fable','Claude Fable','Shares the Claude account and adds a model limit'],
  ['glm','GLM Coding Plan','Lite and other plans · Five-hour and weekly limits'],
  ['grok','Grok','Weekly usage from a connected meter'],
  ['devin','Devin CLI','Pro or Max · Included SWE or a metered model'],
]
const grants=[
  ['openai','OpenAI credits','Organization and project scope'],
  ['anthropic','Anthropic credits','Workspace scope'],
]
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
  const [follow,setFollow]=useState(false)
  const [devinPlan,setDevinPlan]=useState('')
  const [metered,setMetered]=useState(false)
  const [pins,setPins]=useState<Record<string,string>>({})
  const enabled=allIn&&providers.length>0
  const has=(id:string)=>providers.includes(id)
  const active=(id:string)=>enabled&&has(id)
  const canFollow=active('codex')||active('agy')||active('claude')||(active('devin')&&!metered)
  function select(id:string){
    const next=toggle(providers,id)
    if(id==='fable'&&next.includes('fable')&&!next.includes('claude'))next.push('claude')
    const chosen=next.includes('claude')?next:next.filter(x=>x!=='fable')
    setProviders(chosen)
    if(!chosen.length)setAllIn(false)
    if(!chosen.includes('claude'))setOpus(false)
    if(!chosen.includes('devin'))setMetered(false)
  }
  function choices(rows:string[][]){
    return <div className="choiceGrid">{rows.map(([id,title,detail])=>
      <CheckRow key={id} title={<ResourceName id={id}>{title}</ResourceName>} detail={detail}
        checked={has(id)} onChange={()=>select(id)}/>)}</div>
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
      if(id==='devin')return devinPlan
      if(id==='claude')return claudeDual?'claude-cli-dual':'claude-cli'
      return id==='codex'&&dual?'codex-dual':id
    })
    const connect=enabled?[...providers]:[]
    if(active('claude')&&opus)connect.push('opus')
    const selected=(id:string)=>active(id)?pins[id]?.trim()??'':''
    void app.create({name,model:model.trim(),port:model&&port?Number(port):null,peers:model?peers.trim().split(/\s+/).filter(Boolean):[],
      track,connect,allIn:enabled,followModels:canFollow&&follow,glmModel:selected('glm'),
      openaiModel:selected('openai'),anthropicModel:selected('anthropic'),devinModel:metered?selected('devin'):''})
  }
  const hasWorker=enabled||!!model.trim()
  return <Modal app={app} title={app.session&&!starter?'Switch factory':'Create a factory'} wide>
    <form onSubmit={e=>{e.preventDefault();submit()}}>
      <div className="body">
        {starter?<div className="hint">
          <ResourceName id={starter}>{workerName(starter)}</ResourceName> · Tracking is selected by default. Your current pool and team stay unchanged.{' '}
          {providers.length>0&&<button type="button" className="link" onClick={()=>access.current?.querySelector('input')?.focus()}>
            Review all-in worker access <ArrowDown size={13}/>
          </button>}
        </div>:<RadioItem icon={FolderOpen} title="Open an existing pool" description="Select a pool.json file to inspect the queue." onClick={app.choose}/>}
        <label className="field">New folder name<input required pattern="[a-zA-Z0-9_][a-zA-Z0-9_\-]{0,63}" value={name} onChange={e=>setName(e.target.value)}/></label>
        <p>You’ll choose its parent folder next. Pool files, adapters and a first repair stay on this computer.</p>
        <div className="formSection"><h3>Local compute</h3>
          <div className="inputRow">
            <label className="field">Model ID<input value={model} onChange={e=>setModel(e.target.value)} placeholder="Ollama or a local server"/></label>
            <label className="field">Local port<input type="number" min={1} max={65535} disabled={!model} value={port} onChange={e=>setPort(e.target.value)} placeholder="Ollama"/></label>
          </div>
          {model&&<label className="field">SSH peers, one per line<textarea rows={2} value={peers} onChange={e=>setPeers(e.target.value)} placeholder="alias=model or alias@port=model"/></label>}
        </div>
        <div className="formSection"><h3>Track subscriptions</h3>
          <p>Use existing CLI sign-ins. Tracking leaves workers off until you enable them.</p>
          {choices(options)}
          {has('devin')&&<label className="field">Devin plan
            <select value={devinPlan} required onChange={e=>setDevinPlan(e.currentTarget.value)}>
              <option value="" disabled>Choose the signed-in plan</option>
              <option value="devin-pro">Pro · Daily and weekly usage</option>
              <option value="devin-max">Max · Weekly usage</option>
            </select>
          </label>}
          {has('codex')&&<CheckRow title="Codex also reports a secondary limit" checked={dual} onChange={setDual}/>}
          {has('claude')&&<CheckRow title="Claude also reports a session limit" checked={claudeDual} onChange={setClaudeDual}/>}
        </div>
        <div className="formSection"><h3>Track API credits</h3>
          {choices(grants)}
          <p>Keep API keys in the host environment. Confirm the account scope, grant coverage and spending controls before connecting.</p>
        </div>
        {providers.length>0&&<div className="formSection" ref={access}>
          <CheckRow title="Enable these workers in all-in mode"
            detail="Send approved jobs to selected workers and use the available allowance down to the last local unit. Providers may charge overages."
            checked={enabled} onChange={setAllIn}/>
          {active('claude')&&<CheckRow title={<ResourceName id="opus">Include Claude Opus</ResourceName>}
            detail="Adds a writer sharing the Claude Code allowance." checked={opus} onChange={setOpus}/>}
          {active('devin')&&<>
            <div className="hint">After choosing the factory location, select a separate empty folder already trusted by Devin. The included worker checks SWE High’s current free tier before each prompt.</div>
            <CheckRow title="Use a metered Devin model" checked={metered} onChange={setMetered}
              detail="Pin an exact UID and require current quota readings. Check on-demand billing first."/>
            {metered&&pin('devin','Devin model UID','Copy a UID from the Devin catalog','[a-z0-9][a-z0-9._\\-]*')}
          </>}
          {active('glm')&&pin('glm','Included GLM model','Exact name on your Coding Plan','[gG][lL][mM]-[a-zA-Z0-9.\\-]+')}
          {active('openai')&&pin('openai','OpenAI grant model','gpt-…','gpt-[a-z0-9][a-z0-9._\\-]*')}
          {active('anthropic')&&pin('anthropic','Anthropic grant model','claude-…','claude-[a-z0-9][a-z0-9._\\-]*')}
          {canFollow&&<CheckRow title="Follow qualified models" checked={follow} onChange={setFollow}
            detail="Follow supported Claude, Codex, Antigravity and included Devin channels. Each new model must pass a live repair before it can run jobs."/>}
        </div>}
      </div>
      <div className="modalActions"><span className="secondary" role="status">
        {hasWorker?'No provider calls during creation':providers.length?'Tracking only · no workers enabled':'Empty pool · no workers enabled'}
      </span><button className="btn primary" disabled={app.pendingOp}><Plus size={15}/>Choose location</button></div>
    </form>
  </Modal>
}

export function SetupGuide({app,setup}:{app:App;setup:Setup}){
  const hasWorkers=setup.enabled.length>0
  return <Modal app={app} title={hasWorkers?'Your factory is ready':'Factory created'}>
    <div className="body">
      <div className="miniHeader good"><CircleCheck size={18}/><strong>{setup.workspace.file}</strong></div>
      {hasWorkers?<Detail label="Enabled workers"><WorkerNames ids={setup.enabled}/></Detail>:
        <div className="hint"><strong>{setup.tracking?'Tracking only':'Empty pool'} · No workers enabled</strong>
          <p>{setup.tracking?'Review usage and finish setting up your collectors.':'You can save team notes in this pool.'} To run jobs, create a factory with a local model or explicitly enable a connected worker.</p>
        </div>}
      {setup.steps.length>0&&<p>Use these commands with the Spool CLI. Complete any install step before refreshing a new collector.</p>}
      {setup.steps.map(step=><div key={step.id} className="codeBlock"><div className="between">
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
      <p>Ask the first eligible solo writer. Only the workers you choose here may see your messages, selected history and fleet totals. Spool can hand off within this list in all-in mode.</p>
      {order.map((id,index)=><div className="orderRow" key={id}>
        <span className="index">{index+1}</span><WorkerLabel id={id}/><State s={s} id={id}/><span className="push"/>
        <IconButton icon={ArrowUp} text={'Prioritize '+workerName(id)} disabled={index===0} run={()=>move(id,-1)}/>
        <IconButton icon={ArrowDown} text={'Lower '+workerName(id)} disabled={index===order.length-1} run={()=>move(id,1)}/>
        <IconButton icon={X} text={'Remove '+workerName(id)} run={()=>setOrder(order.filter(k=>k!==id))}/>
      </div>)}
      {!!others.length&&<h3>Available to add</h3>}
      {others.map(id=><button className="orderRow clickable" key={id} disabled={order.length>=16} onClick={()=>setOrder([...order,id])}>
        <Plus size={15}/><WorkerLabel id={id}/><State s={s} id={id}/></button>)}
      {!available.length&&<div className="hint">A leader needs an enabled model with a solo route and a live probe. Subscription and SSH workers also need all-in access.</div>}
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
          <b>From your request · {d.handoff.id}</b>
          <span><WorkerNames ids={[d.handoff.worker]}/> · Team revision {d.handoff.revision}</span>
          <p className="caption">Queueing acknowledges the request. Spool uses this mission and its checks. It can choose any eligible route from the workers below.</p>
          <p className="caption">Turning off sharing leaves submitted jobs in the queue. You can cancel a waiting job there.</p>
        </div>}
        <div className="statement"><Markdown app={app} text={d.goal} title="Goal"/></div>
        {d.handoff?<Detail label="Bound job"><code>{d.id}</code></Detail>:
          <div className="inputRow"><label className="field">Job ID<input required pattern="[a-z0-9_][a-z0-9_\-]{0,93}" value={id} onChange={e=>setId(e.target.value)} data-focus/></label>
            <label className="field">Priority<input type="number" min={0} max={255} required value={priority} onChange={e=>setPriority(Number(e.target.value))}/></label></div>}
        <Detail label="Kind of work">{d.family}</Detail><Detail label="Budget">{count(d.budget,'unit')} · up to {count(d.attempts,'attempt')}</Detail>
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
  const [jobs,setJobs]=useState(3), [seconds,setSeconds]=useState(0)
  const s=app.snapshot!, q=s.queue, busy=app.working||q.consumer_active
  if(busy)return <Modal app={app} title="Stop the queue">
    <div className="body">
      <RadioItem icon={Server} title="Stop after this step" description="Agents at work give their answer, and Spool saves how far each job is. It goes on from there next time." onClick={()=>app.control('checkpoint')}/>
      <RadioItem icon={Gauge} title="Finish the jobs at work" description="They go on until they are done. No other job starts." onClick={()=>app.control('drain')}/>
      <p>To hold back new jobs for a while and keep the queue running, choose Pause new work on the Queue page.</p>
    </div>
  </Modal>
  if(q.paused)return <Modal app={app} title="Allow new work">
    <div className="body"><p>New work is paused, so no job starts. Allow it, then run the queue.</p></div>
    <div className="modalActions"><button className="btn primary" onClick={()=>app.control('resume')}>Allow new work</button></div>
  </Modal>
  return <Modal app={app} title="Run queue">
    <form onSubmit={e=>{e.preventDefault();void app.work(jobs,seconds)}}>
      <div className="body">
        <p>Agents take the jobs that wait, and go on with those that stopped in the middle. Each change counts only once it passes the check of its job.</p>
        <Detail label="Waiting">{count(waitingJobs(s),'job')}{q.ready_plans>0&&' and '+count(q.ready_plans,'plan')}</Detail>
        <Detail label="Agents">{s.all_in?'All that are ready: subscriptions, credits, other computers and local models':'Local models only'}</Detail>
        <div className="inputRow"><label className="field">Accept work<select value={seconds} onChange={e=>setSeconds(Number(e.target.value))}>
          <option value={0}>Until no job can start</option><option value={900}>For 15 minutes</option><option value={3600}>For 1 hour</option>
          <option value={14400}>For 4 hours</option><option value={28800}>For 8 hours</option><option value={86400}>For 24 hours</option></select></label>
          <label className="field">Jobs at a time<input type="number" required min={1} max={16} value={jobs} onChange={e=>setJobs(Number(e.target.value))}/></label></div>
        <p>{s.all_in?'This can use up allowances of your accounts. ':''}No job gets more than its own budget.</p>
      </div>
      <div className="modalActions"><button type="button" className="btn" onClick={()=>app.open({type:'access'})}>Review access</button>
        <button className="btn primary" disabled={app.refreshing||!!app.readError}><Play size={14}/>Start queue</button></div>
    </form>
  </Modal>
}
