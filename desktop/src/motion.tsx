import { Children, Component, createElement, createRef, useEffect, useState, type HTMLAttributes, type ReactElement, type ReactNode } from 'react'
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

/** A number that shows when it changes, and which way. What it reads as may differ from it, such as 1.2K. */
export function Count({n,children}:{n:number;children?:ReactNode}){
  const [at,set]=useState({n,way:''})
  if(at.n!==n)set({n,way:n>at.n?' up':' down'})
  return <span key={n} className={'count'+at.way}>{children??n}</span>
}

type Listed=HTMLAttributes<HTMLElement>&{as:'ul'|'tbody'}
const order=({children}:Listed)=>Children.toArray(children).map(row=>(row as ReactElement).key).join()
/** A list whose rows slide to their new place, and a new one arrives. React keeps the element of
 * each row, so the elements say who went where. A class, as only one sees the list just before it changes. */
export class Slide extends Component<Listed>{
  list=createRef<HTMLElement>()
  places=()=>new Map([...this.list.current!.children].map(row=>[row,row.getBoundingClientRect()]))
  getSnapshotBeforeUpdate(last:Listed){return order(last)===order(this.props)||still()?null:this.places()}
  componentDidUpdate(_:Listed,__:unknown,was:Map<Element,DOMRect>|null){
    if(was)for(const [row,to] of this.places()){
      const from=was.get(row)
      if(to.bottom<0||to.top>innerHeight||from?.x===to.x&&from.y===to.y)continue
      row.animate([from?{translate:`${from.x-to.x}px ${from.y-to.y}px`}:{opacity:0,translate:'0 8px'},{opacity:1,translate:'none'}],timing('--move'))
    }
  }
  render(){const {as,...rest}=this.props;return createElement(as,{...rest,ref:this.list})}
}
