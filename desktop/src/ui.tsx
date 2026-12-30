import { useLasting } from './lasting'
import { Brand, brandKey, workerMarks } from './brands'
import { createContext, useContext, useLayoutEffect, useRef, useState, type MouseEvent, type ReactNode } from 'react'
import { flushSync } from 'react-dom'
import { Check, ChevronRight, CircleDot, Command, LoaderCircle, Monitor, Network, Search, X, type LucideIcon, Activity, Boxes, ChartNoAxesCombined, House, ListTodo } from 'lucide-react'
import { toolOf, why } from './inventory'
import type { Place } from './layout'
import { agentColor, calledOn, effortSays, jobName, jobNumber, jobState, meterName, ownName, plain, pretty, usesOf, workerName, workerState, workerTitle, worksWith } from './model'
import type { Job, Snapshot } from './types'
import type { App } from './useSpool'

export const placeIcons:Record<Place,LucideIcon>={home:House,live:Activity,work:ListTodo,resources:Boxes,insights:ChartNoAxesCombined}

/** The key that does the same with the command key, for screen readers and for the tip. */
const mac=()=>navigator.platform.includes('Mac')
/** Whether the key for commands is held. In a text on a Mac, Control moves the cursor and deletes. */
export const commanded=(e:{metaKey:boolean;ctrlKey:boolean})=>mac()?e.metaKey&&!e.ctrlKey:e.ctrlKey||e.metaKey
export const shortcut=(key:string)=>(mac()?'Meta+':'Control+')+key
export function IconButton({text,keys,icon:Icon,run,active=false,busy=false,disabled=false}:{text:string;keys?:string;icon:LucideIcon;run:()=>void;active?:boolean;busy?:boolean;disabled?:boolean}){
  return <button type="button" className={'iconButton'+(active?' active':'')} aria-label={text} title={text} aria-keyshortcuts={keys&&shortcut(keys)} onClick={run} disabled={disabled||busy}>
    {busy?<LoaderCircle className="spin" size={17}/>:<Icon size={17}/>}
  </button>
}
export function SearchBox({app,what}:{app:App;what:string}){
  return <label className="search"><Search size={15}/><input placeholder="Filter" type="search" aria-label={'Filter '+what}
    value={app.query} onChange={e=>app.setQuery(e.target.value)}/></label>
}
export function Switch({name,on,run,disabled=false,title}:{name:string;on:boolean;run:(on:boolean)=>void;disabled?:boolean;title?:string}){
  return <button type="button" role="switch" className="switch" aria-checked={on} aria-label={name} title={title} disabled={disabled} onClick={()=>run(!on)}/>
}
/** How wide an element is. A step spares a view that only needs a rough idea. */
export function useWidth<T extends HTMLElement>(start:number,step=1){
  const ref=useRef<T>(null),[width,setWidth]=useState(start)
  useLayoutEffect(()=>{
    const el=ref.current!,measure=()=>setWidth(el.clientWidth-el.clientWidth%step)
    measure()
    const watch=new ResizeObserver(measure)
    watch.observe(el);return()=>watch.disconnect()
  },[step])
  return [ref,width] as const
}
export const Workers=createContext<Snapshot['workers']>({})
/** The mark says the same as the name beside it. An account has that of its tool, such as the figure of Claude Code,
 * and where there is room that of its model's maker too. A model has only that of its maker, such as the spark of Claude. */
export function WorkerMark({id,of,size=22}:{id:string;of:'account'|'model';size?:number}){
  const workers=useContext(Workers), worker=Object.hasOwn(workers,id)?workers[id]:undefined
  const {tool,maker}=workerMarks(calledOn(id)??id,worker?.provider??worker?.tool,worker?.model)
  if(of==='model')return <Brand id={usesOf(id)?.mark??maker??(tool==='claude-code'?'claude':tool)??id} size={size}/>
  const mark=<Brand id={tool??id} size={size}/>
  return maker&&size>20?<span className="workerMark" title={worker?.model??undefined}>{mark}<span><Brand id={maker} size={Math.round(size*.5)}/></span></span>:mark
}
export function ResourceName({id,children}:{id:string;children?:ReactNode}){
  const key=id==='google'?'gemini':id
  return <span className="inlineName">{brandKey(key)&&<Brand id={key} size={20}/>}{children??id}</span>
}
/** A limit, with the mark of the account it belongs to. */
export function MeterName({id,s,children=meterName(id)}:{id:string;s:Snapshot|null;children?:ReactNode}){
  return <ResourceName id={s?.accounts?.find(a=>a.limits.some(l=>l.id===id))?.mark??id}>{children}</ResourceName>
}
export function WorkerNames({ids}:{ids:string[]}){
  return <span className="resourceNames">{ids.map(id=><WorkerLabel id={id} key={id}/>)}</span>
}
export function WorkerLabel({id}:{id:string|null|undefined}){
  const workers=useContext(Workers),worker=id&&Object.hasOwn(workers,id)?workers[id]:undefined
  return id?<span className="inlineName" title={workerTitle(id,worker?toolOf(id,worker):undefined)}><WorkerMark id={id} of="model" size={20}/><span>{workerName(id)}</span></span>:<span className="secondary">Unassigned</span>
}
export function jobWorkerEvidence(job:Job){
  const calling=job.status==='running'&&!job.away?job.calling:undefined
  if(calling?.workers.length)return calling.workers.map(id=>({
    id,source:'Selected' as const,uses:calling.uses&&Object.hasOwn(calling.uses,id)?calling.uses[id]:undefined
  }))
  const reported=job.pending===false&&!job.away&&['verified','failed','already_passing','abandoned','cancelled','unanswered'].includes(job.status)
  return job.writer?[{id:job.writer,source:'Reported' as const,uses:reported?job.uses:undefined}]:[]
}
/** A job's worker identity is not proof of the model that worker used. */
export function JobWorkers({job,unassigned=false}:{job:Job;unassigned?:boolean}){
  const workers=jobWorkerEvidence(job)
  if(!workers.length)return unassigned?<span className="secondary">Unassigned</span>:null
  return <span className="resourceNames">{workers.map(({id})=><span className="inlineName" key={id} title={id+': model evidence in job details'}>
    <Brand id={id} size={20}/><span>{ownName(id)}</span></span>)}</span>
}
export function JobModels({job}:{job:Job}){
  const workers=jobWorkerEvidence(job)
  return <section role="group" aria-label="Model evidence" className="jobModels">
    {!workers.length&&<Detail label="Model evidence">Model unknown</Detail>}
    {workers.map(({id,source,uses})=>{
      const known=typeof uses?.words==='string'&&uses.words.trim()&&typeof uses.model==='string'&&uses.model.trim()
      return <Detail key={id} label={known?source+' model':'Model unknown'}>
        <span className="jobModelIdentity"><Brand id={id} size={20}/>{ownName(id)}</span>
        {known?<><span className="jobModelWords">{uses!.mark&&<Brand id={uses!.mark} size={20}/>}<span>{plain(uses!.words)}</span></span>
          <code>{plain(uses!.model!)}</code><p className="caption">{source==='Selected'?'Selected for this call':'Named in this job receipt'}. Not a provider confirmation.</p></>:
          <p className="caption">No attributable model in this job record.</p>}
      </Detail>
    })}
  </section>
}
/** Who works and with what: the account first, then the model it runs just now. That of a session is chosen where it runs. */
export function AgentLabel({id}:{id:string}){
  const workers=useContext(Workers),worker=Object.hasOwn(workers,id)?workers[id]:undefined
  return <span className="agentLabel"><WorkerMark id={id} of={worker?'account':'model'} size={20}/><span><b>{worker?worker.account??toolOf(id,worker):workerName(id)}</b>{usesOf(id)?<ModelLine id={id}/>:worker?.target?.kind==='hosted_session'&&<small>In the cloud</small>}</span></span>
}
/** The model of an agent has the mark of the model, and the exact ID for who points at it. */
export function ModelLine({id}:{id:string}){
  const uses=usesOf(id),workers=useContext(Workers)
  const worker=Object.hasOwn(workers,id)?workers[id]:undefined,says=effortSays(id,worker?toolOf(id,worker):undefined)
  return <small className="modelLine" title={[uses?.model,says].filter(Boolean).join('\n')||undefined}>{uses?.mark&&<Brand id={uses.mark} size={12}/>}<span>{worksWith(id,Object.hasOwn(workers,id)?workers[id].account:null)}</span></small>
}
/** The thread around a mark is as long as what is left. Without a number there are only the stitches. */
export function RingThread({left,second,showSecond=second!=null}:{left?:number|null;second?:number|null;showSecond?:boolean}){
  return <svg className="ringThread" viewBox="0 0 36 36" aria-hidden="true">{(!showSecond?[{r:16,left}]:[{r:17,left},{r:14,left:second}]).map(({r,left})=><g key={r}><circle className={left==null?'unread':''} cx="18" cy="18" r={r}/>
    {!!left&&<circle className="left" cx="18" cy="18" r={r} pathLength="100" strokeDasharray={left+' 100'}/>}</g>)}</svg>
}
/** What a job is called. Those of a series differ in how they end, so a long name gives way before that. */
export function JobName({id}:{id:string}){
  const name=jobName(id),number=jobNumber(id),end=number||name.length<29?name.length:Math.max(name.lastIndexOf('-'),name.length-12)
  return <span className="jobName"><span>{name.slice(0,end)}</span>{name.slice(end)}{number&&<small> {number}</small>}</span>
}
export function Dot({tone}:{tone:string}){return <i className={'dot '+tone} aria-hidden/>}
export function Status({state}:{state:string}){
  return <span className={'status '+jobState(state)}><Dot tone={jobState(state)}/>{pretty(state)}</span>
}
export function State({s,id}:{s:Snapshot;id:string}){
  const w=s.workers[id]
  const label=workerState(s,id,w)
  return <span className={'status '+agentColor(label)} title={why(s,id,w).filter(Boolean).join('. ')||undefined}><Dot tone={agentColor(label)}/>{label}</span>
}
export function Mark({size=26}:{size?:number}){
  return <img src="/spool.svg" alt="" width={size} height={size}/>
}
/** How much of a long list to show, and the button for more, right after the list.
 * It starts over when `of` changes, such as a filter. */
export function useMore(first:number,step=first,of=''){
  const [at,setAt]=useLasting('more/'+first+of,{of,shown:first}), shown=at.of===of&&at.shown||first
  const more=(total:number)=>total>shown&&<button type="button" className="btn more" onClick={e=>{
    const list=e.currentTarget.previousElementSibling, rows=(list?.querySelector('tbody')??list)?.children, inside='button,summary,a'
    flushSync(()=>setAt({of,shown:shown+step}))
    // The button may be gone now, so a keyboard goes on at the first new row.
    const row=rows?.[shown] as HTMLElement|undefined
    ;(row?.matches(inside)?row:row?.querySelector<HTMLElement>(inside))?.focus()
  }}>Show {Math.min(total-shown,step)} more</button>
  return [shown,more] as const
}
export function Spin({text}:{text:string}){
  return <div className="loading" role="status"><LoaderCircle size={20} className="spin"/>{text}</div>
}
export function Empty({title,body,children,icon:Icon=CircleDot}:{title:string;body:string;children?:ReactNode;icon?:LucideIcon}){
  return <div className="empty"><Icon size={27}/><strong>{title}</strong><p>{body}</p>{children}</div>
}
// Only what is being used up warns when the bar fills.
export function MetricBar({value,spent=false}:{value:number|null;spent?:boolean}){
  return <div className={'meterBar '+(value==null?'unknown':spent&&value>=97?'urgent':spent&&value>=80?'tight':'')} aria-hidden>
    {value!=null&&<span style={{width:Math.min(100,value)+'%'}}/>}
  </div>
}
/** Opens a dialog and returns what closes it. The dialog takes the focus itself
    unless it names a field. Safari would ring Close, even after a click. */
export function openDialog(dialog:HTMLDialogElement){
  dialog.showModal()
  dialog.tabIndex=-1
  dialog.focus()
  dialog.querySelector<HTMLElement>('[data-focus]')?.focus()
  return ()=>dialog.close()
}
/** A press beside a dialog closes it, but not one that began in it: whoever marks text often lets go outside. */
export function usePressOutside(close:()=>void){
  const outside=useRef(false),on=(e:MouseEvent)=>e.target===e.currentTarget
  return {onMouseDown:(e:MouseEvent)=>{outside.current=on(e)},onClick:(e:MouseEvent)=>{if(outside.current&&on(e))close()}}
}
/** `own` marks a title that is somebody's own name for a thing. It keeps the text face. */
export function Modal({app,title,children,wide=false,own=false,close=app.close}:{app:App;title:string;children:ReactNode;wide?:boolean;own?:boolean;close?:()=>void}){
  const dialog=useRef<HTMLDialogElement>(null)
  // Closed while still on the page, so focus returns to what opened it.
  useLayoutEffect(()=>openDialog(dialog.current!),[])
  return <dialog ref={dialog} aria-label={title} className={wide?'wide':''}
    onKeyDown={e=>e.stopPropagation()} {...usePressOutside(close)}
    onCancel={e=>{e.preventDefault();e.stopPropagation();close()}}>
    <div className="modalContent">
      <div className="modalTitle"><h2 className={own?'own':undefined}>{title}</h2><IconButton icon={X} text="Close" run={close}/></div>
      {app.error&&<div className="errorBox" role="alert">{app.error}</div>}
      {children}
    </div>
  </dialog>
}
export function CheckRow({title,detail,checked,disabled,onChange}:{title:ReactNode;detail?:string;checked:boolean;disabled?:boolean;onChange:(v:boolean)=>void}){
  return <label className="checkRow"><input type="checkbox" checked={checked} disabled={disabled} onChange={e=>onChange(e.target.checked)}/>
    <span><b>{title}</b>{detail&&<small>{detail}</small>}</span></label>
}
export function RadioItem({icon:Icon,title,description,onClick,disabled}:{icon:LucideIcon;title:string;description:string;onClick:()=>void;disabled?:boolean}){
  return <button type="button" className="radioItem" disabled={disabled} onClick={onClick}>
    <Icon size={20}/><span><strong>{title}</strong><small>{description}</small></span><ChevronRight size={16}/>
  </button>
}
export function Detail({label,children}:{label:string;children:ReactNode}){
  return <div className="detail"><span>{label}</span><div>{children}</div></div>
}
export function Kbd({command=false,children}:{command?:boolean;children:ReactNode}){
  return <kbd>{command&&(navigator.platform.includes('Mac')?<Command size={12}/>:'Ctrl ')}{children}</kbd>
}
export function Host({name}:{name?:string|null}){
  const Icon=name?Network:Monitor
  return <span className="inlineName"><Icon size={14}/><span>{name||'This computer'}</span></span>
}
export const patchTone=(line:string)=>line.startsWith('diff ')||line.startsWith('@@')?'hunk':line.startsWith('+')?'insert':line.startsWith('-')?'remove':''
export function Validator({passed}:{passed:boolean}){
  return <span className={'status '+(passed?'good':'bad')}>{passed?<Check size={14}/>:<X size={14}/>}{passed?'Passed':'Failed'}</span>
}
