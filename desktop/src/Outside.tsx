import { useRef, useState, type ReactNode } from 'react'
import { LoaderCircle } from 'lucide-react'
import { Brand } from './brands'
import { count, duration, elapsed } from './model'
import { Markdown } from './Reading'
import type { Outside } from './types'
import type { App } from './useSpool'
import './outside.css'

const places={desktop:'in its app',terminal:'in a terminal',editor:'in an editor'}
/** A session without a sign of life for so long is over, as far as anybody can tell. */
const LATELY=900
const observed=(s:Outside,now:number)=>Number.isSafeInteger(s.seen)&&s.seen>0&&s.seen<=now
const recent=(s:Outside,now:number)=>observed(s,now)&&now-s.seen<LATELY

/** Outside scanners report activity, not a provider-authenticated execution. A stale
 * cached observation must not stay in the live loop if the scanner stops reporting. */
export const outsideKey=(s:Outside)=>s.mark+':'+(s.id??[s.app,s.folder,s.since].join(':'))
export function outsideWorking(sessions:Outside[],now:number){
  const seen=new Set<string>()
  return sessions.filter(s=>{
    if(!s.working||!recent(s,now))return false
    const key=outsideKey(s)
    if(seen.has(key))return false
    seen.add(key)
    return true
  })
}
export const outsideWorkLabel=(s:Outside)=>s.tool+', activity observed outside Spool on this computer; provider session unverified'

/** What the person does outside Spool with this account, or null. It says nothing about jobs: whether
    Spool may use the account is another thing, and both are shown. `live` lets its threads run. */
export function outsideOf(app:Pick<App,'outside'|'snapshot'|'now'>,id:string):null|{words:string;agents:number;live:boolean;say:string;tip:ReactNode}{
  const accounts=app.snapshot?.accounts??[],mark=accounts.find(a=>a.id===id)?.mark
  // Display provider-level observations once, without claiming a specific account.
  if(!mark||accounts.find(a=>a.mark===mark&&a.kind==='Subscription')?.id!==id)return null
  const all=app.outside.filter(s=>s.mark===mark&&observed(s,app.now))
  if(!all.length)return null
  const recentSession=all.some(s=>recent(s,app.now)),working=outsideWorking(all,app.now)
  const say=all.slice(0,3).map(s=>[s.title??s.folder,...facts(s,app.now)].join(', ')).join('. ')
  return {words:recentSession?'Recent sessions':'Past sessions',agents:working.reduce((n,s)=>n+s.agents,0),live:working.length>0,say,tip:<OutsideTip all={all} now={app.now}/>}
}

/** Which tool, which project and since when. */
const facts=(s:Outside,now:number)=>[[s.tool+(s.workbench?' in '+s.workbench:s.app?' '+places[s.app]:''),s.title&&'project '+s.folder].filter(Boolean).join(', '),
  'For '+duration(now-s.since)+', last sign '+elapsed(s.seen,now).toLowerCase(),...s.agents>0?[count(s.agents,'agent')+(s.working&&recent(s,now)?' of its own at work as reported':' last reported')]:[]]

/** Which sessions those are. It goes into the one tooltip of the account. */
function OutsideTip({all,now}:{all:Outside[];now:number}){
  return <div className="outsideTip"><p>Outside Spool; exact account not verified.</p>{all.slice(0,3).map((s,i)=><p key={s.id??i}>
      <b>{s.title??s.folder}</b>
      {facts(s,now).map(text=><span key={text}>{text}</span>)}
    </p>)}
    {all.length>3&&<p>{count(all.length-3,'more session')}</p>}</div>
}

/** Where the person steers from, as long as that is not here. One press lets the leader go on with it.
    It is gone once the leader was asked something after the last word there. */
export function Steering({app}:{app:App}){
  const now=app.outside.find(s=>s.steered),[state,setState]=useState<{of:Outside;text?:string;error?:string}|null>(null)
  // An answer that nobody waits for any more changes nothing.
  const turn=useRef(0)
  const s=state?.of??now,asked=app.history.turns[0]?.at??0
  if(!s||!app.session?.access.trusted||app.pending||!state&&(s.asked??0)<=asked)return null
  const told=!state&&!!app.carried&&app.carried.tool===s.tool&&app.carried.at>=(s.asked??0)
  async function go(of:Outside){
    const mine=++turn.current
    setState({of})
    try{
      if(!of.id)throw Error(of.tool+' does not say which chat that was. Tell the leader in a sentence what you work on.')
      const {brief}=await app.call<{brief:string}>({op:'outsideBrief',id:of.id})
      if(turn.current===mine)setState({of,text:brief})
    }catch(e){if(turn.current===mine)setState({of,error:e instanceof Error?e.message:String(e)})}
  }
  const leave=()=>{turn.current++;setState(null)}
  const give=()=>{app.carry({tool:s.tool,text:state!.text!});leave();document.getElementById('leader-message')?.focus()}
  return <section className="steering" aria-label="Where you steer from">
    <Brand id={s.mark} size={20}/>
    <b>{told?'The leader knows your '+s.tool+' chat':'You are steering from '+s.tool}</b>
    {told?<p>Ask it what comes next.</p>:
      !state?<p><span title={s.title}>{s.title??s.folder}</span><small>{elapsed(s.asked??s.seen,app.now).toLowerCase()}</small>
        <button className="link" onClick={()=>void go(s)}>Continue here</button></p>:
      state.error?<><p className="wraps" role="alert">{state.error}</p><p><button className="link" onClick={()=>void go(s)}>Try again</button><button className="link" onClick={leave}>Not now</button></p></>:
      state.text==null?<p role="status"><LoaderCircle size={12} className="spin"/><span>It sums up the chat, from its own plan</span><button className="link" onClick={leave}>Not now</button></p>:
      <><div className="steeringText" tabIndex={0}><Markdown app={app} text={state.text} title={'Your chat in '+s.tool}/></div>
        <p className="wraps">The leader gets this with your questions. The chat in {s.tool} stays as it is.</p>
        <p><button className="btn" onClick={give}>Give it to the leader</button><button className="link" onClick={leave}>Not now</button></p></>}
  </section>
}

/** What goes along with each question since then, for the details below the message. */
export function CarriedNote({app}:{app:App}){
  return app.carried&&<p>The summary of your {app.carried.tool} chat goes along too. <button className="link" onClick={()=>app.carry(null)}>Leave it out</button></p>
}
