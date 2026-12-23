import { useContext, useLayoutEffect, useRef, useState } from 'react'
import { ArrowRight, Check, LoaderCircle } from 'lucide-react'
import { count, duration, jobName, named, workerName } from './model'
import { differences } from './Factories'
import { nameOf, services } from './names'
import { Brand, brandKey } from './brands'
import { CheckRow, Kbd, Mark, Modal, useMore, WorkerMark, Workers } from './ui'
import type { Answer, Entry } from './types'
import type { App } from './useSpool'
import './inbox.css'

/** What waits for this person: what only this app knows, and then the list that the engine makes. */
export function waiting({session,snapshot}:App):Entry[]{
  const pool=(ask:string,why:string,label:string):Entry[]=>[{id:'pool',kind:'pool',ask,why,waiting:0,answers:[{id:'open',label,open:'pool',away:false}]}]
  return [...!session||session.access.trusted?[]:session.changed?
    pool('Allow the new version of your pool file?','It changed since you allowed it, so you can only look for now. '+differences(session.changed),'Allow this version'):
    pool('Do you trust the pool file of this factory?','You can only look at it until you do.','Review access'),
  ...snapshot?.inbox?.entries??[]]
}
/** An agent or a teammate wrote it. The rest are Spool's own words. */
const theirs=(e:Entry)=>e.kind==='question'||e.kind==='message'
const says=(app:App,e:Entry,text:string)=>theirs(e)?text:named(text,app.snapshot!)
const who=(e:Entry)=>e.from==='leader'?'Leader':e.from&&workerName(e.from)
const waits=(n:number)=>count(n,'job')+(n===1?' waits':' wait')
const alike=(a:Entry,b:Entry)=>a.kind===b.kind&&a.ask===b.ask&&String(a.answers.map(x=>x.label))===String(b.answers.map(x=>x.label))

/** Where a person does what Spool cannot. */
function go(app:App,e:Entry,to:string){
  const {navigate,open,snapshot,session}=app
  switch(to){
    case 'pool':return session?.changed?void app.allow():open({type:'access'})
    case 'work':return app.requireTrust()?open({type:'work'}):undefined
    case 'job':case 'change':return app.requireTrust()?open({type:'job',id:e.job!,diff:to==='change'}):undefined
    case 'signin':{
      const here=Object.entries(snapshot!.workers).find(([,w])=>w.provider===e.provider&&(w.peer??'local')===e.host)
      return here?open({type:'agent',id:here[0]}):navigate('agents')
    }
    case 'disk':return navigate('compute')
    case 'hands':return navigate('usage')
    case 'proposal':return navigate('memory')
    case 'outbox':return navigate('network')
    case 'queue':case 'improve':case 'updates':return navigate(to)
    // The app opens no browser.
    default:void app.copy(to)
  }
}

/** Who asks: an agent, a tool that is about to stop, or Spool itself. */
function Who({entry:e,size}:{entry:Entry;size:number}){
  const workers=useContext(Workers),tool=e.provider&&(services.find(x=>x.id===e.provider)?.mark??e.provider)
  return <span className="ibWho">{e.from&&Object.hasOwn(workers,e.from)?<WorkerMark id={e.from} size={size}/>:tool&&brandKey(tool)?<Brand id={tool} size={size}/>:<Mark size={size}/>}</span>
}
type Said={answer:string}|{text:string}
type Try={says?:string;failed?:string}

/** One question with everything that answers it. */
function Ask({app,entry:e,same,tried,give,hints,draft}:{app:App;entry:Entry;same:Entry[];tried?:Try;give:(all:Entry[],said:Said,says?:string)=>void;hints:boolean;draft:Record<string,string>}){
  // Where words are the real answer, there is room for them from the start.
  const [typing,setTyping]=useState(!!e.text&&e.answers.length<2||!!draft[e.id])
  const [text,setText]=useState(draft[e.id]??'')
  const label=(a:Answer)=>says(app,e,a.label),busy=tried?.says??e.doing?.says,failed=tried?.failed??e.failed
  const all=e.answers.find(a=>!a.open),standing=app.snapshot?.inbox?.always.find(k=>k.kind===e.kind&&!k.on)
  const send=()=>{if(text.trim())give([e],{text:text.trim()})}
  return <div className="ibAsk">
    <Who entry={e} size={30}/>
    <h2 className={theirs(e)?'theirs':undefined} aria-live="polite">{says(app,e,e.ask)}</h2>
    <p>{e.why}</p>
    <p className="ibFacts">{[who(e),e.account&&nameOf(e.account),e.job&&<button className="link" onClick={()=>go(app,e,'job')}>{jobName(e.job)}</button>,
      e.waiting>(e.job?1:0)&&waits(e.waiting),e.since&&'for '+duration(app.now-e.since),
      e.due&&<b className="warn">{e.due>app.now?'due in '+duration(e.due-app.now):'due now'}</b>].filter(Boolean).map((fact,i)=><span key={i}>{fact}</span>)}</p>
    {failed&&<p className="ibFailed" role="alert">Last try: {failed}</p>}
    {busy!==undefined?<p className="ibBusy" role="status"><LoaderCircle size={16} className="spin"/>{busy||'One moment…'}</p>:<>
      {typing&&<textarea aria-label={e.text!.label} placeholder={e.text!.label} rows={3} value={text} autoFocus={e.answers.length>1}
        onChange={x=>{setText(x.target.value);draft[e.id]=x.target.value}} onKeyDown={x=>{if(x.key==='Enter'&&!x.shiftKey&&!x.nativeEvent.isComposing){x.preventDefault();send()}}}/>}
      <div className="ibAnswers">
        {typing&&<button className="btn primary" disabled={!text.trim()} onClick={send}>Send</button>}
        {e.answers.map((a,i)=><button key={a.id} className={'btn'+(i||typing?a.id==='cancel'?' apart':'':' primary')} onClick={()=>a.open?go(app,e,a.open):give([e],{answer:a.id},a.doing)}>
          {a.open?.startsWith('https://')?'Copy its link':label(a)}{!i&&!typing&&hints&&<Kbd>Y</Kbd>}</button>)}
        {e.text&&!typing&&<button className="btn" onClick={()=>setTyping(true)}>{e.text.label}</button>}
      </div>
      {same.length>1&&<p className="ibMore">{same.length-1} more {same.length===2?'asks':'ask'} the same. {all&&<button className="link" onClick={()=>give(same,{answer:all.id},all.doing)}>Answer all {same.length} with “{label(all)}”</button>}</p>}
      {standing&&<label className="inlineCheck"><input type="checkbox" checked={false} disabled={app.pendingOp} onChange={()=>always(app,e.kind,true)}/>From now on, do this by yourself: {standing.says}</label>}
    </>}
  </div>
}
const always=(app:App,kind:string,on:boolean)=>void app.perform(async()=>{
  if(!app.requireTrust())return
  await app.call({op:'always',kind,on});await app.pull()
})
/** What Spool answers without a person, each with the way back. */
function Always({app,close}:{app:App;close:()=>void}){
  return <Modal app={app} title="What Spool does by itself" close={close}><div className="body">
    {app.snapshot?.inbox?.always.map(k=><CheckRow key={k.kind} title={k.says} checked={k.on} disabled={app.pendingOp} onChange={on=>always(app,k.kind,on)}/>)}
    <p className="caption">What does not work is tried three times and then comes to you. Sign-ins, keys, spending, messages to others and what may run are always yours.</p>
  </div></Modal>
}

/** What waits for this person, one question at a time. With `first` it is only that question and how many
 * more there are, for a narrow place beside something else, and nothing at all while nothing waits. */
export function Inbox({app,first=false}:{app:App;first?:boolean}){
  const [at,setAt]=useState(''),[tries,setTries]=useState<Record<string,Try>>({}),[list,setList]=useState(false)
  const section=useRef<HTMLElement>(null),draft=useRef<Record<string,string>>({}),since=useRef(0),mine=useRef(false)
  const groups:Entry[][]=[]
  for(const e of waiting(app)){const like=groups.find(([x])=>alike(x,e));if(like)like.push(e);else groups.push([e])}
  const order=groups.flat(),e=order.find(e=>e.id===at)??order[0],rest=groups.filter(g=>!g.includes(e))
  // It stays until it is answered, also when something more urgent comes. A button must not change under a finger.
  if(e&&e.id!==at)setAt(e.id)
  const [shown,more]=useMore(6,30)
  const next=()=>setAt(order[(order.indexOf(e)+1)%order.length].id)
  async function give(all:Entry[],said:Said,says=''){
    if(!app.requireTrust())return
    const mark=(row?:Try)=>setTries(was=>({...was,...Object.fromEntries(all.map(e=>[e.id,row]))}))
    mine.current=!!section.current?.contains(document.activeElement)
    mark({says})
    let failed=''
    try{await app.call({op:'answer',ids:all.map(e=>e.id).join(','),...said})}catch(e){failed=e instanceof Error?e.message:String(e)}
    await app.pull();mark(failed?{failed}:undefined)
  }
  useLayoutEffect(()=>{
    since.current=performance.now()
    // The button that was pressed is gone. Somebody who types elsewhere keeps the focus.
    if(mine.current&&document.activeElement===document.body)section.current?.focus()
    mine.current=false
  },[e?.id])
  useLayoutEffect(()=>{
    if(first||!e)return
    const key=(x:KeyboardEvent)=>{
      if(x.ctrlKey||x.metaKey||x.altKey||x.repeat||app.sheet||(x.target as HTMLElement).closest('input,textarea,select,[contenteditable],dialog'))return
      if(x.key==='n')next()
      // One that just came is not read yet.
      else if(x.key==='y'&&performance.now()-since.current>400){
        x.preventDefault()
        const field=section.current?.querySelector('textarea')
        if(field)field.focus();else section.current?.querySelector<HTMLElement>('.ibAnswers button')?.click()
      }
    }
    window.addEventListener('keydown',key);return()=>window.removeEventListener('keydown',key)
  })
  const own=app.snapshot?.inbox?.always.filter(k=>k.on).length??0,news=app.snapshot?.inbox?.done??[]
  if(!e&&first)return null
  return <section className={'inbox'+(first?' first':e?'':' none')} aria-label="Needs you" ref={section} tabIndex={-1}>
    {!first&&news.map(n=><p key={n.id} className="ibNews"><Check size={15}/>{n.says}</p>)}
    {e?<Ask key={e.id} app={app} entry={e} same={groups.find(g=>g.includes(e))!} tried={tries[e.id]} give={give} hints={!first} draft={draft.current}/>:
      <p className="ibNone">Nothing needs you.{own>0&&<> <button className="link" onClick={()=>setList(true)}>Spool answers {own===1?'one kind':own+' kinds'} by itself</button></>}</p>}
    {first?order.length>1&&<button className="link" onClick={()=>app.navigate('overview')}>{order.length-1} more<ArrowRight size={14}/></button>:e&&<>
      {order.length>1&&<div className="ibHead"><h3>{rest.length?'Then':'More'}</h3><button className="link" onClick={next}>Next<Kbd>N</Kbd></button></div>}
      {rest.length>0&&<><ul>{rest.slice(0,shown).map(([x,...others])=><li key={x.id}><button onClick={()=>setAt(x.id)}>
        <Who entry={x} size={18}/><b>{says(app,x,x.ask)}</b><span>{others.length?'':who(x)??(x.job&&jobName(x.job))}</span>
        <span>{others.length?count(others.length+1,x.job?'job':'time'):x.waiting>(x.job?1:0)?count(x.waiting,'job'):''}</span>
        <time>{x.since&&duration(app.now-x.since).split(' ')[0]}</time></button></li>)}</ul>{more(rest.length)}</>}
      <button className="link ibOwn" onClick={()=>setList(true)}>What Spool does by itself{own>0&&', '+own}</button></>}
    {list&&<Always app={app} close={()=>setList(false)}/>}
  </section>
}
