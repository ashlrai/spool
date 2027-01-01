import { memo, useCallback, useEffect, useId, useState, type KeyboardEvent } from 'react'
import { AppWindow, Brain, ChevronRight, FileText, FlaskConical, Hourglass, MessageSquareText, Pencil, Search, SquareTerminal, Undo2, X, type LucideIcon } from 'lucide-react'
import { absolute, allWork, count, duration, formatNum, ms, pretty, time as clock, usd } from './model'
import { spent } from './Spend'
import { tell } from './Tip'
import { Spin, Validator, WorkerLabel, WorkerNames } from './ui'
import './trace.css'
import { useSeconds, type App } from './useSpool'
import type { ActivityCall, Step, StepKind, TimeSplit, Trace, TraceCall } from './types'

// In the order of every bar. Kinds that belong together share a hue.
export const kinds:Record<StepKind,{label:string;icon:LucideIcon}>={
  thinking:{label:'Thinking',icon:Brain},replying:{label:'Replying',icon:MessageSquareText},
  reading:{label:'Reading',icon:FileText},searching:{label:'Searching',icon:Search},editing:{label:'Editing',icon:Pencil},
  command:{label:'Running',icon:SquareTerminal},testing:{label:'Testing',icon:FlaskConical},waiting:{label:'Waiting',icon:Hourglass},
}
const order=Object.keys(kinds) as StepKind[]
const color=(kind:StepKind)=>'var(--step-'+kind+')'
const share=(part:number,total:number)=>part*100<total?'<1%':Math.round(part*100/total)+'%'

function parts(time:TimeSplit,total:number){
  const rows=order.flatMap(kind=>time[kind]?[{kind:kind as StepKind|null,label:kinds[kind].label,took:time[kind]}]:[])
  const rest=total-rows.reduce((n,r)=>n+r.took,0)
  return rest*100>=total?[...rows,{kind:null,label:'Not recorded',took:rest}]:rows
}
/** How a time splits, as one bar. */
export function Split({time,total}:{time:TimeSplit;total:number}){
  const rows=parts(time,total).map(r=>({...r,says:r.label+' '+ms(r.took)+', '+share(r.took,total)}))
  return <span className="split" role="img" aria-label={rows.map(r=>r.says).join('. ')}>{rows.map(r=>
    <i key={r.label} title={r.says} style={{flexGrow:r.took,background:r.kind?color(r.kind):undefined}}/>)}</span>
}
/** The same in words. */
export function SplitList({time,total}:{time:TimeSplit;total:number}){
  return <ul className="splitList">{parts(time,total).map(r=>{
    const Icon=r.kind&&kinds[r.kind].icon
    return <li key={r.label}><i style={{background:r.kind?color(r.kind):undefined}}/>{Icon&&<Icon size={16}/>}{r.label}<b>{ms(r.took)}</b>{share(r.took,total)}</li>})}</ul>
}

/** Where space is short, folders give way before the file name does. */
export function Target({text}:{text:string}){
  const cut=text.lastIndexOf('/')+1||text.length
  return <code className="target"><span>{text.slice(0,cut)}</span>{text.slice(cut)}</code>
}

type CallAt=Pick<ActivityCall,'worker'|'step'|'start'>
const callKey=(c:CallAt)=>c.worker+'-'+c.step+'-'+c.start
const jobOf=(app:App,run:string)=>app.snapshot&&allWork(app.snapshot).find(j=>j.run===run)
/** What opens then. The steps of a session are only known where it runs. */
export const traceSays=(app:App,run:string)=>jobOf(app,run)?.away?'Show how it stands':'Show its steps'
/** A run opens as its job while the queue still knows it. */
export function openTrace(app:App,run:string,c?:CallAt){
  const id=run.replace(/^q-/,''), call=c?callKey(c):''
  if(app.requireTrust())app.open(jobOf(app,run)?{type:'job',id,call}:{type:'trace',run,call})
}

// A call at work lasts until now. Its first step can come before the next tick.
const length=(c:TraceCall,now:number)=>c.elapsed_ms??Math.max(1,((c.end??now)-c.start)*1000,...(c.steps??[]).map(s=>s.end??s.at))
/** Tools can run side by side. Each moment counts once. */
function split(steps:Shown[],total:number){
  const time:TimeSplit={}
  let until=0
  for(const s of steps){
    if(s.inferredEnd)continue
    const end=s.end??total
    if(end>until){time[s.kind]=(time[s.kind]??0)+end-Math.max(s.at,until);until=end}
  }
  return time
}

type Hand={worker:string;did:string;app:string;control?:string;item?:string;failed?:string}
/** A step in an app says which one, and why it failed. Below 0 its number means that only its start is known. */
type Shown=Step&{app?:string;why?:string;inferredEnd?:boolean}
const act=({did,control,item}:Hand)=>item?'choose '+item+' in '+control:
  did==='see'?'look':did==='picture'?'take a picture':did+(control?(did==='type'?' into ':' ')+control:'')
/** What an agent did in apps, in place of the tool calls it did it with. */
function withApps(c:TraceCall,hands:Trace[]):Shown[]{
  const inferred=new Set(c.inferred_ends??[])
  const told=(c.steps??[]).map(s=>inferred.has(s.n)?{...s,inferredEnd:true}:s)
  const left=hands.filter(e=>e.detail.worker===c.worker&&e.at>=c.start&&e.at<=(c.end??Infinity)).map(e=>({at:(e.at-c.start)*1000,hand:e.detail as Hand}))
  if(!left.length)return told
  const shown=(h:Hand)=>({kind:'command' as const,app:h.app,target:act(h),...(h.failed?{failed:true,why:h.failed}:{})})
  const steps=told.map(s=>{
    const tool=/(?:^|__)([a-z]+)$/.exec(s.target??'')?.[1]
    // These lines only know the second.
    const i=left.findIndex(l=>l.hand.did===tool&&l.at>s.at-2000&&l.at<(s.end??Infinity)+2000)
    if(i<0)return s
    const [{hand}]=left.splice(i,1),next=left[i]?.hand
    // Why it failed is a line of its own, after the one that says what was tried.
    if(s.failed&&!hand.failed&&next?.did===tool&&next?.failed)left.splice(i,1)
    return {...s,...shown(s.failed&&next?.failed?{...hand,failed:next.failed}:hand)}
  })
  return [...steps,...left.map(({at,hand},i)=>({n:-1-i,at,end:at,...shown(hand)}))].sort((a,b)=>a.at-b.at)
}

const says=(s:Shown,total:number)=>[
  s.n<0?'—':(s.inferredEnd?'~':'')+ms((s.end??total)-s.at),(s.app?'Using '+s.app+',':kinds[s.kind].label)+(s.target?' '+s.target:''),
  s.n<0?'After '+ms(s.at):s.inferredEnd?'Estimated span from '+ms(s.at)+': end not reported':(s.end==null?'Since ':'From ')+ms(s.at)+(s.end==null?', still going':' to '+ms(s.end))+', '+share((s.end??total)-s.at,total)+' of the call',
  ...(s.failed?['Failed'+(s.why?': '+s.why:'')]:[]),...(s.undone?['Put back what was there before']:[]),...(s.tokens?[formatNum(s.tokens)+' tokens']:[]),
]
const Row=memo(function Row({id,s,total,on,show}:{id:string;s:Shown;total:number;on:boolean;show:(n:number)=>void}){
  const {label,icon}=kinds[s.kind], Icon=s.app?AppWindow:icon, end=s.end??total
  const [took,what,...rest]=says(s,total)
  return <li id={id+s.n} role="option" aria-selected={on} aria-label={[what,took,...rest].join('. ')} title={[took+' '+what,...rest].join('\n')} onPointerEnter={()=>show(s.n)}>
    <span className="stepName"><Icon size={16} style={{color:color(s.kind)}}/>{s.app?<><span className="stepApp">Using {s.app}</span><span className="target"><span>{s.target}</span></span></>:<>{label}{s.target&&<Target text={s.target}/>}</>}
      {s.failed&&<em className="bad"><X size={16}/>Failed</em>}{s.undone&&<em className="warn"><Undo2 size={16}/>Taken back</em>}</span>
    <span className="stepTrack"><i className={s.failed?'failed':s.end==null?'open':undefined}
      style={{left:'min('+s.at/total*100+'%, 100% - 3px)',width:'max(3px, '+Math.min(end,total)/total*100+'% - '+s.at/total*100+'%)',background:color(s.kind)}}/>
      </span>
    <time>{took}</time>
  </li>
})

const ticks=[100,200,500,1000,2000,5000,10_000,15_000,30_000,60_000,120_000,300_000,600_000,1_200_000,3_600_000]
const FIRST=200
function Steps({steps,total}:{steps:Shown[];total:number}){
  const [at,setAt]=useState<number>()
  const [all,setAll]=useState(false)
  const id=useId()
  const rows=all?steps:steps.slice(0,FIRST)
  const every=ticks.find(t=>total/t<=5)??total
  const show=useCallback((n:number,move=false)=>{
    const row=document.getElementById(id+n)!
    if(move)row.scrollIntoView({block:'nearest'})
    setAt(n)
    return row
  },[id])
  function key(e:KeyboardEvent){
    const now=rows.findIndex(s=>s.n===at), last=rows.length-1
    const next={ArrowDown:now+1,ArrowUp:now-1,PageDown:now+10,PageUp:now-10,Home:0,End:last}[e.key]
    if(next===undefined)return
    e.preventDefault()
    tell(show(rows[Math.min(last,Math.max(0,next))].n,true))
  }
  return <div className="steps">
    <div className="stepAxis" aria-hidden><span/><span>{Array.from({length:Math.ceil(total/every)},(_,i)=>i*every).filter(t=>t<total*.94).map(t=>
      <time key={t} style={{left:t/total*100+'%'}}>{t?ms(t):'0'}</time>)}</span></div>
    <ul role="listbox" tabIndex={0} aria-label="Steps" aria-activedescendant={at===undefined?undefined:id+at} style={{['--every' as string]:every/total*100+'%'}}
      onKeyDown={key} onFocus={e=>{if(e.currentTarget.matches(':focus-visible'))tell(show(at??rows[0].n))}} onBlur={()=>setAt(undefined)} onPointerLeave={()=>setAt(undefined)}>
      {rows.map(s=><Row key={s.n} id={id} s={s} total={total} on={at===s.n} show={show}/>)}</ul>
    {rows.length<steps.length&&<button className="btn" onClick={()=>setAll(true)}>Show all {formatNum(steps.length)} steps</button>}
  </div>
}

const outcomes:Record<ActivityCall['outcome'],string>={working:'Working now',replied:'',quota:'Out of quota',declined:'Declined',
  rejected:'The answer could not be used',stopped:'Ended without an answer',lost:'Lost contact'}
// Dispatch records the size of the whole JSON request. Note IDs tell us
// what fit, never how many of those bytes the notes took.
function requestSummary({input_bytes:size,notes:sent=[],notes_omitted:left=[],earlier_patch:patch}:Trace['detail']){
  const words=[typeof size==='number'&&Number.isSafeInteger(size)&&size>0
    ?count(size,'byte')+' in this request, with no breakdown by source.':'Request size unknown.']
  // Note IDs start at one. The engine drops the oldest first and leaves empty lists out.
  if(!Array.isArray(sent)||!Array.isArray(left)||![...left,...sent].every((id,i)=>id===i+1)){
    words.push('Note coverage unknown.')
  }else if(sent.length||left.length){
    words.push((left.length?sent.length+' of ':'')+count(sent.length+left.length,'note')+' included.')
  }
  if(typeof patch==='boolean')words.push(patch?'Earlier patch included.':'Earlier patch omitted.')
  return words.join(' ')
}

type CallRow={c:TraceCall;steps:Shown[];total:number;request?:string}
function Call({c,steps,total,request,first,alone}:CallRow&{first:boolean;alone:boolean}){
  const [open,setOpen]=useState(first)
  // What it does right now is the last of its steps, which can be far below.
  const step=steps.filter(s=>s.end==null).at(-1),now=c.outcome==='working'&&step?says(step,total)[1]:''
  const end=outcomes[c.outcome],how=end&&end+(c.why?': '+c.why:now&&': '+now[0].toLowerCase()+now.slice(1))
  return <details className="traceCall" id={callKey(c)} open={open} onToggle={e=>setOpen(e.currentTarget.open)}>
    <summary><ChevronRight size={16}/><WorkerLabel id={c.worker} work={c}/><span>{c.role==='reader'?'Reviewing':'Writing'}{c.notes>0&&(c.notes===1?' with your note':' with '+c.notes+' notes')}</span>
      {how&&<span className={c.outcome==='working'?'blue':'warn'} title={now||undefined}>{how}</span>}
      <span className="push"/>{!!c.micro_usd&&<span className="number" title={spent([c])}>{usd(c.micro_usd)}</span>}{!alone&&<Split time={split(steps,total)} total={total}/>}<time>{ms(total)}</time></summary>
    {open&&request&&<p className="caption">{request}</p>}
    {open&&c.thought&&<p className="thought">{c.thought.replace(/\*\*/g,'')}</p>}
    {open&&(steps.length?<Steps steps={steps} total={total}/>:<p className="caption">{c.outcome==='working'?'No steps yet.':'This worker did not tell its steps, so only the whole call was timed.'}</p>)}
    {open&&!alone&&spent([c])&&<p className="caption">{spent([c])}.</p>}
    {open&&c.truncated&&<p className="caption">This call had more steps than Spool keeps.</p>}
  </details>
}

function Record({events}:{events:Trace[]}){
  return <details className="record"><summary><ChevronRight size={16}/>Record<span>{events.length} events</span></summary>
    <div className="events">{events.map((e,i)=><details key={i}>
      <summary><ChevronRight size={16}/><time title={absolute(e.at)}>{clock(e.at)}</time>
        {e.event==='hands'?<><b>Using {String(e.detail.app)}</b><span>{act(e.detail as Hand)}</span></>:<b>{pretty(e.event)}</b>}
        {Array.isArray(e.detail.workers)&&<WorkerNames ids={e.detail.workers} work={id=>e.calls?.find(c=>c.worker===id)??{}}/>}
        {Array.isArray(e.detail.notes)&&<span className="brandText">With {e.detail.notes.length===1?'your note':e.detail.notes.length+' notes'}</span>}
        {typeof e.detail.passed==='boolean'&&<span className={e.detail.passed?'good':'bad'}>{e.detail.passed?'Passed':'Failed'}</span>}
        {typeof e.detail.elapsed_ms==='number'&&<span>{ms(e.detail.elapsed_ms)}</span>}
      </summary>
      <pre>{JSON.stringify(e.detail,null,2)}</pre>
    </details>).reverse()}</div></details>
}

type Attempt={step:number;calls:CallRow[];check?:{passed:boolean;took:number}}
function attempts(all:Trace[],now:number){
  const rows:Attempt[]=[]
  const hands=all.filter(e=>e.event==='hands'),events=all.filter(e=>e.event!=='hands')
  events.forEach((e,i)=>{
    const step=Number(e.detail.step??1)
    let row=rows.at(-1)
    if(e.calls?.length){
      if(row?.step!==step)rows.push(row={step,calls:[]})
      const request=e.event==='dispatch'?requestSummary(e.detail):undefined
      row.calls.push(...e.calls.map(c=>({c,steps:withApps(c,hands),total:length(c,now),request})))
    }
    if(e.event==='check'&&row?.step===step)row.check={passed:e.detail.passed===true,took:e.at-events[i-1].at}
  })
  return rows
}

/** Every call of a run, step by step. Follows a run while an agent works. */
export function TraceView({app,run,live=false,focus}:{app:App;run:string;live?:boolean;focus?:string}){
  const [events,setEvents]=useState<Trace[]>()
  const [failure,setFailure]=useState('')
  const {call}=app,now=useSeconds()
  useEffect(()=>{
    let alive=true
    let timer:ReturnType<typeof setTimeout>
    async function get(){
      let more=live
      try{
        const rows=await call<Trace[]>({op:'trace',run})
        if(!alive)return
        more||=rows.some(e=>e.calls?.some(c=>c.outcome==='working'))
        setEvents(rows);setFailure('')
      }catch(e){if(alive)setFailure(String(e))}
      if(alive&&more)timer=setTimeout(get,1500)
    }
    void get()
    return()=>{alive=false;clearTimeout(timer)}
  },[call,run,live])
  const ready=!!events
  useEffect(()=>{if(ready&&focus)document.getElementById(focus)?.scrollIntoView({block:'nearest'})},[ready,focus])
  if(!events)return failure?<div className="errorBox" role="alert">{failure}</div>:<Spin text="Reading the steps…"/>
  const rows=attempts(events,now), calls=rows.flatMap(r=>r.calls)
  const total=calls.reduce((n,r)=>n+r.total,0), all=spent(calls.map(r=>r.c))
  const time:TimeSplit={}
  for(const r of calls)for(const [kind,took] of Object.entries(split(r.steps,r.total)) as [StepKind,number][])time[kind]=(time[kind]??0)+took
  const chosen=calls.some(r=>callKey(r.c)===focus)?focus:calls.length?callKey(calls.at(-1)!.c):''
  return <div className="trace">
    {failure&&<div className="errorBox" role="alert">{failure}</div>}
    {calls.length>0&&<div className="traceTotal"><p><b>{ms(total)}</b> of agent time in {calls.length===1?'1 call':calls.length+' calls'}{all&&', '+all}</p>
      <p className="caption">Worker calls are not model invocation counts. Steps are worker reports, not proof of execution or verification.{calls.some(r=>r.steps.some(s=>s.inferredEnd))&&' Estimated step ends are excluded from recorded time by kind.'}</p>
      <Split time={time} total={total}/><SplitList time={time} total={total}/></div>}
    {rows.map((r,i)=><section key={i}>
      <h3>Attempt {r.step}{r.check&&<><Validator passed={r.check.passed}/>{r.check.took>0&&<span>checks took {duration(r.check.took)}</span>}</>}</h3>
      {r.calls.map(row=><Call key={callKey(row.c)} {...row} first={callKey(row.c)===chosen||row.c.outcome==='working'} alone={calls.length===1}/>)}
    </section>)}
    <Record events={events}/>
  </div>
}
