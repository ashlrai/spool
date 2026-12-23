import { useId, useLayoutEffect, useRef } from 'react'
import { Plus } from 'lucide-react'
import type { AtWork, Row } from './inventory'
import { jobName } from './model'
import { openTrace, traceSays } from './Trace'
import { RingThread, useWidth, WorkerMark } from './ui'
import type { App } from './useSpool'
import './loop.css'

// The two o's of the name, as brand/draw.py has them: reels of radius 39 whose
// centers are 94 apart, and one thread 26 wide around both.
const R=39, HALF=47, WIDE=198, HIGH=104, {PI,acos,cos,sin,sqrt}=Math
const FRONT='M242 63A39 39 0 1 0 274.36 123.77L303.64 80.23A39 39 0 1 1 336 141', BEHIND='M242 63A39 39 0 0 1 274.36 80.23L303.64 123.77A39 39 0 0 0 336 141'
const LEAN=acos(R/HALF), TURN=R*(1.5*PI-LEAN), ACROSS=2*sqrt(HALF*HALF-R*R), LONG=TURN+ACROSS+R*(PI/2-LEAN)
/** Four steps a second, each less than a pixel, and round in four and a half minutes. Every step costs
 * the same, and a timer costs less than an animation, for which the browser looks sixty times a second. */
const STEP=1/1080, EVERY=250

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
function useBeads(all:AtWork){
  const many=useRef(false), beads=new Map<string,AtWork>()
  many.current=all.length>(many.current?SEATS-4:SEATS)
  for(const work of all){const key=many.current?work.row.mark:work.key;beads.set(key,[...beads.get(key)??[],work])}
  const shown=[...beads].slice(0,beads.size>SEATS?SEATS-1:SEATS)
  return {beads:shown,more:all.length-shown.reduce((n,[,work])=>n+work.length,0)}
}

/** Who works now, as beads on the thread, and beside it who could. The thread moves only
 * along itself, and only while agents work and somebody can see it. */
export function Loop({app,agents,all}:{app:App;agents:Row[];all:AtWork}){
  const s=app.snapshot!, mask=useId(), [ref,width]=useWidth<HTMLDivElement>(340), scale=width/WIDE
  const {beads,more}=useBeads(all), by=useSeats([...beads.map(([key])=>key),...more?['more']:[]])
  const size=19*scale, seats=[...by].join()
  const moving=all.some(b=>b.job.away)||all.length>0&&(s.queue.consumer_active||app.working)
  const gone=useRef(0)
  useLayoutEffect(()=>{
    const loop=ref.current!, still=matchMedia('(prefers-reduced-motion:reduce)'), moved=[...loop.querySelectorAll<HTMLElement>('.bead')]
    const put=()=>{for(const bead of moved){
      const [x,y]=spot((gone.current+Number(bead.dataset.seat)/SEATS)%1)
      bead.style.transform=`translate(-50%,-50%) translate(${(WIDE/2+x)*scale}px,${(HIGH/2+y)*scale}px)`}}
    let seen=true, timer:ReturnType<typeof setInterval>|undefined
    // It waits for a hand or the focus, so a bead is easy to reach.
    const go=()=>{
      clearInterval(timer)
      if(moving&&seen&&!document.hidden&&!still.matches&&!loop.matches(':hover')&&!loop.querySelector(':focus-visible'))
        timer=setInterval(()=>{gone.current=(gone.current+STEP)%1;put()},EVERY)
    }
    const watch=new IntersectionObserver(([entry])=>{seen=entry.isIntersecting;go()})
    watch.observe(loop)
    const events=['pointerenter','pointerleave','focusin','focusout'] as const
    for(const name of events)loop.addEventListener(name,go)
    document.addEventListener('visibilitychange',go);still.addEventListener('change',go)
    put();go()
    return()=>{
      clearInterval(timer);watch.disconnect()
      for(const name of events)loop.removeEventListener(name,go)
      document.removeEventListener('visibilitychange',go);still.removeEventListener('change',go)
    }
  },[ref,scale,seats,moving])
  const place={width:size,height:size}, mark=Math.round(size*.6)
  // As many in one row as in the next, so none stands alone.
  const rest=agents.filter(row=>!all.some(b=>b.row===row)), rows=Math.ceil(rest.length*39/width)||1
  return <div className="loop">
    <div className="loopTrack" ref={ref} role="group" aria-label="Agents at work">
      <svg viewBox="190 50 198 104" aria-hidden="true"><mask id={mask} maskUnits="userSpaceOnUse" x="190" y="50" width="198" height="104">
        <path fill="#fff" stroke="none" d="M190 50h198v104H190Z"/><path stroke="#000" strokeWidth="35" d={FRONT}/></mask>
        <path className="loopBack" mask={`url(#${mask})`} d={BEHIND}/><path className="loopFront" d={FRONT}/></svg>
      {beads.map(([key,[{row,job},...others]])=>{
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
      {!agents.length&&<button className="bead free" data-seat="0" style={place} aria-hidden="true" tabIndex={-1} onClick={()=>app.open({type:'factory'})}><Plus size={mark}/></button>}
    </div>
    <ul className="standing" aria-label="Agents beside it" style={{maxWidth:Math.ceil(rest.length/rows)*39}}>{rest.map(row=>{
      const left=row.left, share=left?left.share:100, what=row.name+', '+row.state.toLowerCase()+(left?', '+left.text+(left.share===null?'':' left'):'')
      return <li key={row.key}><button className={'ring'+(row.mode==='ready'||row.mode==='busy'?'':' resting')} title={what} aria-label={what} onClick={()=>app.open({type:'agent',id:row.worker!})}>
        <RingThread left={share}/><WorkerMark id={row.worker!} of="model" size={16}/></button></li>})}</ul>
  </div>
}
