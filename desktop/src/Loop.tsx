import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Plus } from 'lucide-react'
import { drawn, reading, appearanceResting, share, stateOf } from './accounts'
import { Brand } from './brands'
import type { AtWork, Row } from './inventory'
import { allWork, duration, formatNum, jobName, jobNumber, modelOf, pretty, until, workOf } from './model'
import { openTrace, traceSays } from './Trace'
import type { Account, Job, Limit, Outside, ReportedCloud } from './types'
import { cloudReportLabel } from './reportedCloud'
import { outsideKey, outsideWorkLabel } from './Outside'
import { still, timing } from './motion'
import { RingThread, useWidth } from './ui'
import { useReport, type Report } from './useReport'
import type { App } from './useSpool'
import './loop.css'

// The two o's of the name, as brand/draw.py has them: reels of radius 39 whose
// centers are 94 apart, and one thread 26 wide around both.
const R=39, HALF=47, WIDE=198, HIGH=104, {PI,acos,cos,sin,sqrt}=Math
const FRONT='M242 63A39 39 0 1 0 274.36 123.77L303.64 80.23A39 39 0 1 1 336 141', BEHIND='M242 63A39 39 0 0 1 274.36 80.23L303.64 123.77A39 39 0 0 0 336 141'
const LEAN=acos(R/HALF), TURN=R*(1.5*PI-LEAN), ACROSS=2*sqrt(HALF*HALF-R*R), LONG=TURN+ACROSS+R*(PI/2-LEAN)
const ROUND=270_000

/** Where the thread is after this share of a round, from the middle of the drawing.
 * It begins on top of the left reel, and its second half mirrors the first. */
function spot(share:number):[number,number]{
  const half=share*2, side=half%2<1?1:-1, s=half%1*LONG
  if(s<TURN)return [side*(R*cos(PI/2+s/R)-HALF),-R*sin(PI/2+s/R)]
  if(s<TURN+ACROSS){const t=1-2*(s-TURN)/ACROSS;return [side*t*(R*cos(LEAN)-HALF),t*R*sin(LEAN)]}
  const a=PI+LEAN+(s-TURN-ACROSS)/R
  return [side*(R*cos(a)+HALF),R*sin(a)]
}

/** Seats around the loop. Their number is odd, so where the thread crosses itself they pass in
 * turn, and a bead is just small enough for that. */
const SEATS=11
/** A bead keeps its seat while others come and go, and a new one takes the freest. */
function useSeats(keys:string[]){
  const by=useRef(new Map<string,number>()).current
  for(const key of [...by.keys()])if(!keys.includes(key))by.delete(key)
  for(const key of keys)if(!by.has(key)){
    // Like magnets that push each other away: whoever is near counts most.
    const push=(seat:number)=>[...by.values()].reduce((sum,other)=>{const d=Math.abs(seat-other);return sum+1/Math.min(d,SEATS-d)**2},0)
    by.set(key,Array.from({length:SEATS},(_,seat)=>seat).reduce((a,b)=>push(b)<push(a)?b:a))
  }
  return by
}
/** A bead for each job at work. More than there are seats would be too small to tell apart, so then all
 * with the same mark are one, with their number. It stays so until there are clearly fewer again. */
function useBeads(all:AtWork,local:number){
  const many=useRef(false), jobs=new Map<string,AtWork>()
  many.current=all.length+local>(many.current?SEATS-4:SEATS)
  for(const work of all){const key=many.current?work.row.mark:work.key;jobs.set(key,[...jobs.get(key)??[],work])}
  const beads=[...jobs].map(([key,jobs])=>({key,jobs}))
  const seats=beads.length+local>SEATS?SEATS-1:SEATS
  // Reserve space for the distinct local reports, but never hide every observed job.
  const places=Math.min(local,seats-Number(beads.length>0)),shown=beads.slice(0,seats-places)
  return {beads:shown,places,more:all.length-shown.reduce((n,bead)=>n+bead.jobs.length,0)}
}

type Bead=ReturnType<typeof useBeads>['beads'][number]
/** A bead whose job is done shrinks first, then leaves. Reduced motion skips that. */
function useLeavingBeads(beads:Bead[]){
  const [leaving,setLeaving]=useState<Bead[]>([])
  const held=useRef(beads), latest=useRef(beads), keys=beads.map(bead=>bead.key).join()
  latest.current=beads
  useEffect(()=>{
    const gone=held.current.filter(bead=>!latest.current.some(now=>now.key===bead.key))
    held.current=latest.current
    if(!gone.length||still()){if(still())setLeaving([]);return}
    setLeaving(gone)
    const timer=setTimeout(()=>setLeaving([]),timing('--fast').duration)
    return()=>clearTimeout(timer)
  },[keys])
  return leaving.filter(bead=>!beads.some(now=>now.key===bead.key))
}

/** Name the tool whose mark is shown; the model and effort remain secondary. At work it is the model of that job. */
function loopName(row:Row,job?:Job){
  const tool=row.mark==='claude-code'?'Claude Code':row.mark==='codex'?'Codex':row.tool,model=job?modelOf(row.worker!,workOf(job,row.worker!))?.name:row.model
  return model&&model!==tool?tool+' ('+model+')':tool
}

function currentLimit(l:Limit|undefined,now:number){
  return !!l&&['current','used_up'].includes(l.state)&&
    (l.resets_at??l.ends_at??Infinity)>now&&(l.read_at==null||l.read_at<=now)
}
function ringPercent(l:Limit|undefined,now:number,updating?:Set<Limit>){
  if(!l||!currentLimit(l,now)&&!updating?.has(l))return
  const p=l.percent_left
  return typeof p==='number'&&Number.isFinite(p)&&p>=0&&p<=100?p:undefined
}
/** A queue read can age a limit while the live request is still out. Remember only which
 * readings we drew. The engine must still supply that very reading on this account. */
function useUpdatingRings(app:App,shown:Set<Account>){
  const s=app.snapshot!,previous=useRef<{session:App['session'];samples:Set<string>}|null>(null)
  const samples=new Set<string>(),updating=new Set<Limit>()
  useLayoutEffect(()=>{previous.current={session:app.session,samples}})
  if(app.readError||!app.session?.access.trusted||!s.pool_sha256)return updating
  const pending=app.refreshing&&s.live===false&&previous.current?.session===app.session
  // A job can take a ring off screen mid-refresh. Still check its sample while it is away.
  for(const a of pending?s.accounts??[]:shown){
    if(!a.id||!['ready','old','used_up'].includes(a.state))continue
    for(const l of drawn(a)){
      const end=l.resets_at??l.ends_at,read=l.read_at,w=s.windows[l.id]
      if(!l.id||!read||!Number.isSafeInteger(read)||read<0||read>app.now||read>s.as_of||
        !end||!Number.isSafeInteger(end)||end<=app.now||w?.expired||w?.doubt||l.tried_at!=null&&l.tried_at>=read)continue
      const key=JSON.stringify([s.pool_sha256,s.all_in,a.id,a.name,a.kind,a.mark,a.workers,a.groups,
        l.id,l.only_for,w?.grant_check?.binding_sha256,read,l.resets_at,l.ends_at,l.percent_left])
      const held=pending&&previous.current?.samples.has(key)
      if(!shown.has(a)&&!held)continue
      if(ringPercent(l,app.now)!=null)samples.add(key)
      else if(held&&l.state==='old'&&!l.note){
        samples.add(key)
        if(shown.has(a))updating.add(l)
      }
    }
  }
  return updating
}
function accountFacts(account:Account,limits:ReturnType<typeof drawn>,now:number){
  const state=stateOf(account,now)||pretty(account.state).toLowerCase()
  return [account.name,state,...limits.flatMap(l=>{
    const left=share(l,false)
    const known=left?(l.estimated?'about ':'')+left+' left':reading(l,now,false).word
    const end=l.resets_at??l.ends_at,when=end&&end>now?(l.resets_at?'resets in ':'ends in ')+until(end,now):''
    const amount=currentLimit(l,now)?known:l.read_at!=null&&l.read_at>now?'reading timestamp in future; current limit unknown':
      l.state==='old'||['current','used_up'].includes(l.state)&&end!=null&&end<=now?
        (left?'last read '+known+'; ':'')+'current limit unknown':
      l.state==='blocked'?[state==='blocked'?'':'blocked',left?'last read '+known:''].filter(Boolean).join(', ')||state:
      reading(l,now,false).word||'current limit unknown'
    const text=[amount===state?'':amount,when].filter(Boolean).join(', ')
    return text?[account.kind==='Subscription'?l.name+': '+text:text]:[]
  })]
}

const WEEK=7*86_400
type Landings=Report&{landed:number;landings:{at:number;angle:string;asked_at?:number|null}[]}
/** What the improvement loop did in the last seven days. Its record holds only the newest changes, so the
 * numbers of a busy week begin where that does, and say so. A factory without the loop asks for nothing. */
function Week({app}:{app:App}){
  const s=app.snapshot!, own=useMemo(()=>allWork(s).some(job=>jobNumber(job.id)),[s])
  const {data}=useReport<Landings>(app,own?{op:'improve'}:null,60_000)
  if(!data)return null
  const {landed,landings}=data, week=app.now-WEEK, since=Math.max(week,landed>landings.length?Math.min(...landings.map(row=>row.at)):0)
  const rows=landings.filter(row=>row.at>=since), made=rows.filter(row=>row.angle!=='undo')
  // One that somebody sent in, or that takes another back, was never asked for.
  const took=made.flatMap(row=>row.asked_at?[row.at-row.asked_at]:[]).sort((a,b)=>a-b), half=took.length/2
  const facts=[['Landed',formatNum(made.length)],['Taken back',formatNum(rows.length-made.length)],
    ['Median time to land',took.length?duration((took[Math.ceil(half)-1]+took[Math.floor(half)])/2):'Unknown']]
  return <section className="loopWeek" aria-label="The week of the loop">
    {rows.length?<><p className="caption">The improvement loop in the last {since>week?duration(app.now-since)+', as far back as its record goes':'7 days'}</p>
      <dl>{facts.map(([name,value])=><div key={name}><dt>{name}</dt><dd>{value}</dd></div>)}</dl></>
      :<p className="caption">The improvement loop landed nothing in the last 7 days.</p>}
  </section>
}

/** Who works now, as beads on the thread, and beside it who could. The thread moves only
 * along itself, and only while agents work and somebody can see it. */
export function Loop({app,agents,all,local,outside,cloudReports,reported,stale}:{app:App;agents:Row[];all:AtWork;local:Account[];outside:Outside[];cloudReports:ReportedCloud[];reported:Account[];stale:boolean}){
  const s=app.snapshot!, mask=useId(), [ref,width]=useWidth<HTMLDivElement>(340), scale=width/WIDE
  // The thread shows the tool that does the work, not the model inside it.
  const {beads,more,places}=useBeads(all,local.length+outside.length+cloudReports.length),leaving=useLeavingBeads(beads),reports=local.slice(0,places)
  const hosted=cloudReports.slice(0,Math.max(0,places-reports.length)),external=outside.slice(0,Math.max(0,places-reports.length-hosted.length))
  const hiddenCloud=cloudReports.length-hosted.length,hidden=local.length+outside.length-reports.length-external.length
  const by=useSeats([...beads.map(({key})=>key),...leaving.map(({key})=>key),...reports.map(a=>'mate:'+a.id),...external.map(a=>'outside:'+outsideKey(a)),...hosted.map(a=>'cloud-report:'+a.id),...(more||hidden?['more']:[])])
  const size=19*scale, seats=[...by].join()
  const moving=local.length>0||outside.length>0||cloudReports.length>0||all.some(b=>b.job.away)||all.length>0&&(s.queue.consumer_active||app.working)
  const gone=useRef(0)
  useLayoutEffect(()=>{
    const loop=ref.current!, still=matchMedia('(prefers-reduced-motion:reduce)')
    const moved=[...loop.querySelectorAll<HTMLElement>('.bead')].map(b=>({style:b.style,seat:Number(b.dataset.seat)/SEATS}))
    const put=()=>{for(const {style,seat} of moved){
      const [x,y]=spot((gone.current+seat)%1)
      style.translate=`calc(${(WIDE/2+x)*scale}px - 50%) calc(${(HIGH/2+y)*scale}px - 50%)`}}
    let seen=false, frame:number|undefined, last=0
    const stop=()=>{if(frame!==undefined)cancelAnimationFrame(frame);frame=undefined}
    const move=()=>{
      const now=performance.now()
      gone.current=(gone.current+(now-last)/ROUND)%1
      last=now
      put()
      frame=requestAnimationFrame(move)
    }
    // It waits for a hand or the focus, so a bead is easy to reach.
    const go=()=>{
      if(!moving||!seen||document.hidden||still.matches||loop.matches(':hover')||loop.querySelector(':focus-visible'))stop()
      else if(frame===undefined){last=performance.now();frame=requestAnimationFrame(move)}
    }
    const watch=new IntersectionObserver(([entry])=>{seen=entry.isIntersecting;go()})
    watch.observe(loop)
    const events=['pointerenter','pointerleave','focusin','focusout'] as const
    for(const name of events)loop.addEventListener(name,go)
    document.addEventListener('visibilitychange',go);still.addEventListener('change',go)
    put();go()
    return()=>{
      stop();watch.disconnect()
      for(const name of events)loop.removeEventListener(name,go)
      document.removeEventListener('visibilitychange',go);still.removeEventListener('change',go)
    }
  },[ref,scale,seats,moving])
  const place={width:size,height:size}, mark=Math.round(size*.6)
  // As many in one row as in the next, so none stands alone.
  const accounts=s.accounts??[], shown=new Set<Account>()
  const rest=agents.flatMap(row=>{
    if(all.some(b=>b.row===row))return []
    const account=accounts.find(a=>a.name===row.account)||accounts.find(a=>a.workers.includes(row.worker!))||accounts.find(a=>a.id===row.account)
    if(account&&shown.has(account))return []
    if(account)shown.add(account)
    return [{row,account}]
  }),rows=Math.ceil(rest.length*39/width)||1
  const updating=useUpdatingRings(app,shown)
  return <div className="loop">
    <div className="loopTrack" ref={ref} role="group" aria-label="Agents at work">
      <svg viewBox="190 50 198 104" aria-hidden="true"><mask id={mask} maskUnits="userSpaceOnUse" x="190" y="50" width="198" height="104">
        <path fill="#fff" stroke="none" d="M190 50h198v104H190Z"/><path stroke="#000" strokeWidth="35" d={FRONT}/></mask>
        <path className="loopBack" mask={`url(#${mask})`} d={BEHIND}/><path className="loopFront" d={FRONT}/></svg>
      {beads.map(bead=>{
        const {key}=bead
        const [{row,job},...others]=bead.jobs
        if(others.length){
          const n=others.length+1,what=[...new Set(bead.jobs.map(({row,job})=>loopName(row,job)))].join(', ')+': '+n+' jobs'
          return <button key={key} className={'bead'+(n>9?' wide':'')} data-seat={by.get(key)} style={n>9?{minWidth:size,height:size}:place} title={what} aria-label={what+'. Show them in Live'} onClick={()=>app.navigate('live')}>
            <Brand id={row.mark} size={Math.round(size*.46)}/>{n}</button>
        }
        const what=loopName(row,job)+', '+jobName(job.id)+(job.away?', hosted session':'')+(job.calling?job.calling.role==='reader'?', reviewing':'':', running checks')
        return <button key={key} className="bead" data-seat={by.get(key)} style={place} title={what+'\n'+job.id} aria-label={what+'. '+traceSays(app,job.run)}
          onClick={()=>openTrace(app,job.run,job.calling&&{worker:row.worker!,step:job.calling.step,start:job.calling.at})}><Brand id={row.mark} size={mark}/></button>})}
      {leaving.map(bead=>{
        const [{row}]=bead.jobs
        return <span key={'leaving:'+bead.key} className="bead leaving" data-seat={by.get(bead.key)} style={place} aria-hidden="true"><Brand id={row.mark} size={mark}/></span>})}
      {reports.map(a=>{const what=a.name+', working (owner-local activity report; provider session unverified)'
        return <button key={'mate:'+a.id} className="bead localActivity" data-seat={by.get('mate:'+a.id)} style={place} title={what} aria-label={what+'. Show resource pool'} onClick={()=>app.navigate('usage')}><Brand id={a.mark??'local'} size={mark}/></button>})}
      {external.map(a=>{const what=outsideWorkLabel(a)
        return <button key={'outside:'+outsideKey(a)} className="bead outsideActivity" data-seat={by.get('outside:'+outsideKey(a))} style={place} title={what} aria-label={what+'. Show resource pool'} onClick={()=>app.navigate('usage')}><Brand id={a.mark} size={mark}/></button>})}
      {hosted.map(a=><span key={'cloud-report:'+a.id} role="img" className="bead cloudActivity" data-seat={by.get('cloud-report:'+a.id)} style={place} title={cloudReportLabel(a)} aria-label={cloudReportLabel(a)}><Brand id={a.mark} size={mark}/></span>)}
      {more+hidden>0&&<button className="bead" data-seat={by.get('more')} style={place} title={[more&&more+' more jobs in Live',hidden&&hidden+' more outside or owner-local reports'].filter(Boolean).join('; ')} onClick={()=>app.navigate(hidden?'usage':'live')}>+{more+hidden}</button>}
      {/* The button beside it says the same, so this one is for the pointer alone. */}
      {!agents.length&&!local.length&&!outside.length&&!cloudReports.length&&!all.length&&<button className="bead free" data-seat="0" style={place} aria-hidden="true" tabIndex={-1} onClick={()=>app.open({type:'factory'})}><Plus size={mark}/></button>}
    </div>
    {!!local.length&&<p className="caption localActivityLegend">Dashed marks: owner-local activity reports, not observed jobs.</p>}
    {!!outside.length&&<p className="caption localActivityLegend">Dotted marks: observed outside Spool, not observed jobs.</p>}
    {!!cloudReports.length&&<p className="caption localActivityLegend">Double-ring marks: {cloudReports.length} owner-local external cloud activity {cloudReports.length===1?'report':'reports'}. Provider sessions unverified; not observed jobs.{hiddenCloud>0&&' '+hiddenCloud+' more in the activity reports below.'}</p>}
    {!!reported.length&&<div className="reportedActivity"><span className="caption">Reported evidence, not live sessions</span><ul className="standing" aria-label="Reported persistent agents">{reported.map(a=><li key={a.id}><button className="ring reportedRing" title={a.name+', recent reported evidence; live session unconfirmed'} aria-label={a.name+', recent reported evidence; live session unconfirmed. Show resource pool'} onClick={()=>app.navigate('usage')}><Brand id={a.mark??'local'} size={16}/></button></li>)}</ul></div>}
    {!!updating.size&&<p className="caption usageUpdate">Updating usage (last readings)</p>}
    <ul className="standing" aria-label="Agents beside it" style={{maxWidth:Math.ceil(rest.length/rows)*39}}>{rest.map(({row,account})=>{
      const left=row.left, limits=account?drawn(account):[], [first,second]=limits
      const remaining=account?ringPercent(first,app.now,updating):left?left.share:100, idle=account?appearanceResting(account,app.now):stale||row.mode!=='ready'&&row.mode!=='busy'
      const facts=account?accountFacts(account,limits,app.now):[loopName(row),stale?'last queue reading; current status unknown':row.state.toLowerCase(),left&&left.text+(left.share===null?'':' left')].filter(Boolean)
      if(limits.some(l=>updating.has(l)))facts.push('Updating usage')
      return <li key={row.key}><button className={'ring'+(idle?' resting':'')} title={facts.join('\n')} aria-label={facts.join(', ')} onClick={()=>app.open({type:'agent',id:row.worker!})}>
        <RingThread left={remaining} second={ringPercent(second,app.now,updating)} showSecond={!!second}/><Brand id={account?account.mark??'local':row.mark} size={16}/></button></li>})}</ul>
    <Week app={app}/>
  </div>
}
