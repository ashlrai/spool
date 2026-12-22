import { useEffect, useRef, useState } from 'react'
import { flushSync } from 'react-dom'
import { ArrowRight, ArrowUp, Check, ChevronDown, CircleAlert, History, ListRestart, LoaderCircle, MessageSquareText, Settings2, X } from 'lucide-react'
import { currentJobs, elapsed, meterName, percent, pretty, sortedWindows, time, usedPercent, workerName } from './model'
import {ResourceName} from './ui'
import type { Action, Turn } from './types'
import type { App } from './useSpool'
import { leaderRange, type LayoutState } from './layout'
import { Dot, IconButton, Mark, WorkerMark } from './ui'
import { Markdown } from './Reading'

const actions:Record<Exclude<Action,'none'>,string>={
  status:'Open Home',queue:'Open the queue',usage:'Inspect usage',agents:'See every agent',changes:'Review changes',
  refresh:'Refresh readings',pause:'Pause admissions',resume:'Open admissions',checkpoint:'Stop at checkpoint',drain:'Drain queue',
}

function Reply({app,turn}:{app:App;turn:Turn}){
  const action=turn.action
  function run(action:Action){
    switch(action){
      case 'none':return
      case 'status':return app.navigate('overview')
      case 'refresh':return app.pull(true)
      case 'pause':case 'resume':case 'checkpoint':case 'drain':return app.control(action)
      default:return app.navigate(action)
    }
  }
  const known=action&&action!=='none'&&Object.hasOwn(actions,action)
  return <div className="turn">
    {turn.focus&&<div className="turnMeta" title={turn.focus.id}><MessageSquareText size={13}/>With a message from {turn.focus.from==='operator'?'you':workerName(turn.focus.from)}</div>}
    {turn.message&&<div className="question">{turn.message}</div>}
    <div className="speaker">{turn.writer?<WorkerMark id={turn.writer} size={20}/>:<Mark size={16}/>}
      <b>{turn.writer?workerName(turn.writer):'Leader'}</b><small>{time(turn.at)}</small></div>
    {turn.status==='verified'&&turn.answer?<div className="answer"><Markdown app={app} text={turn.answer} title={'Reply from '+(turn.writer?workerName(turn.writer):'the leader')}/></div>:<div className="held">
      <CircleAlert size={16}/><div><strong>{pretty(turn.status)}</strong>
        <p>{turn.status==='uncertain'?'The call broke off, and its agent may still work. You can resume this turn once it has ended.':'There is no checked reply for this turn.'}</p>
        {['paused','interrupted'].includes(turn.status)&&(turn.resume?.live&&turn.resume.allIn===app.session?.access.allIn?
          <button className="link" onClick={()=>app.ask(turn.message,false,turn.id)} disabled={app.sending}>Resume turn</button>:
          <p>Review the original access and resume with <code>spool lead --id {turn.id} --resume</code> using the original flags.</p>)}</div>
    </div>}
    <div className="turnMeta">
      {turn.status==='verified'&&<><Check size={13}/>Checked<span>·</span></>}
      {turn.units} {turn.units===1?'unit':'units'}{turn.handoffs>0?' · '+turn.handoffs+' handoffs':''}
    </div>
    {turn.status==='verified'&&known&&<button className="suggestedAction" disabled={app.pendingOp} onClick={()=>run(action)}>{actions[action]}<ArrowRight size={13}/></button>}
  </div>
}

function Digest({app}:{app:App}){
  const s=app.snapshot
  if(!s)return null
  const rows=sortedWindows(s,app.now).filter(([,r])=>usedPercent(r,app.now)!==null)
  const highest=[...rows].sort(([,a],[,b])=>usedPercent(b,app.now)!-usedPercent(a,app.now)!)[0]
  const last=currentJobs(s).filter(j=>j.status==='verified').sort((a,b)=>b.updated_at-a.updated_at)[0]
  const q=s.queue
  const headline=q.paused?'Admissions paused':q.stopping?'Draining the queue':q.consumer_active?'Queue active':(q.counts.queued??0)>0?'Ready to start':'Queue idle'
  return <div className="digest">
    <div className="speaker"><Mark size={18}/><b>Factory update</b><small>Local</small></div>
    <strong>{headline}</strong>
    <p>{q.counts.verified??0} {q.counts.verified===1?'job':'jobs'} verified{last?' · latest '+elapsed(last.updated_at,app.now):''}.</p>
    {highest&&<p><ResourceName id={highest[0]}>{meterName(highest[0])}</ResourceName> is {percent(usedPercent(highest[1],app.now))} used.</p>}
    {s.pending_reservations>0&&<p>{s.pending_reservations} {s.pending_reservations===1?'call':'calls'} reserved.</p>}
    {!app.leaders.length&&<p>Choose a model with a live probe to start a conversation.</p>}
  </div>
}
function Resize({state}:{state:LayoutState}){
  const [moving,setMoving]=useState(false)
  const width=useRef(0)
  const side=state.layout.side
  const clamp=(n:number)=>Math.round(Math.min(leaderRange[1],innerWidth*.44,Math.max(leaderRange[0],n)))
  const now=()=>document.querySelector('.leader')!.getBoundingClientRect().width
  // Move the CSS variable while dragging so no view renders until release.
  function drag(e:React.PointerEvent<HTMLDivElement>){
    if(e.button!==0)return
    e.preventDefault()
    const handle=e.currentTarget,start=e.clientX,from=now(),shell=handle.closest<HTMLElement>('.shell')!
    width.current=from;handle.setPointerCapture(e.pointerId);setMoving(true);document.body.classList.add('resizing')
    const slide=(m:PointerEvent)=>{width.current=clamp(from+(m.clientX-start)*(side==='left'?1:-1));shell.style.setProperty('--leader',width.current+'px')}
    const stop=()=>{
      handle.removeEventListener('pointermove',slide);handle.removeEventListener('lostpointercapture',stop)
      document.body.classList.remove('resizing')
      // Saved before anything else can happen, such as closing the window.
      flushSync(()=>{setMoving(false);state.change({leader:width.current})})
    }
    handle.addEventListener('pointermove',slide);handle.addEventListener('lostpointercapture',stop)
  }
  return <div className={'leaderSize'+(moving?' moving':'')} role="separator" aria-orientation="vertical" aria-label="Resize leader" tabIndex={0}
    aria-valuemin={leaderRange[0]} aria-valuemax={leaderRange[1]} aria-valuenow={state.layout.leader??324} title="Drag to resize. Double-click to reset."
    onPointerDown={drag} onDoubleClick={()=>state.change({leader:null})} onKeyDown={e=>{
      const step=e.key==='ArrowLeft'?-16:e.key==='ArrowRight'?16:0
      if(step){e.preventDefault();state.change({leader:clamp(now()+(side==='left'?step:-step))})}
    }}/>
}
export function Leader({app,state}:{app:App;state:LayoutState}){
  const [input,setInput]=useState('')
  const [useContext,setContext]=useState(false)
  const [all,setAll]=useState(false)
  const ref=useRef<HTMLDivElement>(null)
  const box=useRef<HTMLTextAreaElement>(null)
  const ready=app.session?.access.trusted&&!!app.leaders.length
  const prompts=state.layout.prompts.filter(x=>x.trim())
  const shown=app.history.turns.slice(0,all?40:4).reverse()
  const latest=app.history.turns[0]?.id
  useEffect(()=>{if(ref.current)ref.current.scrollTop=ref.current.scrollHeight},[latest,app.sending])
  async function send(){
    if(app.sending||!input.trim())return
    const message=input.trim()
    setInput('')
    const ok=await app.ask(message,useContext)
    if(!ok)setInput(message)
    else setContext(true)
    box.current?.focus()
  }
  const pickRoute=()=>{if(app.requireTrust())app.open({type:'route'})}
  return <aside className="leader" aria-label="Leader"><Resize state={state}/>
    <div className="leaderTitle"><MessageSquareText size={18}/><h2>Leader</h2><span className="push"/>
      <IconButton text="Reload conversation" icon={History} run={()=>app.pullHistory().catch(app.report)} disabled={!app.session?.access.trusted}/>
      <IconButton text="Leader order" icon={Settings2} run={pickRoute}/>
      <IconButton text="Close leader" icon={X} run={()=>app.setPanel(false)}/>
    </div>
    <div className="thread" ref={ref}>
      {app.history.unreadable>0&&<p className="caption warn">{app.history.unreadable} unreadable turns hidden.</p>}
      {shown.length>0&&app.history.turns.length>4&&<button className="link" onClick={()=>setAll(!all)}>{all?'Show recent turns':'Show earlier turns'}</button>}
      {!shown.length&&<Digest app={app}/>}
      {shown.map(t=><Reply app={app} key={t.id} turn={t}/>)}
      {app.pending&&<><div className="question">{app.pending.message}</div><div className="thinking" role="status"><LoaderCircle size={15} className="spin"/>Waiting for a checked reply…</div></>}
    </div>
    <div className="composeArea">
      {ready&&!app.sending&&!input&&prompts.length>0&&<div className="suggestions">{prompts.map(t=><button key={t} onClick={()=>{setInput(t);box.current?.focus()}}>{t}</button>)}</div>}
      {ready&&shown.length>0&&<label className="inlineCheck"><input type="checkbox" checked={useContext} onChange={e=>setContext(e.target.checked)}/>Include up to 4 recent turns{app.history.turns.some(t=>t.focus)&&' (excludes message reviews)'}</label>}
      {ready?<div className="composer">
        <textarea id="leader-message" ref={box} placeholder="Message the leader…" aria-label="Message the leader" rows={3} value={input}
          disabled={app.sending} onChange={e=>setInput(e.target.value)} onKeyDown={e=>{
            if(e.key==='Enter'&&!e.shiftKey&&!e.nativeEvent.isComposing){e.preventDefault();void send()}
          }}/>
        <div className="between">
          <button className="routeButton" title={app.leaders.map(workerName).join(' → ')} onClick={pickRoute}>
            <WorkerMark id={app.leaders[0]} size={20}/><b>{workerName(app.leaders[0])}</b>
            {app.leaders.length>1&&<span>+{app.leaders.length-1}</span>}<ChevronDown size={13}/>
          </button>
          <button className="send" aria-label="Send message" onClick={send} disabled={!input.trim()||app.sending}><ArrowUp size={18}/></button>
        </div>
      </div>:<button className="btn wideButton" onClick={pickRoute}><ListRestart size={16}/>{app.session?.access.trusted?'Set up a leader':'Review access'}</button>}
      <small className="disclosure"><Dot tone={ready?'teal':'dim'}/>{ready?
        'Selected workers can receive your message, included history and fleet data. Team sharing may add project notes, pending leader handoffs and a network summary.':
        'Conversation stays on this device until you send a message.'}</small>
    </div>
  </aside>
}
