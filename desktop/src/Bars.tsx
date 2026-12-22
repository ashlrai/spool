import { useState, type KeyboardEvent, type PointerEvent } from 'react'
import { formatNum } from './model'
import './bars.css'

/** `rest` goes on top of `value`, such as the jobs that did not pass. */
export type Bar={at:string;tick:string;value:number;rest?:number;says:string[]}

/** Bars over time. The line above them reads the newest one, or the one under the pointer or the arrow keys. */
export function Bars({name,bars,good=false,format=formatNum}:{name:string;bars:Bar[];good?:boolean;format?:(n:number)=>string}){
  const [picked,setPicked]=useState<number|null>(null)
  const last=bars.length-1, index=Math.min(last,picked??last), bar=bars[index]
  // The line in the middle gets a round number, and a whole one where all are whole.
  const middle=(Math.max(...bars.map(b=>b.value+(b.rest??0)))||1)/2, size=10**Math.floor(Math.log10(middle)), whole=bars.every(b=>Number.isInteger(b.value))
  const half=[1,1.5,2,2.5,3,4,5,6,8,10].map(n=>n*size).find(n=>n>=middle&&(!whole||Number.isInteger(n)))!, top=half*2
  const ticks=last<7?bars.map((_,i)=>i):[0,.25,.5,.75,1].map(part=>Math.round(part*last))
  const pick=(at:number)=>setPicked(Math.min(last,Math.max(0,at)))
  function key(e:KeyboardEvent){
    const moves:Record<string,number>={ArrowLeft:index-1,ArrowDown:index-1,ArrowRight:index+1,ArrowUp:index+1,
      PageDown:index-7,PageUp:index+7,Home:0,End:last}
    if(!Object.hasOwn(moves,e.key))return
    e.preventDefault()
    pick(moves[e.key])
  }
  function point(e:PointerEvent<HTMLDivElement>){
    const {left,width}=e.currentTarget.getBoundingClientRect()
    pick(Math.floor((e.clientX-left)/width*bars.length))
  }
  return <div className={'bars'+(good?' passing':'')}>
    <p className="barsSay" aria-hidden><b>{bar.at}</b>{bar.says.map((text,i)=><span key={i}>{bar.rest!=null&&<i/>}{text}</span>)}</p>
    <div className="barsPlot">
      <div className="barsAxis" aria-hidden>{[top,half,0].map(n=><span key={n}>{format(n)}</span>)}</div>
      <div className="barsDraw" role="slider" tabIndex={0} aria-label={name} aria-valuemin={1} aria-valuemax={bars.length} aria-valuenow={index+1}
        aria-valuetext={[bar.at,...bar.says].join(', ')} onKeyDown={key} onPointerDown={point} onPointerMove={point}
        onPointerLeave={e=>e.pointerType==='mouse'&&setPicked(null)}>
        {bars.map((b,i)=><span key={i} className={picked===i?'on':undefined}>
          {!!b.rest&&<i className="rest" style={{height:b.rest/top*100+'%'}}/>}{!!b.value&&<i style={{height:b.value/top*100+'%'}}/>}</span>)}
      </div>
      <div className="barsTicks" aria-hidden>{ticks.map(i=><span key={i} style={{left:(i+.5)*100/bars.length+'%'}}>{bars[i].tick}</span>)}</div>
    </div>
  </div>
}
