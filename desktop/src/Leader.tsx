import { useEffect, useRef, useState } from 'react'
import { flushSync } from 'react-dom'
import { ArrowUp, Check, ChevronDown, CircleAlert, ListRestart, LoaderCircle, MessageSquareText, RefreshCw, X } from 'lucide-react'
import { count, ownName, pretty, time, workerName } from './model'
import type { Action, Turn } from './types'
import type { App } from './useSpool'
import { leaderRange, type LayoutState } from './layout'
import { useLasting } from './lasting'
import { Empty, IconButton, Mark, WorkerMark } from './ui'
import { manner, obstacle, Picker, useAsked, Who } from './Picker'
import { Markdown } from './Reading'
import { Inbox } from './Inbox'

/** Opens the leader and gives this part of it, at once, so what is typed next goes there. */
export function leaderPart(app:App,id:'leader-message'|'leader-model'){flushSync(()=>app.setPanel(true));return document.getElementById(id)}
/** Opens the list of who can answer, from anywhere. */
export const whoAnswers=(app:App)=>leaderPart(app,'leader-model')?.click()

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
  const known=action&&action!=='none'&&Object.hasOwn(actions,action),{uses}=turn
  return <div className="turn">
    {turn.focus&&<div className="turnMeta" title={turn.focus.id}><MessageSquareText size={13}/>With a message from {turn.focus.from==='operator'?'you':ownName(turn.focus.from)}</div>}
    {turn.message&&<div className="question">{turn.message}</div>}
    <div className="speaker">{uses?<Who mark={uses.mark} name={uses.name} way={uses} size={19}/>:
      <>{turn.writer?<WorkerMark id={turn.writer} of="model" size={20}/>:<Mark size={16}/>}<b>{turn.writer?workerName(turn.writer):'Leader'}</b></>}<small>{time(turn.at)}</small></div>
    {turn.status==='verified'&&turn.answer?<div className="answer"><Markdown app={app} text={turn.answer} title={'Reply from '+(uses?.name??(turn.writer?workerName(turn.writer):'the leader'))}/></div>:<div className="held">
      <CircleAlert size={16}/><div><strong>{pretty(turn.status)}</strong>
        <p>{turn.status==='uncertain'?'The call broke off, and its agent may still work. You can resume this turn once it has ended.':'There is no checked reply for this turn.'}</p>
        {['paused','interrupted'].includes(turn.status)&&(turn.resume?.live&&turn.resume.allIn===app.session?.access.allIn?
          <button className="link" onClick={()=>app.ask(turn.message,false,{resume:turn.id})} disabled={app.sending}>Resume turn</button>:
          <p>Review the original access and resume with <code>spool lead --id {turn.id} --resume</code> using the original flags.</p>)}</div>
    </div>}
    <div className="turnMeta">
      {turn.status==='verified'&&<><Check size={13}/>Checked, </>}{count(turn.units,'unit')}{turn.handoffs>0&&', '+count(turn.handoffs,'handoff')}
    </div>
    {turn.status==='verified'&&known&&<button className="link" disabled={app.pendingOp} onClick={()=>run(action)}>{actions[action]}</button>}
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
export function Leader({app,state,close}:{app:App;state:LayoutState;close:()=>void}){
  const [input,setInput]=useLasting('leader.text','')
  const [useContext,setContext]=useLasting('leader.context',false)
  const [all,setAll]=useLasting('leader.all',false)
  const ref=useRef<HTMLDivElement>(null)
  const box=useRef<HTMLTextAreaElement>(null)
  const asked=useAsked(app),who=asked.now,[picking,setPicking]=useState<HTMLElement|null>(null)
  const ready=app.session?.access.trusted&&(!!app.leaders.length||!!who)
  const names=who?[who.m.name]:app.leaders.map(workerName),held=who&&obstacle(app.snapshot!,who,app.now)
  const prompts=state.layout.prompts.filter(x=>x.trim())
  const shown=app.history.turns.slice(0,all?40:4).reverse()
  const latest=app.history.turns[0]?.id
  useEffect(()=>{if(ref.current)ref.current.scrollTop=ref.current.scrollHeight},[latest,app.sending])
  async function send(){
    if(app.sending||!input.trim())return
    const message=input.trim()
    setInput('')
    if(asked.gone)asked.choose(who)
    const ok=await app.ask(message,useContext,{of:who?.way})
    if(!ok)setInput(message)
    else setContext(true)
    box.current?.focus()
  }
  const pickRoute=()=>{if(app.requireTrust())app.open({type:'route'})}
  const picked=()=>{flushSync(()=>setPicking(null));box.current?.focus()}
  return <aside className="leader" aria-label="Leader"><Resize state={state}/>
    <div className="leaderTitle"><h2>Leader</h2><span className="push"/>
      <IconButton text="Reload conversation" icon={RefreshCw} run={()=>app.pullHistory().catch(app.report)} disabled={!app.session?.access.trusted}/>
      <IconButton text="Close leader" icon={X} run={close}/>
    </div>
    <Inbox app={app} first/>
    <div className="thread" ref={ref}>
      {app.history.unreadable>0&&<p className="caption warn">{app.history.unreadable===1?'1 answer':app.history.unreadable+' answers'} could not be read.</p>}
      {shown.length>0&&app.history.turns.length>4&&<button className="link" onClick={()=>setAll(!all)}>{all?'Show only recent questions':'Show earlier questions'}</button>}
      {!shown.length&&!app.pending&&<Empty icon={MessageSquareText} title="Ask about your fleet" body={ready||!app.session?.access.trusted?
        'One of your agents answers. It knows how your jobs went, who can work now and what is left of each limit.':'Choose which of your agents may answer.'}/>}
      {shown.map(t=><Reply app={app} key={t.id} turn={t}/>)}
      {app.pending&&<><div className="question">{app.pending.message}</div><div className="thinking" role="status"><LoaderCircle size={15} className="spin"/>Waiting for a checked reply…</div></>}
    </div>
    {app.session?.access.trusted&&<div className="composeArea">
      {ready&&!app.sending&&!input&&prompts.length>0&&<div className="suggestions">{prompts.map(t=><button key={t} onClick={()=>{setInput(t);box.current?.focus()}}>{t}</button>)}</div>}
      {ready&&shown.length>0&&<label className="inlineCheck"><input type="checkbox" checked={useContext} onChange={e=>setContext(e.target.checked)}/>Include up to 4 recent questions and answers{app.history.turns.some(t=>t.focus)&&' (excludes message reviews)'}</label>}
      {asked.gone&&<p className="caption">{asked.gone} is no longer offered, so {who?who.m.name+' answers':'Spool picks'}.</p>}
      {held&&<p className="caption warn">{names[0]} cannot answer now: {held}. <button className="link" onClick={()=>asked.choose()}>Let Spool pick</button></p>}
      {ready?<div className="composer">
        <textarea id="leader-message" ref={box} placeholder="Message the leader…" aria-label="Message the leader" rows={3} value={input}
          disabled={app.sending} onChange={e=>setInput(e.target.value)} onKeyDown={e=>{
            if(e.key==='Enter'&&!e.shiftKey&&!e.nativeEvent.isComposing){e.preventDefault();void send()}
          }}/>
        <div className="between">
          <button className="whoButton" id="leader-model" title="Who answers" aria-label={'Who answers: '+(who?[who.m.name,manner(who.way)].filter(Boolean).join(', '):'Auto')} aria-haspopup="dialog" aria-expanded={!!picking} aria-keyshortcuts="Meta+J Control+J" onClick={e=>setPicking(e.currentTarget)}>
            {who?<Who mark={who.m.mark} name={who.m.name} way={who.way} size={18}/>:<><Mark size={18}/><b>Auto</b></>}<ChevronDown size={13}/>
          </button>
          <button className="send" aria-label="Send message" onClick={send} disabled={!input.trim()||app.sending}><ArrowUp size={18}/></button>
        </div>
        {picking&&<Picker app={app} state={state} asked={asked} near={picking} close={picked}/>}
      </div>:<button className="btn wideButton" onClick={pickRoute}><ListRestart size={16}/>Set up a leader</button>}
      {ready&&<details className="disclosure">
        <summary>Goes to {names[0]}{names.length>1&&' or its stand-ins'}, with data on your fleet and any notes you share with a team. <span className="link">Details</span></summary>
        {who&&<p>Nobody else gets it, even if {names[0]} cannot answer.</p>}
        {names.length>1&&<p>{names[0]} answers first. If it can’t, the next one gets the same: {names.slice(1).join(', ')}. <button className="link" onClick={pickRoute}>Change the order</button></p>}
        <p>Fleet data is how many jobs are in which state, your agents and accounts by name, who can work now, what is left of each limit and what is new in your tools.</p>
        <p>Team sharing may add project notes, pending leader handoffs and a network summary.</p>
        <p>No code, goals, commands, paths or computer names are in it, unless your notes say them.</p></details>}
    </div>}
  </aside>
}
