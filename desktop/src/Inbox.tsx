import { useCallback, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { Check, LoaderCircle } from 'lucide-react'
import { helpFor } from './accounts'
import { Brand, brandKey } from './brands'
import { differences } from './Factories'
import { LeaderAvatar, LeaderIdentity, leaderName, type Profile } from './LeaderProfile'
import { draftsOf, late } from './lasting'
import { absolute, count, duration, elapsed, named, workerName, workName, workOf } from './model'
import { Slide } from './motion'
import { nameOf, services } from './names'
import { CheckRow, JobName, Kbd, Mark, Modal, useMore, WorkerMark } from './ui'
import type { Decided as Decision, Entry, Told } from './types'
import type { App } from './useSpool'
import './inbox.css'

/** What waits for this person: first what only the app knows, then the list that the engine makes. */
export function asks({session,snapshot}:App):Entry[]{
  const pool=(ask:string,why:string,label:string):Entry[]=>[{id:'pool',kind:'pool',ask,why,waiting:0,answers:[{id:'open',label,open:'pool',away:false}]}]
  return [...!session||session.access.trusted?[]:session.changed?
    pool('Allow the new version of your pool file?','It changed since you allowed it, so for now you can only look, pause and stop. '+differences(session.changed),'Allow this version'):
    pool('Do you trust the pool file of this factory?','Until then you can only look, and no agent runs.','Review access'),
  ...snapshot?.inbox?.entries??[]]
}
/** The question, and what else an agent said with it. Everybody else's words are Spool's own. */
function parts({snapshot}:App,{kind,ask}:Entry):[string,string?]{
  const own=/^(question|message)$/.test(kind)&&(kind==='question'?/^[^?]{1,200}\?/:/^.{1,200}?[.!?](?=\s|$)/).exec(ask)?.[0]
  // What a step of the leader says stands in quotes, and goes out word for word.
  const quote=kind==='step'?ask.indexOf('“'):-1,end=quote<0?ask.length:quote
  return own?[own,ask.slice(own.length).trim()]:[snapshot&&kind!=='question'&&kind!=='message'?named(ask.slice(0,end),snapshot)+ask.slice(end):ask]
}
/** Whom it is about: who asks, the account or tool that it needs, or whose job it is. */
function about({snapshot}:App,{from,provider,account,job}:Entry,size:number,profile:Profile):[ReactNode,string?]{
  const asks=snapshot?.queue.jobs.find(j=>j.id===job),id=from??(provider?null:asks?.writer),work=asks&&id?workOf(asks,id):undefined
  if(id==='leader')return [<LeaderAvatar size={size} profile={profile}/>,leaderName(profile)]
  // Who did not say more is "agent".
  if(id)return [<WorkerMark id={id} of="model" size={size} work={work}/>,id==='agent'?'An agent':work?workName(id,work):workerName(id)]
  const tool=services.find(x=>x.id===provider)
  const of=account?snapshot?.accounts?.find(a=>a.id===account):undefined
  const mark=of?.mark??(account&&brandKey(account)?account:undefined)??tool?.mark??provider
  return mark?[<Brand id={mark} size={size}/>,account?nameOf(account):tool?.label]:[null]
}
const brief=(seconds:number)=>duration(seconds).split(' ')[0]
/** Whether one answer can be for both. The engine says so for all that have a question in common. Two
 * steps of the leader can begin with the same words and go on with others. */
const alike=(a:Entry,b:Entry)=>a.kind===b.kind&&(a.kind!=='step'||a.why===b.why)&&(a.all?.ask??a.ask)===(b.all?.ask??b.ask)&&a.answers.map(x=>x.label).join()===b.answers.map(x=>x.label).join()

/** Where a person does what Spool cannot. */
function go(app:App,{job,account,key,provider,host}:Entry,to:string){
  const {navigate,open,snapshot,session}=app
  if(to==='pool')return session?.changed?void app.allow():open({type:'access'})
  // The app opens no browser.
  if(to.startsWith('https://'))return void app.copy(to)
  if(!app.requireTrust())return
  switch(to){
    case 'work':case 'factory':return open({type:to})
    case 'job':case 'change':return open({type:'job',id:job!,diff:to==='change'})
    case 'signin':{
      const id=Object.keys(snapshot!.workers).find(id=>{const w=snapshot!.workers[id];return w.provider===provider&&(w.peer??'local')===host})
      return id?open({type:'agent',id}):navigate('agents')
    }
    case 'credit':{
      const of=snapshot!.accounts?.find(a=>a.id===account)
      return of?.limits.length?open({type:'credit',account:of}):navigate('usage')
    }
    case 'key':{
      const of=snapshot!.accounts?.find(a=>a.id===account)
      if(of&&key)return open({type:'connect',account:of,replacement:key})
      return of?.fix==='key'?helpFor(of)![2](app,of):open({type:'factory'})
    }
    case 'offers':return navigate('usage','Offers')
    case 'queue':case 'improve':case 'updates':case 'analytics':return navigate(to)
    default:navigate(({disk:'compute',proposal:'memory',outbox:'network'} as const)[to]??'overview')
  }
}

type Said={answer:string}|{text:string}
/** How an answer goes: what it says meanwhile, or why it did not work. */
type Try={says?:string;failed?:string}

/** An answer, and below it what follows from it. */
const Way=({then,children}:{then?:string;children:ReactNode})=><div className="ibWay">{children}{then&&<small>{then}</small>}</div>

/** One question, with everything that answers it. */
function Ask({app,entry,same,tried,give,small,draft,each}:{app:App;entry:Entry;same:Entry[];tried?:Try;give:(all:Entry[],said:Said,says?:string)=>void;small:boolean;draft:Record<string,string>;each:()=>void}){
  const {profile}=useContext(LeaderIdentity)
  const alike=same.length>1?entry.all:undefined
  // Where words are the real answer, there is room for them from the start.
  const [typing,setTyping]=useState<boolean|'now'>(!alike&&!!entry.text&&entry.answers.length<2||!!draft[entry.id]),[text,setText]=useState(draft[entry.id]??'')
  // A question about several has only the answers that can be for all of them. Whoever writes
  // about one of them goes on with that one when more of its kind come.
  const all=typing?undefined:alike,e:Entry=all?{...entry,...all,text:undefined,answers:entry.answers.map((a,i)=>({...a,...all.answers[i]})).filter(a=>!a.open)}:entry
  const words=typing?e.text:undefined
  // The question also stands beside other pages, so what was begun here goes on there.
  useEffect(()=>{const begun=draft[entry.id]??'';setText(begun);if(begun)setTyping(true)},[app.page,draft,entry.id])
  const [question,rest]=parts(app,e),[mark,name]=about(app,e,20,profile),H=small?'h3':'h1',s=app.snapshot
  const doing=tried?.says??e.doing?.says,failed=tried?.failed??e.failed,busy=!!tried&&tried.failed===undefined
  const duetRead=e.kind==='page'&&e.account==='claude-duet',duetAt=duetRead?s?.windows['duet-week']?.observed_at:null
  const failure=duetRead&&failed==='Open the Claude Usage dialog in Chrome and check Accessibility access'?'Could not confirm a Claude Duet usage reading. Check access and the Claude Usage page in Chrome.':failed
  const first=e.answers.find(a=>!a.open),own=s?.inbox?.always.find(k=>k.kind===e.kind&&!k.on),label=(text:string)=>s&&e.kind!=='question'?named(text,s):text
  const best=small?'btn':'btn primary',send=()=>{if(text.trim()&&!busy)give([e],{text:text.trim()})}
  return <>
    <H className={rest===undefined?'':'theirs'} aria-live="polite">{question}</H>
    {rest&&<p className="ibRest">{rest}</p>}
    <p>{e.why}</p>
    {all?<p className="ibFacts">{same.slice(0,3).map(x=>x.job&&<span key={x.id}><JobName id={x.job}/></span>)}<button className="link" onClick={each}>{same.length>3?'Show all '+same.length:'One by one'}</button></p>:<p className="ibFacts">{name?<span className="inlineName">{mark}<span>{name}</span></span>:mark}
      {e.job&&<button className="link" onClick={()=>go(app,e,'job')}><JobName id={e.job}/></button>}
      {e.waiting>(e.job?1:0)&&<span>{count(e.waiting,'job')+(e.waiting===1?' waits':' wait')}</span>}
      {e.since&&app.now-e.since>59&&<span title={absolute(e.since)}>for {brief(app.now-e.since)}</span>}
      {e.due&&<b className="warn">{e.due>app.now?'due in '+brief(e.due-app.now):'due now'}</b>}</p>}
    {failure&&<p className="bad" role="alert">That did not work: {failure}</p>}
    {duetRead&&<p>{typeof duetAt==='number'&&Number.isSafeInteger(duetAt)&&duetAt>0&&s&&duetAt<=s.as_of?<span title={absolute(duetAt)}>Last recorded Duet weekly reading: {elapsed(duetAt,app.now)}. This is not a new reading.</span>:'No recorded Duet weekly reading is available in this ledger.'}</p>}
    {doing?<p className="ibDoing" role="status"><LoaderCircle size={16} className="spin"/>{doing}</p>:<>
      {words&&<textarea aria-label={words.label} placeholder={words.label} rows={small?2:3} value={text} autoFocus={typing==='now'} disabled={busy}
        onChange={x=>{setText(x.target.value);draft[e.id]=x.target.value}} onKeyDown={x=>{if(x.key==='Enter'&&!x.shiftKey&&!x.nativeEvent.isComposing){x.preventDefault();send()}}}/>}
      <div className="ibAnswers">
        {words&&<Way then={words.then}><button className={best} disabled={busy||!text.trim()} onClick={send}>Send</button></Way>}
        {e.answers.map((a,i)=><Way key={a.id} then={[a.then,!i&&e.best].filter(Boolean).join(' ')}><button className={!i&&!words?best:a.id==='cancel'?'btn apart':'btn'} disabled={busy}
          onClick={()=>a.open?go(app,e,a.open):give(all?same:[e],{answer:a.id},a.doing)}>{a.open?.startsWith('https://')?'Copy its link':label(a.label)}{!i&&!words&&!small&&<span aria-hidden><Kbd>Y</Kbd></span>}</button></Way>)}
        {e.text&&!typing&&<Way then={e.text.then}><button className="btn" disabled={busy} onClick={()=>setTyping('now')}>{e.text.label}</button></Way>}
      </div>
      {e.nothing&&<p>{e.nothing}</p>}
      {(same.length>1&&!all||own)&&<div className="ibAlways">
        {same.length>1&&!all&&first&&<button className="link" disabled={busy} onClick={()=>give(same,{answer:first.id},first.doing)}>“{label(first.label)}” for all {same.length}</button>}
        {own&&<label className="inlineCheck"><input type="checkbox" checked={false} disabled={busy||app.pendingOp} onChange={()=>always(app,e.kind,true)}/>From now on, {own.says[0].toLowerCase()+own.says.slice(1)}</label>}</div>}
    </>}
  </>
}

const always=(app:App,kind:string,on:boolean)=>void app.perform(async()=>{
  if(app.requireTrust()){await app.call({op:'always',kind,on});await app.pull()}
})
/** The kinds that Spool answers without this person, each with the way back. */
export function Alone({app}:{app:App}){
  return <Modal app={app} title="What Spool does by itself"><div className="body">
    {app.snapshot?.inbox?.always.map(k=><CheckRow key={k.kind} title={k.says} checked={k.on} disabled={app.pendingOp} onChange={on=>always(app,k.kind,on)}/>)}
    <p className="caption">What does not work after three tries comes to you. Sign-ins, keys, spending, messages to others and what may run are always yours.</p>
  </div></Modal>
}
/** The way there. While nothing goes by itself, only a list of questions is a reason to show it. */
function Own({app,offer=false}:{app:App;offer?:boolean}){
  const on=app.snapshot?.inbox?.always.filter(k=>k.on).length??0
  return on||offer?<button className="link ibOwn" onClick={()=>app.open({type:'alone'})}>{on?'Spool does '+count(on,'thing')+' by itself':'What Spool can do by itself'}</button>:null
}
/** Whether this person hears that something waits while they look elsewhere. It changes at once. */
export function Tell({app}:{app:App}){
  const {call,report}=app,[told,setTold]=useState<Told>()
  const waits=told?.app&&told.mac==='ask'
  const saves=useRef({begun:0,open:0,last:Promise.resolve() as Promise<unknown>}).current
  const read=useCallback(()=>{
    const begun=saves.begun
    void call<Told>({op:'tell'}).then(now=>{if(begun===saves.begun&&!saves.open)setTold(now)},()=>undefined)
  },[call,saves])
  useEffect(()=>{
    read()
    // macOS asks in a window of its own and tells nobody how that went.
    if(!waits)return
    const timer=setInterval(read,2000);return()=>clearInterval(timer)
  },[read,waits])
  if(!told||told.mac==='none')return null
  const set=(change:Partial<Pick<Told,'about'|'app'>>&{quiet?:string})=>{
    setTold({...told,...change,quiet:change.quiet===undefined?told.quiet:change.quiet==='none'?null:change.quiet})
    saves.begun++;saves.open++
    // One after the other, or a quick second change can be saved before the first and is lost.
    saves.last=saves.last.then(()=>call<Told>({op:'tell',...change}))
      .then(now=>{if(!--saves.open)setTold(now)},e=>{saves.open--;report(e);read()})
  }
  const [from,to]=(told.quiet??'22:00-07:00').split('-'),hours=(from:string,to:string)=>{if(from&&to)set({quiet:from+'-'+to})}
  const unsigned=told.mac==='unsigned'
  return <>
    <CheckRow title="Tell me when something waits" checked={told.app} disabled={unsigned&&!told.app} onChange={app=>set({app})}
      detail={unsigned?'Not in this version yet. It has no lasting signature, so macOS would ask you again after every update.':
        'One notification for all of it, at most every ten minutes. It says how much waits and of what kind, never what is asked.'}/>
    {told.app&&<div className="ibTell">
      {waits&&<p role="status">macOS asks you at the top right of the screen. <button className="link" onClick={()=>set({app:true})}>Ask again</button></p>}
      {told.mac==='denied'&&<p className="warn">macOS does not let Spool show it. Allow Spool in System Settings → Notifications.</p>}
      <CheckRow title="Only what a job waits for" checked={told.about==='stops'} onChange={on=>set({about:on?'stops':'everything'})}/>
      <CheckRow title="Quiet hours" checked={!!told.quiet} onChange={on=>set({quiet:on?'22:00-07:00':'none'})} detail="What comes then is told afterwards."/>
      {told.quiet&&<p className="ibHours"><label>From <input type="time" value={from} onChange={e=>hours(e.target.value,to)}/></label><label>to <input type="time" value={to} onChange={e=>hours(from,e.target.value)}/></label></p>}
    </div>}
  </>
}
/** What an answer brought about some minutes ago. */
function News({app}:{app:App}){
  const undo=(id:string)=>void app.perform(async()=>{
    if(app.requireTrust()){await app.call({op:'answer',ids:id,answer:'undo'});await app.pull()}
  })
  return <>{app.snapshot?.inbox?.done.map(n=><p key={n.id} className="ibNews"><Check size={15}/>{n.says}
    {n.undo&&<button className="link" disabled={app.pendingOp} onClick={()=>undo(n.id)}>Undo</button>}</p>)}</>
}
/** What the leader decided, from the list Home reads alone. Undo asks the question again. */
function Decided({app}:{app:App}){
  const rows=app.snapshot?.inbox?.decided??[]
  if(!rows.length)return null
  const undo=(row:Decision)=>{
    if(!app.requireTrust())return
    void app.leadStep(row.id.slice(0,row.id.lastIndexOf('.')),row.n,true)
  }
  return <div className="ibDecided" aria-label="What the leader decided">{rows.map(row=><div key={row.id}>
    <p className="ibNews"><Check size={15}/>{app.snapshot?named(row.says,app.snapshot):row.says}
      {row.undo&&<button className="link" disabled={app.pendingOp} onClick={()=>undo(row)}>Undo</button>}</p>
    {row.text&&<q>{row.text}</q>}
    {row.why&&<p className="caption">{row.why}</p>}
  </div>)}</div>
}
/** An empty Inbox can still have work waiting in the queue. */
export function Calm({app,children,blocked}:{app:App;children?:ReactNode;blocked?:boolean}){
  return <><News app={app}/><p className="ibCalm"><b role={app.readError?'status':undefined}>{app.readError?'Could not refresh the Inbox. Current requests are unknown.':blocked?'No Inbox requests.':'Nothing needs you.'}</b> <Own app={app}/></p>{children}<Decided app={app}/></>
}

/** The question that the menu bar asks for. Its page may open only after that. */
let wanted=''
export function want(id:string){wanted=id;window.dispatchEvent(new Event('spool-want'))}

/** What waits for this person, one question at a time, and nothing at all while nothing waits.
 *
 * On its page `children` stand beside the question, and the rest are lines below. With `first` it is only
 * the question and how many more there are, for a narrow place such as above a conversation. */
export function Inbox({app,first=false,compact=false,children}:{app:App;first?:boolean;compact?:boolean;children?:ReactNode}){
  const {profile}=useContext(LeaderIdentity),draft=draftsOf(app.session?.file)
  const [at,setAt]=useState(''),[tries,setTries]=useState<Record<string,Try|undefined>>({}),[fresh,setFresh]=useState(false),[apart,setApart]=useState<string[]>([]),[shown,more]=useMore(6,30)
  const section=useRef<HTMLElement>(null),before=useRef<string[]>([]),mine=useRef(false)
  const groups:Entry[][]=[]
  for(const e of asks(app)){const like=apart.includes(e.kind)?undefined:groups.find(([x])=>alike(x,e));if(like)like.push(e);else groups.push([e])}
  const order=groups.flat(),find=(id:string)=>order.find(e=>e.id===id)
  // It stays until it is answered, also when something more urgent comes: no button changes under a finger.
  // Then the one after it follows.
  const e=[at,...before.current.slice(before.current.indexOf(at)+1)].map(find).find(Boolean)??order[0]
  if(e&&e.id!==at)setAt(e.id)
  async function give(all:Entry[],said:Said,says?:string){
    if(!app.requireTrust())return
    const note=(row?:Try)=>setTries(was=>({...was,...Object.fromEntries(all.map(e=>[e.id,row]))}))
    mine.current=!!section.current?.contains(document.activeElement)
    note({says})
    let failed
    try{
      const answered=await app.call<{pending?:boolean}|null>({op:'answer',ids:all.map(e=>e.id).join(),...said})
      for(const e of all)if(answered?.pending)late.set(e.id,draft);else delete draft[e.id]
    }catch(e){failed=e instanceof Error?e.message:String(e)}
    await app.pull();note(failed===undefined?undefined:{failed})
  }
  const pick=(id:string)=>{setAt(id);section.current?.focus()}
  useEffect(()=>{
    if(first)return
    const take=()=>{if(wanted)setAt(wanted);wanted=''}
    take();window.addEventListener('spool-want',take);return()=>window.removeEventListener('spool-want',take)
  },[first])
  const next=()=>pick(order[(order.indexOf(e)+1)%order.length].id)
  useLayoutEffect(()=>{before.current=order.map(e=>e.id)})
  useLayoutEffect(()=>{
    // The button that was pressed is gone. Whoever types elsewhere keeps the focus.
    if(mine.current&&document.activeElement===document.body)section.current?.focus()
    mine.current=false
    // A second click or key was meant for the one before.
    setFresh(true)
    const timer=setTimeout(()=>setFresh(false),400);return()=>clearTimeout(timer)
  },[e?.id])
  useLayoutEffect(()=>{
    if(first||!e)return
    const key=(x:KeyboardEvent)=>{
      if(x.ctrlKey||x.metaKey||x.altKey||x.repeat||app.sheet||fresh||(x.target as HTMLElement).closest('input,textarea,select,[contenteditable],dialog'))return
      const answer=section.current?.querySelector<HTMLElement>('textarea,.ibAnswers button')
      if(x.key==='n')next()
      else if(x.key==='y'&&answer){x.preventDefault();if(answer.matches('button'))answer.click();else answer.focus()}
    }
    window.addEventListener('keydown',key);return()=>window.removeEventListener('keydown',key)
  })
  // Before the page is there, its question would only pass through the other place.
  if(!e||!app.snapshot)return first&&app.readError?<p className="caption warn ibReadWarning" role="status">Could not refresh the Inbox. Current requests are unknown.</p>:null
  const rest=groups.filter(g=>!g.includes(e)),left=order.length-1,condensed=compact&&order.length===1
  const ask=<section className={'inbox'+(first||condensed?' first':'')+(fresh?' fresh':'')} aria-label="Needs you" ref={section} tabIndex={-1}><News app={app}/>
    {!first&&app.readError&&<p className="caption warn" role="status">Last Inbox reading. Current requests are unknown.</p>}
    <Ask key={e.id} app={app} entry={e} same={groups.find(g=>g.includes(e))!} tried={tries[e.id]} give={give} small={first||condensed} draft={draft} each={()=>setApart([...apart,e.kind])}/>
    {first&&left>0&&<button className="link ibLeft" onClick={()=>app.navigate('overview')}>{left} more</button>}</section>
  // Keep the status outside the duplicate question panel, which Home hides at wide widths.
  if(first)return <>{app.readError&&<p className="caption warn ibReadWarning" role="status">Last Inbox reading. Current requests are unknown.</p>}{ask}</>
  if(condensed)return <>{children}{ask}<Own app={app}/></>
  const one=(x:Entry,others:Entry[])=>others.length&&x.all?x.all.ask:parts(app,x)[0]
  return <><div className="intro hero asking">{ask}<div>{children}</div></div>
    {left>0&&<section className="ibMore" aria-label="Also waits"><div className="sectionHead"><h2>{left} more</h2><button className="link" onClick={next}>Next<span aria-hidden><Kbd>N</Kbd></span></button></div>
      {rest.length>0&&<><div className="tableWrap"><table className="results asks"><Slide as="tbody">{rest.slice(0,shown).map(([x,...others])=><tr key={x.id} onClick={()=>pick(x.id)}>
        <td>{about(app,x,20,profile)[0]??<Mark size={20}/>}</td><td><button className="rowButton" title={one(x,others)}>{one(x,others)}</button></td>
        <td>{others.length?others.length+1+' of them':x.job?<JobName id={x.job}/>:about(app,x,20,profile)[1]}</td><td>{x.waiting>1&&count(x.waiting,'job')}</td>
        <td title={absolute(x.since??null)}>{x.since&&elapsed(x.since,app.now)}</td></tr>)}</Slide></table></div>{more(rest.length)}</>}</section>}
    <Own app={app} offer={left>0}/></>
}
