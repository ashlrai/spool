import { useEffect, useRef, useState } from 'react'
import { ChevronsUpDown, Gauge, HardDrive, TimerReset, Zap } from 'lucide-react'
import { amount, Percent } from './Share'
import type { App } from './useSpool'
import { Dot } from './ui'

// One place to see and switch what this factory may spend, from nothing to everything. Whether
// it may use accounts is the same access record as in Settings, and this never grants trust on
// its own. How much of them is with the engine, so a queue at work keeps to it from its next call.
export function Mode({app}:{app:App}){
  const [open,setOpen]=useState(false)
  const root=useRef<HTMLDivElement>(null)
  const access=app.session!.access,use=app.snapshot?.may_use
  // What goes on until it is stopped keeps the mode that it started in.
  const kept=!!app.snapshot?.queue.kept, busy=app.pendingOp||app.working||app.sending||app.refreshing||kept
  useEffect(()=>{
    if(!open)return
    const outside=(e:PointerEvent)=>{
      if(root.current?.contains(e.target as Node))return
      // The field for the share saves when somebody leaves it, and a field that is gone cannot be left.
      if(root.current?.contains(document.activeElement))(document.activeElement as HTMLElement).blur()
      setOpen(false)
    }
    window.addEventListener('pointerdown',outside);return()=>window.removeEventListener('pointerdown',outside)
  },[open])
  async function choose(how:'local'|'leftover'|'share'|'all'){
    // A share has a number to set.
    if(how!=='share')setOpen(false)
    const allIn=how!=='local'
    // Without the share, all-in would be for everything.
    if(allIn&&use&&how!==use.how&&!await app.mayUse([],how==='share'?'80':how))return
    if(allIn!==access.allIn)await app.settings(allIn?{...access,allIn}:{...access,allIn,redeemFree:false})
  }
  const mode=access.allIn?use?.how??'all':'local',barred=(how:string)=>(how!=='local')!==access.allIn&&busy
  const label=app.readError?'Disconnected':mode==='local'?'Local only':mode==='all'?'All-in':amount(use)
  return <div className="connection" ref={root} onKeyDown={e=>{if(e.key==='Escape'&&open){e.stopPropagation();setOpen(false)}}}>
    {open&&<div className="modeMenu" role="group" aria-label="Spending mode">
      {access.trusted?<>
        <button aria-pressed={mode==='local'} disabled={barred('local')} onClick={()=>choose('local')}><HardDrive size={17}/><span><b>Local only</b>
          <small>Use only the models on this computer. Your subscriptions and credits stay as they are.</small></span></button>
        {use&&<><button aria-pressed={mode==='leftover'} disabled={barred('leftover')} onClick={()=>choose('leftover')}><TimerReset size={17}/><span><b>Only leftovers</b>
          <small>Also use what your plans would lose at their next reset. It stops at the reset, or when you need it yourself.</small></span></button>
        <button aria-pressed={mode==='share'} disabled={barred('share')} onClick={()=>choose('share')}><Gauge size={17}/><span><b>Up to a share</b>
          <small>Use your plans until a part of them is left. That part stays yours.</small></span></button>
        {mode==='share'&&<Percent key={use.percent} value={use.percent!} label="Percent of every plan" onChange={percent=>app.mayUse([],''+percent)}/>}</>}
        <button aria-pressed={mode==='all'} disabled={barred('all')} onClick={()=>choose('all')}><Zap size={17}/><span><b>All-in</b>
          <small>Use all of your subscriptions, credits and other computers. Each job keeps its limits.</small></span></button>
        {(app.working||kept)&&<p>Stop the queue before switching to or from local only.</p>}
      </>:<p>Review this pool before it can use any account.</p>}
      <button className="link" onClick={()=>{setOpen(false);app.open({type:'access'})}}>{access.trusted?'More settings':'Review access'}</button>
      {use&&access.allIn&&Object.values(app.snapshot!.accounts??[]).some(a=>a.may_use?.own)&&<p>Some accounts have a choice of their own. The page Usage shows them.</p>}
    </div>}
    {/* Safari leaves a clicked button without focus. Escape has to reach this menu. */}
    <button className="modeButton" aria-expanded={open} aria-label={'Spending mode: '+label} title={'Spending mode: '+label} onClick={e=>{e.currentTarget.focus();setOpen(!open)}}>
      <Dot tone={app.readError?'bad':access.allIn?'blue':'teal'}/><span>{label}</span><ChevronsUpDown size={13}/></button>
  </div>
}
