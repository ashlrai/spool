import type { ReactNode } from 'react'
import { count, duration, elapsed } from './model'
import type { Outside } from './types'
import type { App } from './useSpool'
import './outside.css'

const places={desktop:'in its app',terminal:'in a terminal',editor:'in an editor'}
/** A session without a sign of life for so long is over, as far as anybody can tell. */
const LATELY=900

/** What the person does outside Spool with this account, or null. It says nothing about jobs: whether
    Spool may use the account is another thing, and both are shown. `live` lets its threads run. */
export function outsideOf(app:Pick<App,'outside'|'snapshot'|'now'>,id:string):null|{words:string;agents:number;live:boolean;tip:ReactNode}{
  const accounts=app.snapshot?.accounts??[],mark=accounts.find(a=>a.id===id)?.mark
  // A tool is signed in to one account. With several plans of a kind that is the first.
  if(!mark||accounts.find(a=>a.mark===mark&&a.kind==='Subscription')?.id!==id)return null
  const all=app.outside.filter(s=>s.mark===mark)
  if(!all.length)return null
  const live=all.some(s=>s.working||app.now-s.seen<LATELY)
  return {words:live?'You work here':'You were here',agents:all.reduce((n,s)=>n+s.agents,0),live,tip:<OutsideTip all={all} now={app.now}/>}
}

/** Which sessions those are. It goes into the one tooltip of the account. */
function OutsideTip({all,now}:{all:Outside[];now:number}){
  return <div className="outsideTip">{all.slice(0,3).map((s,i)=><p key={s.id??i}>
      <b>{s.title??s.folder}</b>
      <span>{[s.tool+(s.app?' '+places[s.app]:''),s.title&&'project '+s.folder].filter(Boolean).join(', ')}</span>
      <span>{'For '+duration(now-s.since)+', last sign '+elapsed(s.seen,now).toLowerCase()}</span>
      {s.agents>0&&<span>{count(s.agents,'agent')+' of its own at work'}</span>}
    </p>)}
    {all.length>3&&<p>{count(all.length-3,'more session')}</p>}</div>
}
