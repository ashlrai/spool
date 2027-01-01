import { useState } from 'react'
import { flushSync } from 'react-dom'

/** Which way an arrow key goes, 16 px at a time. With a modifier it belongs to the system or the browser. */
export function arrow(e:React.KeyboardEvent):[x:number,y:number]{
  if(e.altKey||e.ctrlKey||e.metaKey)return [0,0]
  return [e.key==='ArrowLeft'?-16:e.key==='ArrowRight'?16:0,e.key==='ArrowUp'?-16:e.key==='ArrowDown'?16:0]
}
/** Gives the arrow keys to the grip that is pressed. The press itself does not: it is cancelled so that no text
    gets marked, and WebKit never focuses a button. After a drag, who was writing goes on writing. */
export function hear(e:React.PointerEvent<HTMLElement>){
  if(!e.isPrimary||e.button!==0)return
  const grip=e.currentTarget,{clientX:x,clientY:y}=e
  let far=false
  const move=(m:PointerEvent)=>{far||=Math.hypot(m.clientX-x,m.clientY-y)>=4}
  const end=()=>{
    grip.removeEventListener('pointermove',move);grip.removeEventListener('lostpointercapture',end)
    if(!far||!document.activeElement?.matches('input,textarea'))grip.focus({preventScroll:true})
  }
  grip.addEventListener('pointermove',move);grip.addEventListener('lostpointercapture',end)
}

/** The edge that makes a panel wider or narrower. Dragging moves a CSS variable, so no view renders until
    the release. A panel that can fold does so once it is dragged well below its least width. */
export function Resize({name,of,variable,range,most,usual,width,grows,save,folded,fold}:{name:string;of:string;variable:string;range:readonly[number,number];
  /** The largest part of the window it may take. */
  most:number;usual:number;width:number|null;
  /** The way the pointer goes to make it wider. */
  grows:1|-1;save:(width:number|null)=>void;folded?:boolean;fold?:(folded:boolean)=>void}){
  const [moving,setMoving]=useState(false)
  const clamp=(n:number)=>Math.round(Math.min(range[1],innerWidth*most,Math.max(range[0],n)))
  const now=()=>document.querySelector(of)!.getBoundingClientRect().width
  function drag(e:React.PointerEvent<HTMLDivElement>){
    if(e.button!==0)return
    e.preventDefault()
    const handle=e.currentTarget,start=e.clientX,from=now(),shell=handle.closest<HTMLElement>('.shell')!
    let next=from,away=!!folded
    handle.setPointerCapture(e.pointerId);setMoving(true);document.body.classList.add('resizing')
    const slide=(m:PointerEvent)=>{
      const wants=from+(m.clientX-start)*grows
      next=clamp(wants);shell.style.setProperty(variable,next+'px')
      if(fold&&away!==wants<range[0]*.75)fold(away=!away)
    }
    const stop=()=>{
      handle.removeEventListener('pointermove',slide);handle.removeEventListener('lostpointercapture',stop)
      document.body.classList.remove('resizing')
      // Folded, it keeps the width it had for the next time it opens.
      if(away){if(width)shell.style.setProperty(variable,width+'px');else shell.style.removeProperty(variable)}
      // Saved before anything else can happen, such as closing the window.
      flushSync(()=>{setMoving(false);if(!away)save(next)})
    }
    handle.addEventListener('pointermove',slide);handle.addEventListener('lostpointercapture',stop)
  }
  return <div className={'resize'+(moving?' moving':'')} role="separator" aria-orientation="vertical" aria-label={name} tabIndex={0}
    aria-valuemin={fold?0:range[0]} aria-valuemax={range[1]} aria-valuenow={folded?0:width??usual} title={'Drag to resize. Double-click to reset.\nClick, then use the left and right arrow keys.'}
    onPointerDown={e=>{drag(e);hear(e)}} onDoubleClick={()=>{fold?.(false);save(null)}} onKeyDown={e=>{
      const step=arrow(e)[0]*grows
      if(!step)return
      e.preventDefault()
      if(folded||fold&&step<0&&now()<=range[0])fold!(step<0)
      else save(clamp(now()+step))
    }}/>
}
