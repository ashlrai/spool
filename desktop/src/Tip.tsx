import { useEffect, useId, useLayoutEffect, useRef, useState, type FocusEvent, type MouseEvent, type PointerEvent, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import './tip.css'

// One at a time in the whole window. The first waits until the pointer rests, the
// next one comes at once. A finger has to stay as long as for a menu.
const REST=350,NEXT=600,HOLD=450
let close:(()=>void)|null=null,closed=-NEXT

/** Puts a box beside an element, inside the window. */
export function beside(element:Element,box:HTMLElement){
  const {left,right,top}=element.getBoundingClientRect(),{offsetWidth:wide,offsetHeight:high}=box
  const x=right+10+wide<=innerWidth-8||left-10-wide<8?right+10:left-10-wide
  box.style.transform=`translate(${Math.round(x)}px,${Math.round(Math.max(8,Math.min(top-8,innerHeight-8-high)))}px)`
}

/** A tooltip beside an element, for a pointer, a finger that stays and the keyboard.
 * Spread `on` over the element and draw `tip` anywhere near it. */
export function useTip(content:()=>ReactNode,off=false){
  const id=useId(),box=useRef<HTMLDivElement>(null),timer=useRef(0),held=useRef(false)
  const [at,setAt]=useState<Element|null>(null)
  const hide=useRef(()=>{
    clearTimeout(timer.current)
    if(close===hide)close=null,closed=performance.now()
    setAt(null)
  }).current
  function show(element:Element,wait:number){
    clearTimeout(timer.current)
    const open=()=>{close?.();close=hide;setAt(element)}
    if(wait)timer.current=window.setTimeout(open,wait);else open()
  }
  useEffect(()=>hide,[hide])
  useEffect(()=>{if(off)hide()},[off,hide])
  // Its text can grow and what it stands beside can move, so it is put in place each time.
  const place=()=>{if(at&&box.current)beside(at,box.current)}
  useLayoutEffect(place)
  useEffect(()=>{
    if(!at)return
    const escape=(e:KeyboardEvent)=>{if(e.key==='Escape'){e.stopPropagation();hide()}}
    const all:[string,EventListener][]=[['keydown',escape as EventListener],['pointerdown',hide],['blur',hide],['resize',place],['scroll',place]]
    all.forEach(([name,run])=>window.addEventListener(name,run,true));return()=>all.forEach(([name,run])=>window.removeEventListener(name,run,true))
  },[at])
  return {
    on:off?{}:{
      'aria-describedby':at?id:undefined,
      onPointerEnter:(e:PointerEvent)=>{if(e.pointerType!=='touch')show(e.currentTarget,close||performance.now()-closed<NEXT?0:REST)},
      onPointerLeave:(e:PointerEvent)=>{if(e.pointerType!=='touch')hide();else if(!held.current)clearTimeout(timer.current)},
      onPointerDown:(e:PointerEvent)=>{
        held.current=false
        clearTimeout(timer.current)
        if(e.pointerType==='touch'){const element=e.currentTarget;timer.current=window.setTimeout(()=>{held.current=true;show(element,0)},HOLD)}
      },
      onPointerCancel:()=>clearTimeout(timer.current),
      // The press that opened it is not a click on what is below.
      onClickCapture:(e:MouseEvent)=>{if(held.current){e.preventDefault();e.stopPropagation();held.current=false}},
      onFocus:(e:FocusEvent)=>{if(e.currentTarget.matches(':focus-visible'))show(e.currentTarget,0)},
      onBlur:hide,
    },
    // A dialog lies above the page, and so does what explains something in it.
    tip:at&&createPortal(<div className="tip" role="tooltip" id={id} ref={box}>{content()}</div>,at.closest('dialog')??document.body),
  }
}
