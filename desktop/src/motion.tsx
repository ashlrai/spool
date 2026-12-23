import { useEffect, useState } from 'react'
import './motion.css'

const css=(name:string)=>getComputedStyle(document.documentElement).getPropertyValue(name).trim()
/** Nobody who asked for less motion gets any. */
export const still=()=>matchMedia('(prefers-reduced-motion:reduce)').matches
/** One of the times in style.css, for what a stylesheet cannot do alone. */
export const timing=(name:'--fast'|'--move'|'--slow',ease='--ease')=>({duration:parseFloat(css(name))*1000,easing:css(ease)})

// The plate of a choice, and the thread of a tab, go from the one that was chosen to
// the one that is. Whoever writes such a row does not have to think of it.
const isOn=(e:Element)=>e.matches('[aria-pressed=true],[aria-current=page]')
new MutationObserver(all=>{
  const to=all.map(m=>m.target as Element).find(e=>isOn(e)&&e.parentElement?.matches('.segmented,.tabs'))
  const from=to&&all.map(m=>m.target as Element).find(e=>e!==to&&e.parentElement===to.parentElement&&!isOn(e))
  if(!from||still())return
  const a=from.getBoundingClientRect(),b=to.getBoundingClientRect()
  to.animate([{transform:`translateX(${a.left-b.left}px) scaleX(${a.width/b.width})`},{transform:'none'}],{...timing('--move'),pseudoElement:'::before'})
}).observe(document.documentElement,{subtree:true,attributes:true,attributeFilter:['aria-pressed','aria-current']})

/** Keeps what closes for the moment it needs to leave. The second value says that it is leaving. */
export function useLeaving<T>(value:T|null):[T|null,boolean]{
  const [kept,keep]=useState(value)
  if(value&&kept!==value)keep(value)
  useEffect(()=>{
    if(value||!kept)return
    const timer=setTimeout(()=>keep(null),still()?0:timing('--fast').duration)
    return()=>clearTimeout(timer)
  },[value,kept])
  return [value??(still()?null:kept),!value]
}

/** A number that shows when it changes, and which way. */
export function Count({n}:{n:number}){
  const [at,set]=useState({n,way:''})
  if(at.n!==n)set({n,way:n>at.n?' up':' down'})
  return <span key={n} className={'count'+at.way}>{n}</span>
}
