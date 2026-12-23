import { useEffect, useRef, useState } from 'react'
import { ChevronsUpDown, Zap, HardDrive } from 'lucide-react'
import type { App } from './useSpool'
import { Dot } from './ui'

// One place to see and switch what this factory may spend. It saves the same
// access record as Settings and never grants trust on its own.
export function Mode({app}:{app:App}){
  const [open,setOpen]=useState(false)
  const root=useRef<HTMLDivElement>(null)
  const access=app.session!.access
  // What goes on until it is stopped keeps the mode that it started in.
  const kept=!!app.snapshot?.queue.kept, busy=app.pendingOp||app.working||app.sending||app.refreshing||kept
  useEffect(()=>{
    if(!open)return
    const outside=(e:PointerEvent)=>{if(!root.current?.contains(e.target as Node))setOpen(false)}
    window.addEventListener('pointerdown',outside);return()=>window.removeEventListener('pointerdown',outside)
  },[open])
  async function choose(allIn:boolean){
    setOpen(false)
    if(allIn===access.allIn)return
    await app.settings(allIn?{...access,allIn}:{...access,allIn,redeemFree:false,rolling:[]})
  }
  const label=app.readError?'Disconnected':access.allIn?'All-in':'Local only'
  return <div className="connection" ref={root} onKeyDown={e=>{if(e.key==='Escape'&&open){e.stopPropagation();setOpen(false)}}}>
    {open&&<div className="modeMenu" role="group" aria-label="Spending mode">
      {access.trusted?<>
        <button aria-pressed={!access.allIn} disabled={busy} onClick={()=>choose(false)}><HardDrive size={17}/><span><b>Local only</b>
          <small>Use only the models on this computer. Your subscriptions and credits stay as they are.</small></span></button>
        <button aria-pressed={access.allIn} disabled={busy} onClick={()=>choose(true)}><Zap size={17}/><span><b>All-in</b>
          <small>Also use your subscriptions, credits and other computers. Each job keeps its limits.</small></span></button>
        {(app.working||kept)&&<p>Stop the queue before switching.</p>}
      </>:<p>Review this pool before it can use any account.</p>}
      <button className="link" onClick={()=>{setOpen(false);app.open({type:'access'})}}>{access.trusted?'More settings':'Review access'}</button>
    </div>}
    {/* Safari leaves a clicked button without focus. Escape has to reach this menu. */}
    <button className="modeButton" aria-expanded={open} aria-label={'Spending mode: '+label} title={'Spending mode: '+label} onClick={e=>{e.currentTarget.focus();setOpen(!open)}}>
      <Dot tone={app.readError?'bad':access.allIn?'blue':'teal'}/><span>{label}</span><ChevronsUpDown size={13}/></button>
  </div>
}
