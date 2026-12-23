import { useState, type KeyboardEvent, type MouseEvent, type PointerEvent, type ReactNode } from 'react'
import { flushSync } from 'react-dom'
import { Move, PanelBottom, PanelLeft, PanelRight, PictureInPicture2 } from 'lucide-react'
import { leaderRange, lowRange, sides, tallRange, type Layout, type LayoutState, type Side } from './layout'

const icons={left:PanelLeft,right:PanelRight,bottom:PanelBottom,float:PictureInPicture2}
/** Where the leader stands, to choose with the mouse or with keys. */
export function Sides({state,done}:{state:LayoutState;done?:()=>void}){
  return <div className="segmented" role="group" aria-label="Leader position">{(Object.keys(sides) as Side[]).map(id=>{const Icon=icons[id]
    return <button key={id} aria-pressed={state.layout.side===id} aria-label={sides[id]} title={sides[id]} onClick={()=>{state.change({side:id});done?.()}}><Icon size={14}/><span>{sides[id]}</span></button>})}</div>
}

const within=(n:number,[least,most]:readonly number[],room:number)=>Math.round(Math.max(least,Math.min(n,most,room)))
const box=()=>document.querySelector<HTMLElement>('.leader')!
const shell=()=>box().closest<HTMLElement>('.shell')!
/** Follows the pointer in variables of the style, so no view renders until release. */
function follow(e:PointerEvent<HTMLElement>,slide:(m:globalThis.PointerEvent)=>void,stop:()=>void){
  const on=e.currentTarget
  on.setPointerCapture(e.pointerId)
  document.body.classList.add('resizing')
  const end=()=>{on.removeEventListener('pointermove',slide);on.removeEventListener('lostpointercapture',end);document.body.classList.remove('resizing');stop()}
  on.addEventListener('pointermove',slide);on.addEventListener('lostpointercapture',end)
}

/** The edge or corner that makes it larger. */
export function Resize({state}:{state:LayoutState}){
  const [moving,setMoving]=useState(false)
  const {side,leader,low}=state.layout
  const larger=(from:DOMRect,x:number,y:number):Partial<Layout>=>({
    ...side!=='bottom'&&{leader:within(from.width+(side==='right'?-x:x),leaderRange,innerWidth*(side==='float'?.9:.44))},
    ...side==='bottom'&&{low:within(from.height-y,lowRange,innerHeight*.6)},...side==='float'&&{tall:within(from.height+y,tallRange,innerHeight*.9)}})
  function drag(e:PointerEvent<HTMLElement>){
    if(e.button!==0)return
    e.preventDefault()
    const from=box().getBoundingClientRect(),to=shell(),{clientX:x,clientY:y}=e
    let now:Partial<Layout>={}
    setMoving(true)
    follow(e,m=>{now=larger(from,m.clientX-x,m.clientY-y);for(const [name,n] of Object.entries(now))to.style.setProperty('--'+name,n+'px')},
      // Saved before anything else can happen, such as closing the window.
      ()=>flushSync(()=>{setMoving(false);state.change(now)}))
  }
  const flat=side==='bottom',[least,most]=flat?lowRange:leaderRange
  return <div className={'leaderSize'+(moving?' moving':'')} role="separator" aria-orientation={flat?'horizontal':'vertical'} aria-label="Resize leader" tabIndex={0}
    aria-valuemin={least} aria-valuemax={most} aria-valuenow={(flat?low:leader)??(flat?320:324)} title="Drag to resize. Double-click to reset."
    onPointerDown={drag} onDoubleClick={()=>state.change({leader:null,tall:null,low:null})} onKeyDown={e=>{
      const x=e.key==='ArrowLeft'?-16:e.key==='ArrowRight'?16:0,y=e.key==='ArrowUp'?-16:e.key==='ArrowDown'?16:0
      if(flat?y:x||side==='float'&&y){e.preventDefault();state.change(larger(box().getBoundingClientRect(),x,y))}
    }}/>
}

/** Which edge the pointer is at. Anywhere else the leader floats. */
const edge=(x:number,y:number):Side=>x<64?'left':x>innerWidth-64?'right':y>innerHeight-64?'bottom':'float'
/** The head of the leader. Whoever drags it takes the leader along, to an edge or over the page. */
export function Head({state,children}:{state:LayoutState;children:ReactNode}){
  const [choosing,setChoosing]=useState(false)
  function drag(e:PointerEvent<HTMLElement>){
    if(e.button!==0||(e.target as Element).closest('button'))return
    const {clientX:x,clientY:y}=e,from=box().getBoundingClientRect(),to=shell(),before=state.layout
    let near=x-from.left,at:Side|undefined,spot:[number,number]=[from.left,from.top]
    const show=([x,y]:[number,number])=>{to.style.setProperty('--x',x+'px');to.style.setProperty('--y',y+'px')}
    follow(e,m=>{
      if(!at){
        if(Math.hypot(m.clientX-x,m.clientY-y)<6)return
        flushSync(()=>state.change({side:'float',spot}))
        near=Math.min(near,box().offsetWidth-32)
      }
      at=edge(m.clientX,m.clientY);spot=[Math.round(m.clientX-near),Math.round(m.clientY-(y-from.top))]
      show(spot);to.dataset.drop=at
    },()=>{
      delete to.dataset.drop
      if(!at)return
      // At an edge it keeps the last place where it floated.
      if(at!=='float')show(before.spot??[0,0])
      flushSync(()=>state.change(at==='float'?{spot}:{side:at,spot:before.spot}))
    })
  }
  // Or the browser marks the text that the pointer passes.
  const still=(e:MouseEvent)=>{if(!(e.target as Element).closest('button'))e.preventDefault()}
  const keys=(e:KeyboardEvent)=>{if(e.key==='Escape'&&choosing){e.stopPropagation();setChoosing(false)}}
  return <div onKeyDown={keys}><div className="leaderTitle" onPointerDown={drag} onMouseDown={still}><h2>Leader</h2><span className="push"/>
      <button className="iconButton" aria-label="Move leader" title="Move leader, or drag its head" aria-expanded={choosing} onClick={()=>setChoosing(!choosing)}><Move size={16}/></button>
      {children}
    </div>{choosing&&<div className="leaderSides"><Sides state={state} done={()=>setChoosing(false)}/></div>}</div>
}
