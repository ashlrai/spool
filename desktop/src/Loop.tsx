import { useId, useLayoutEffect, useRef } from 'react'
import { Plus } from 'lucide-react'
import { drawn, reading, resting, share, stateOf } from './accounts'
import { Brand } from './brands'
import type { AtWork, Row } from './inventory'
import { jobName, pretty, until } from './model'
import { openTrace, traceSays } from './Trace'
import type { Account } from './types'
import { RingThread, useWidth, WorkerMark } from './ui'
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
function useBeads(all:AtWork,mates:Account[]){
  const many=useRef(false), jobs=new Map<string,AtWork>()
  many.current=all.length+mates.length>(many.current?SEATS-4:SEATS)
  for(const work of all){const key=many.current?work.row.mark:work.key;jobs.set(key,[...jobs.get(key)??[],work])}
  const beads=[...mates.map(account=>({key:'account:'+account.id,account})),...[...jobs].map(([key,jobs])=>({key,jobs}))]
  const shown=beads.slice(0,beads.length>SEATS?SEATS-1:SEATS)
  return {beads:shown,more:all.length+mates.length-shown.reduce((n,bead)=>n+('jobs' in bead?bead.jobs.length:1),0)}
}

function accountFacts(account:Account,limits:ReturnType<typeof drawn>,now:number){
  const state=stateOf(account,now)||pretty(account.state).toLowerCase()
  return [account.name,state,...limits.flatMap(l=>{
    const left=share(l,false)
    const amount=left?(l.estimated?'about ':'')+left+' left':reading(l,now,false).word
    const end=l.resets_at??l.ends_at,when=end&&end>now?(l.resets_at?'resets in ':'ends in ')+until(end,now):''
    const text=[amount===state?'':amount,when].filter(Boolean).join(', ')
    return text?[account.kind==='Subscription'?l.name+': '+text:text]:[]
  })]
}

/** Who works now, as beads on the thread, and beside it who could. The thread moves only
 * along itself, and only while agents work and somebody can see it. */
export function Loop({app,agents,all,mates}:{app:App;agents:Row[];all:AtWork;mates:Account[]}){
  const s=app.snapshot!, mask=useId(), [ref,width]=useWidth<HTMLDivElement>(340), scale=width/WIDE
  const {beads,more}=useBeads(all,mates), by=useSeats([...beads.map(({key})=>key),...more?['more']:[]])
  const size=19*scale, seats=[...by].join()
  const moving=mates.length>0||all.some(b=>b.job.away)||all.length>0&&(s.queue.consumer_active||app.working)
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
    if(account&&(mates.includes(account)||shown.has(account)))return []
    if(account)shown.add(account)
    return [{row,account}]
  }),rows=Math.ceil(rest.length*39/width)||1
  return <div className="loop">
    <div className="loopTrack" ref={ref} role="group" aria-label="Agents at work">
      <svg viewBox="190 50 198 104" aria-hidden="true"><mask id={mask} maskUnits="userSpaceOnUse" x="190" y="50" width="198" height="104">
        <path fill="#fff" stroke="none" d="M190 50h198v104H190Z"/><path stroke="#000" strokeWidth="35" d={FRONT}/></mask>
        <path className="loopBack" mask={`url(#${mask})`} d={BEHIND}/><path className="loopFront" d={FRONT}/></svg>
      {beads.map(bead=>{
        const {key}=bead
        if('account' in bead){
          const a=bead.account, mate=a.teammate!, what=mate.seen||'Working'
          return <button key={key} className="bead" data-seat={by.get(key)} style={place} title={a.name+'\n'+what} aria-label={a.name+', '+what}
            onClick={()=>mate.url?app.copy(mate.url):app.navigate('agents',a.name)}><Brand id={a.mark??mate.kind} size={mark}/></button>
        }
        const [{row,job},...others]=bead.jobs
        if(others.length){
          const n=others.length+1,what=[...new Set([row,...others.map(o=>o.row)])].map(r=>r.name).join(', ')+': '+n+' jobs'
          return <button key={key} className={'bead'+(n>9?' wide':'')} data-seat={by.get(key)} style={n>9?{minWidth:size,height:size}:place} title={what} aria-label={what+'. Show them in Live'} onClick={()=>app.navigate('live')}>
            <WorkerMark id={row.worker!} of="model" size={Math.round(size*.46)}/>{n}</button>
        }
        const what=row.name+', '+jobName(job.id)+(job.calling?job.calling.role==='reader'?', reviewing':'':', running checks')
        return <button key={key} className="bead" data-seat={by.get(key)} style={place} title={what+'\n'+job.id} aria-label={what+'. '+traceSays(app,job.run)}
          onClick={()=>openTrace(app,job.run,job.calling&&{worker:row.worker!,step:job.calling.step,start:job.calling.at})}><WorkerMark id={row.worker!} of="model" size={mark}/></button>})}
      {more>0&&<button className="bead" data-seat={by.get('more')} style={place} title={more+' more in Live'} onClick={()=>app.navigate('live')}>+{more}</button>}
      {/* The button beside it says the same, so this one is for the pointer alone. */}
      {!agents.length&&!mates.length&&<button className="bead free" data-seat="0" style={place} aria-hidden="true" tabIndex={-1} onClick={()=>app.open({type:'factory'})}><Plus size={mark}/></button>}
    </div>
    <ul className="standing" aria-label="Agents beside it" style={{maxWidth:Math.ceil(rest.length/rows)*39}}>{rest.map(({row,account})=>{
      const left=row.left, limits=account?drawn(account):[], [first,second]=limits
      const remaining=account?first?.percent_left:left?left.share:100, idle=account?resting(account):row.mode!=='ready'&&row.mode!=='busy'
      const facts=account?accountFacts(account,limits,app.now):[row.name,row.state.toLowerCase(),left&&left.text+(left.share===null?'':' left')].filter(Boolean)
      return <li key={row.key}><button className={'ring'+(idle?' resting':'')} title={facts.join('\n')} aria-label={facts.join(', ')} onClick={()=>app.open({type:'agent',id:row.worker!})}>
        <RingThread left={remaining} second={second?.percent_left}/>{account?<Brand id={account.mark??'local'} size={16}/>:<WorkerMark id={row.worker!} of="model" size={16}/>}</button></li>})}</ul>
  </div>
}
