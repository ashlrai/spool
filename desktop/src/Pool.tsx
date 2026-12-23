import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react'
import { Ellipsis } from 'lucide-react'
import { ahead, arranged, remark, resting, said, share, spoken, stateOf, tightest } from './accounts'
import { Brand } from './brands'
import { PoolSettings, useSort } from './Customize'
import type { LayoutState } from './layout'
import { duration, elapsed, formatNum, jobName, jobsOf, workerName, workerState } from './model'
import { hostIn, hostName, loginOf } from './names'
import { beside, useTip } from './Tip'
import type { Account, Limit, Snapshot } from './types'
import type { App } from './useSpool'
import './pool.css'

/** What this factory draws from, always in sight: every account with what is left and when it starts over. */
export function Pool({app,state}:{app:App;state:LayoutState}){
  const {pool}=state.layout,{mini}=state
  const {groups,ids,groupOf,set}=arranged(app,state)
  const [at,setAt]=useState(''),[open,setOpen]=useState(false)
  const root=useRef<HTMLElement>(null),menu=useRef<HTMLDivElement>(null)
  const {drag,row,place}=useSort(ids,order=>set({order}),groupOf)
  const shown=ids.filter(id=>!pool.hidden.includes(id)),stop=shown.includes(at)?at:shown[0]
  const find=(what:string)=>root.current!.querySelector<HTMLElement>(what)!
  useLayoutEffect(()=>{if(menu.current)beside(root.current!,menu.current)})
  useEffect(()=>{
    if(!open)return
    const outside=(e:PointerEvent)=>{if(!(e.target as Element).closest('.poolHead,.poolMenu'))setOpen(false)}
    window.addEventListener('pointerdown',outside);return()=>window.removeEventListener('pointerdown',outside)
  },[open])
  // An older engine has no list.
  if(!app.snapshot?.accounts)return <div className="push"/>
  function keys(e:KeyboardEvent){
    const i=shown.indexOf(stop),to=({ArrowDown:i+1,ArrowUp:i-1,Home:0,End:shown.length-1} as Record<string,number>)[e.key]
    if(to===undefined||!(e.target as Element).matches('.account'))return
    e.preventDefault()
    const next=shown[to]
    if(!next)return
    if(e.altKey)place(stop,next)
    else find(`[data-account="${CSS.escape(next)}"]`).focus()
  }
  return <section className="pool" aria-label="Resource pool" ref={root} onKeyDown={e=>{if(e.key==='Escape'&&open){e.stopPropagation();setOpen(false);find('.poolHead button').focus()}}}>
    {/* Safari leaves a clicked button without focus. Escape has to reach this menu. */}
    <header className="poolHead">{!mini&&<h2>Resource pool</h2>}
      <button className={'iconButton'+(open?' active':'')} aria-label="Arrange the resource pool" title="Arrange the resource pool" aria-expanded={open}
        onClick={e=>{e.currentTarget.focus();setOpen(!open)}}><Ellipsis size={17}/></button></header>
    {open&&<div className="poolMenu customizeBody" role="group" aria-label="Arrange the resource pool" ref={menu}><PoolSettings app={app} state={state}/></div>}
    <div className={'poolList'+(pool.brief?' brief':'')} onKeyDown={keys}>{groups.map(({name,accounts})=>{
      const rows=accounts.filter(a=>shown.includes(a.id)),limits=rows.flatMap(a=>pool.brief?tightest(a)??[]:a.limits)
      return rows.length>0&&<section key={name} aria-label={name}>
        {!mini&&<h3>{name}{limits.length>0&&<><span>{pool.used?'used':'left'}</span><span>{!pool.brief&&limits.some(l=>l.resets_at)&&'resets'}</span></>}</h3>}
        <ul>{rows.map(a=><li key={a.id} className={drag===a.id?'moving':undefined} {...row(a.id)}>
          <Row app={app} a={a} mini={mini} brief={pool.brief} used={pool.used} quiet={open||drag!==null} stop={a.id===stop} onStop={()=>setAt(a.id)}/></li>)}</ul>
      </section>})}
      {!shown.length&&!mini&&<p>{ids.length?'All accounts are hidden.':<>No account is connected yet. <button className="link" onClick={()=>app.navigate('integrations')}>Connect one</button></>}</p>}
    </div>
  </section>
}

function Row({app,a,mini,brief,used,quiet,stop,onStop}:{app:App;a:Account;mini:boolean;brief:boolean;used:boolean;quiet:boolean;stop:boolean;onStop:()=>void}){
  const {now}=app,state=stateOf(a,now),tight=tightest(a),icon=<Brand id={a.mark??'local'} size={17}/>
  const {on,tip}=useTip(()=><AccountTip s={app.snapshot!} a={a} now={now} used={used}/>,quiet)
  const open=()=>a.limits.length?app.navigate('usage'):a.workers.length===1?app.open({type:'agent',id:a.workers[0]}):app.navigate('agents')
  return <><button className={'account'+(resting(a)?' resting':'')} data-thread={a.mark??''} data-account={a.id} aria-label={spoken(a,now,used)}
    aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown" tabIndex={stop?0:-1} onClick={open} {...on} onFocus={e=>{onStop();on.onFocus?.(e)}}>
    {mini?<Ring a={a}/>:brief&&tight&&!state?<LimitRow l={tight} now={now} used={used} brief><span className="accountName">{icon}<b>{a.name.replace(/ (subscription|organization)\b/,'')}</b></span></LimitRow>:<>
      <span className="accountName">{icon}<b>{a.name}</b>{state&&<small className={a.state==='signed_out'?'warn':undefined}>{state}</small>}</span>
      {!brief&&a.limits.map(l=><LimitRow key={l.id} l={l} now={now} used={used}><span>{l.name}</span></LimitRow>)}
    </>}
  </button>{tip}</>
}

/** Its number and time stand in columns. A word for what is not as usual stands at the end of the thread. */
function LimitRow({l,now,used,brief,children}:{l:Limit;now:number;used:boolean;brief?:boolean;children:ReactNode}){
  const word=remark(l,now)
  return <span className={'limit '+l.state}>{children}
    <b className={l.state==='used_up'||l.runs_out_at?'warn':undefined}>{share(l,used)}</b><time>{ahead(l,now,brief)}</time>
    <span className="limitThread"><Strand left={l.percent_left}/>{word&&<small className={l.state==='used_up'?'warn':undefined}>{word}</small>}</span>
  </span>
}

/** The thread of a limit is its meter. It has the color of whatever says `data-thread` around it. */
function Strand({left}:{left?:number}){
  return <span className={'strand'+(left==null?' none':'')} aria-hidden="true">{!!left&&<i style={{'--left':left} as CSSProperties}/>}</span>
}

/** The same thread around a mark. Its round ends reach a little further than its length. */
function Ring({a}:{a:Account}){
  const l=tightest(a),left=l?.percent_left,whole=left!=null&&left>=100
  return <span className={'poolRing '+(l?.state??'')}>
    {l&&<svg viewBox="0 0 36 36" aria-hidden="true">{(a.mark==='claude-duet'?[17,14]:[16]).map((r,i)=><g key={r} className={i?'second':''}>
      <circle className={left==null?'none':''} cx="18" cy="18" r={r}/>
      {!!left&&<circle className="left" cx="18" cy="18" r={r} pathLength="100" strokeDasharray={whole?undefined:Math.max(.1,left-4)+' 100'} strokeDashoffset={whole?undefined:-2}/>}
    </g>)}</svg>}
    <Brand id={a.mark??'local'} size={17}/>{a.state==='signed_out'&&<em>!</em>}</span>
}

/** "Friday 6:00 PM", or "at 6:00 PM" where that is today. */
function clock(at:number,now:number){
  const day=new Date(at*1000),hours=day.toLocaleTimeString([],{hour:'numeric',minute:'2-digit'})
  if(day.toDateString()===new Date(now*1000).toDateString())return 'at '+hours
  return Math.abs(at-now)<6*86400?day.toLocaleDateString('en-US',{weekday:'long'})+' '+hours:day.toLocaleDateString('en-US',{month:'long',day:'numeric'})+', '+hours
}
const tidy=(text:string)=>text.replace(/'/g,'’')

/** All there is to know about an account. There is nothing in it to click. */
function AccountTip({s,a,now,used}:{s:Snapshot;a:Account;now:number;used:boolean}){
  const first=s.workers[a.workers[0]],login=first&&loginOf(first.provider,first.peer)
  const reads=[...new Set(a.limits.map(l=>l.read_at))],once=reads.length===1?reads[0]:undefined
  const jobs=a.workers.flatMap(id=>jobsOf(s,id).map(job=>[workerName(id),jobName(job.id)]))
  // Those that do nothing now, by the reason.
  const idle=new Map<string,string[]>()
  for(const id of a.workers)if(s.workers[id]&&!jobsOf(s,id).length){
    const state=workerState(s,id,s.workers[id]).toLowerCase()
    idle.set(state,[...idle.get(state)??[],workerName(id)])
  }
  return <div className="accountTip" data-thread={a.mark??''}>
    <header><Brand id={a.mark??'local'} size={22}/><span><b>{a.name}</b>
      <small>{a.kind}{a.maker&&a.maker!==a.name&&' from '+a.maker}{a.tool&&a.tool!==a.name&&', through '+a.tool}</small></span></header>
    {a.state==='signed_out'&&<p className="warn">It needs a sign-in.{login&&' Run '+login+' on '+hostIn(hostName(first.peer))+'.'}</p>}
    {a.paused_until&&<p className="warn">A call was refused. Spool uses it again {clock(a.paused_until,now)}, in {duration(a.paused_until-now)}.</p>}
    {a.limits.map(l=>{
      const end=l.resets_at??l.ends_at,over=l.state==='ended'||l.state==='started_over'
      return <section key={l.id} className={l.state}>
        <h4>{l.name}<b className={l.state==='used_up'?'warn':undefined}>{said(l,used)}</b></h4>
        <Strand left={l.percent_left}/>
        <p>{l.units_left!=null&&formatNum(l.units_left)+' of '+formatNum(l.units??0)+' units are left, by Spool’s own count. '}
          {end&&(l.resets_at?over?'Reset ':'Resets ':over?'Ended ':'Ends ')+clock(end,now)+(over?'. ':', in '+duration(end-now)+'. ')}
          {l.runs_out_at&&<span className="warn">At this pace it runs out {clock(l.runs_out_at,now)}, in {duration(l.runs_out_at-now)}. </span>}
          {l.lasts_until_reset&&'At this pace it lasts until then. '}
          {l.only_for&&'Only for '+l.only_for.map(workerName).join(', ')+'. '}
          {l.note&&tidy(l.note)+' '}{!once&&l.read_at&&'Read '+elapsed(l.read_at,now).toLowerCase()+'. '}{l.help&&tidy(l.help)}</p>
      </section>})}
    {once&&<p>Read {elapsed(once,now).toLowerCase()}.</p>}
    {a.free_reset&&<p>There is a free reset. It can be used until {clock(a.free_reset.use_by,now).replace(/^at /,'')}.</p>}
    {(jobs.length>0||idle.size>0)&&<ul>
      {jobs.slice(0,4).map(([name,job])=><li key={name+job}><b>{name}</b> works on {job}</li>)}
      {jobs.length>4&&<li>and {jobs.length-4} more</li>}
      {[...idle].map(([state,names])=><li key={state}><b>{names.join(', ')}</b> {state}</li>)}</ul>}
    {[a.note,a.about].map(text=>text&&<p key={text}>{tidy(text)}</p>)}
  </div>
}
