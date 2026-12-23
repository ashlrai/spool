import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react'
import { Ellipsis } from 'lucide-react'
import { arranged, helpFor, instead, later, news, resting, roughly, said, share, spoken, tightest } from './accounts'
import { Brand } from './brands'
import { PoolSettings, useSort } from './Customize'
import type { LayoutState } from './layout'
import { duration, formatNum, jobName, jobsOf, workerName, workerState } from './model'
import { hostIn, hostName, loginOf } from './names'
import { beside, useTip } from './Tip'
import type { Account, Limit, Snapshot } from './types'
import { RingThread } from './ui'
import type { App } from './useSpool'
import './pool.css'

/** Without what the group already says. */
const short=(a:Account)=>a.name.replace(/ (subscription|organization)\b/,'')

/** What this factory draws from, always in sight: every account with what is left and when it starts over. */
export function Pool({app,state}:{app:App;state:LayoutState}){
  const {pool}=state.layout,{mini}=state
  const {groups,ids,groupOf,set}=arranged(app,state)
  const [at,setAt]=useState(''),[open,setOpen]=useState(false)
  const root=useRef<HTMLElement>(null),menu=useRef<HTMLDivElement>(null),list=useRef<HTMLDivElement>(null),[cut,setCut]=useState(false)
  const {drag,row,place}=useSort(ids,order=>set({order}),groupOf)
  const shown=ids.filter(id=>!pool.hidden.includes(id)),stop=shown.includes(at)?at:shown[0]
  const find=(what:string)=>root.current!.querySelector<HTMLElement>(what)!
  useLayoutEffect(()=>{if(menu.current)beside(root.current!,menu.current)})
  useEffect(()=>{
    if(!open)return
    const outside=(e:PointerEvent)=>{if(!(e.target as Element).closest('.poolHead,.poolMenu'))setOpen(false)}
    // Safari leaves a clicked button without focus, so the menu itself would not hear this key.
    const escape=(e:globalThis.KeyboardEvent)=>{if(e.key==='Escape'){e.stopPropagation();setOpen(false);find('.poolHead button').focus()}}
    window.addEventListener('pointerdown',outside);window.addEventListener('keydown',escape,true)
    return()=>{window.removeEventListener('pointerdown',outside);window.removeEventListener('keydown',escape,true)}
  },[open])
  const names=groups.map(g=>g.name).join(),{accounts}=app.snapshot??{}
  useLayoutEffect(()=>{
    if(!list.current)return
    const box=list.current,watch=new ResizeObserver(()=>setCut(box.scrollHeight>box.clientHeight+1))
    for(const el of [box,...box.children])watch.observe(el)
    return()=>watch.disconnect()
  },[names,!accounts])
  // An older engine has no list.
  if(!accounts)return null
  /** Where something happens first, for when not all of it is in sight. */
  const first=(key:'runs_out_at'|'resets_at')=>accounts.filter(a=>shown.includes(a.id)).flatMap(a=>a.limits.map(l=>({a,l,at:l[key]??0})))
    .filter(({at})=>at>app.now).sort((x,y)=>x.at-y.at)[0]
  // All groups share the columns, so only the first one with numbers names them.
  const top=groups.find(g=>g.name!==later&&g.accounts.some(a=>a.limits.length&&shown.includes(a.id)))
  function keys(e:KeyboardEvent){
    const i=shown.indexOf(stop),to=({ArrowDown:i+1,ArrowUp:i-1,Home:0,End:shown.length-1} as Record<string,number>)[e.key]
    if(to===undefined||!(e.target as Element).matches('.account'))return
    e.preventDefault()
    const next=shown[to]
    if(!next)return
    if(e.altKey)place(stop,next)
    else find(`[data-account="${CSS.escape(next)}"]`).focus()
  }
  return <section className="pool" aria-label="Resource pool" ref={root}>
    <header className="poolHead">{!mini&&<h2>Resource pool</h2>}
      <button className={'iconButton'+(open?' active':'')} aria-label="Arrange the resource pool" title="Arrange the resource pool" aria-expanded={open}
        onClick={()=>setOpen(!open)}><Ellipsis size={17}/></button></header>
    {open&&<div className="poolMenu customizeBody" role="group" aria-label="Arrange the resource pool" ref={menu}><PoolSettings app={app} state={state}/></div>}
    {cut&&!mini&&<div className="poolFirst">{([['runs_out_at','runs out','Runs out first'],['resets_at','resets','Resets next']] as const).map(([key,what,why])=>{
      const next=first(key)
      if(!next)return null
      const {a,l,at}=next,when=' in '+roughly(at-app.now),all=why+': '+a.name+', '+l.name+','+when
      // Safari on a Mac goes past a button that does not say it is a stop.
      return <button key={key} tabIndex={0} title={all} aria-label={all} onClick={()=>find(`[data-account="${CSS.escape(a.id)}"]`).focus()}>
        <Brand id={a.mark??'local'} size={17}/><span>{l.name}</span><span className={key==='runs_out_at'?'warn':undefined}>{what+when}</span></button>})}</div>}
    <div className={'poolList'+(pool.brief?' brief':'')} onKeyDown={keys} ref={list}>{groups.map(({name,accounts})=>{
      const rows=accounts.filter(a=>shown.includes(a.id))
      return rows.length>0&&<section key={name} aria-label={name}>
        {!mini&&<h3>{name}{name===top?.name&&<><span>{pool.used?'used':'left'}</span><span>resets</span></>}</h3>}
        {/* An account is as high as its limits need, so these are groups and no rows of a list. */}
        {rows.map(a=><div key={a.id} className={drag===a.id?'moving':undefined} {...row(a.id)}>
          <Row app={app} a={a} mini={mini} brief={pool.brief} used={pool.used} quiet={open||drag!==null} stop={a.id===stop} onStop={()=>setAt(a.id)}/></div>)}
      </section>})}
      {!shown.length&&!mini&&<p>{ids.length?'All accounts are hidden.':<>No account is connected yet. <button className="link" onClick={()=>app.navigate('integrations')}>Connect one</button></>}</p>}
    </div>
  </section>
}

function Row({app,a,mini,brief,used,quiet,stop,onStop}:{app:App;a:Account;mini:boolean;brief:boolean;used:boolean;quiet:boolean;stop:boolean;onStop:()=>void}){
  const {now}=app,tight=tightest(a),help=helpFor(a),name=<b>{brief?short(a):a.name}</b>
  const [word,warn]=a.never_read||!brief&&a.state==='needs_key'||brief&&(a.state==='unchecked'||a.state==='no_limit')?[brief?'':help?.[0],false]:news(a,now,brief)
  const {on,tip}=useTip(()=><AccountTip s={app.snapshot!} a={a} now={now} used={used}/>,quiet)
  const open=()=>help?help[1](app,a):a.kind==='API credit'&&a.limits.length?app.requireTrust()&&app.open({type:'credit',account:a}):a.limits.length?app.navigate('usage'):a.workers.length===1?app.open({type:'agent',id:a.workers[0]}):app.navigate('agents')
  return <><button className={'account'+(resting(a)?' resting':'')+(a.never_read?' later':'')} data-thread={a.mark??''} data-account={a.id} aria-label={spoken(a,now,used)+(help?'. '+help[0]:'')}
    aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown" tabIndex={stop?0:-1} onClick={open} {...on} onFocus={e=>{onStop();on.onFocus?.(e)}}>
    {mini?<Ring a={a}/>:<><Brand id={a.mark??'local'} size={17}/>
      {brief?<LimitRow l={a.never_read?undefined:tight} now={now} used={used} word={word} warn={warn}>{name}</LimitRow>:<>
        {name}{word&&<small className={warn?'warn':undefined}>{word}</small>}
        {!a.never_read&&a.limits.map(l=><LimitRow key={l.id} l={l} now={now} used={used} ends={a.state==='needs_key'}><span>{l.name.replace(/-hour\b/,'h')}</span></LimitRow>)}
      </>}</>}
  </button>{tip}</>
}

/** Its number and its time stand in columns, and a word in place of both where they would say nothing.
    So every thread is as long as the others. Only one line for each account hands over a word.
    When a credit ends stands beside the name, or here where the name has something else beside it. */
function LimitRow({l,now,used,word,warn,ends,children}:{l?:Limit;now:number;used:boolean;word?:string;warn?:boolean;ends?:boolean;children:ReactNode}){
  const said=word||l&&instead(l,now),end=l&&(l.resets_at??(word==null&&!ends?null:l.ends_at))
  return <span className={'limit '+(l?.state??'')}>{children}
    {said?<em className={warn||l?.state==='used_up'?'warn':undefined}>{said}</em>:
      l&&<><span className={l.runs_out_at?'warn':undefined}>{share(l,used)}</span><time>{end&&roughly(end-now)}</time></>}
    {l&&<Strand left={l.percent_left}/>}</span>
}

/** The thread of a limit is its meter. It has the color of whatever says `data-thread` around it. */
function Strand({left}:{left?:number}){
  return <span className={'strand'+(left==null?' none':'')} aria-hidden="true">{!!left&&<i style={{'--left':left} as CSSProperties}/>}</span>
}

/** Folded, the same thread goes around the mark. */
function Ring({a}:{a:Account}){
  const l=tightest(a)
  return <span className={'ring '+(l?.state??'')}>{l&&<RingThread left={l.percent_left} twin={a.mark==='claude-duet'}/>}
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
  // What holds for all limits is said once.
  const same=<K extends 'read_at'|'help'>(key:K)=>a.limits.every(l=>l[key]===a.limits[0][key])?a.limits[0]?.[key]:undefined
  const read=(at:number)=>'Read '+(now-at<60?'just now':roughly(now-at)+' ago')+'. ',at=same('read_at'),help=same('help')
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
          {end&&(l.state==='blocked'?'Opens again ':l.resets_at?over?'Reset ':'Resets ':over?'Ended ':'Ends ')+clock(end,now)+(over?'. ':', in '+duration(end-now)+'. ')}
          {l.dollars!=null&&'It was $'+formatNum(l.dollars)+' at first. '}
          {l.runs_out_at&&<span className="warn">At this pace it runs out {clock(l.runs_out_at,now)}, in {duration(l.runs_out_at-now)}. </span>}
          {l.lasts_until_reset&&'At this pace it lasts until then. '}
          {l.only_for&&'Only for '+l.only_for.map(workerName).join(', ')+'. '}
          {l.note&&tidy(l.note)+' '}{!at&&l.read_at&&read(l.read_at)}{!help&&l.help&&tidy(l.help)}</p>
      </section>})}
    {(at||help)&&<p>{at&&read(at)}{help&&tidy(help)}</p>}
    {a.free_reset&&<p>There is a free reset. It can be used until {clock(a.free_reset.use_by,now).replace(/^at /,'')}.</p>}
    {(jobs.length>0||idle.size>0)&&<ul>
      {jobs.slice(0,4).map(([name,job])=><li key={name+job}><b>{name}</b> works on {job}</li>)}
      {jobs.length>4&&<li>and {jobs.length-4} more</li>}
      {[...idle].map(([state,names])=><li key={state}><b>{names.join(', ')}</b> {state}</li>)}</ul>}
    {[a.note,a.cost?.jobs&&a.cost.says,a.about].map(text=>text&&<p key={text}>{tidy(text)}</p>)}
  </div>
}
