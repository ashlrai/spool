import { useContext, useLayoutEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type PointerEvent, type ReactNode } from 'react'
import { flushSync } from 'react-dom'
import { Move, PanelBottom, PanelLeft, PanelRight, PictureInPicture2 } from 'lucide-react'
import { leaderRange, lowRange, sides, tallRange, type Layout, type LayoutState, type Point, type Side } from './layout'
import { LeaderAvatar, LeaderIdentity, leaderName } from './LeaderProfile'
import { arrow, hear } from './Resize'

const icons={left:PanelLeft,right:PanelRight,bottom:PanelBottom,float:PictureInPicture2}
/** Where the leader stands, to choose with the mouse or with keys. */
export function Sides({state,done}:{state:LayoutState;done?:()=>void}){
  return <div className="segmented" role="group" aria-label="Leader position">{(Object.keys(sides) as Side[]).map(id=>{const Icon=icons[id]
    return <button key={id} aria-pressed={!state.layout.orb&&state.layout.side===id} aria-label={sides[id]} title={sides[id]} onClick={()=>{state.change({side:id,orb:false});done?.()}}><Icon size={14}/><span>{sides[id]}</span></button>})}</div>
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

/** What makes it larger at the bottom, by its edge, and over the page, by its corner. */
export function Corner({state}:{state:LayoutState}){
  const [moving,setMoving]=useState(false)
  const {side,leader,low,tall}=state.layout,flat=side==='bottom',[least,most]=flat?lowRange:leaderRange
  const help=flat?'Up and down arrow keys resize.':'Arrow keys resize. Shift and arrow keys move.'
  const larger=(from:DOMRect,x:number,y:number):Partial<Layout>=>flat?{low:within(from.height-y,lowRange,innerHeight*.6)}:
    // A small viewport can clamp the other dimension without the person resizing it.
    {leader:x?within(from.width+x,leaderRange,innerWidth*.9):leader,tall:y?within(from.height+y,tallRange,innerHeight*.9):tall}
  function drag(e:PointerEvent<HTMLElement>){
    if(e.button!==0)return
    e.preventDefault()
    const from=box().getBoundingClientRect(),to=shell(),{clientX:x,clientY:y}=e
    let now:Partial<Layout>={}
    setMoving(true)
    follow(e,m=>{now=larger(from,m.clientX-x,m.clientY-y);for(const [name,n] of Object.entries(now))n===null?to.style.removeProperty('--'+name):to.style.setProperty('--'+name,n+'px')},
      // Saved before anything else can happen, such as closing the window.
      ()=>flushSync(()=>{setMoving(false);state.change(now)}))
  }
  return <div className={'resize'+(moving?' moving':'')} role="separator" aria-orientation={flat?'horizontal':'vertical'} aria-label="Resize leader" tabIndex={0}
    aria-valuemin={least} aria-valuemax={most} aria-valuenow={(flat?low:leader)??(flat?320:324)}
    aria-description={help} title={'Drag to resize. Double-click to reset.\nClick, then use the keys. '+help}
    onPointerDown={e=>{drag(e);hear(e)}} onDoubleClick={()=>state.change({leader:null,tall:null,low:null})} onKeyDown={e=>{
      const [x,y]=arrow(e),from=box().getBoundingClientRect()
      if(!(flat?y:x||y))return
      e.preventDefault()
      // Kept inside the same margins as in the style, so each key press back moves it at once.
      if(e.shiftKey&&!flat)state.change({spot:[within(from.left+x,[8,innerWidth],innerWidth-from.width-24),within(from.top+y,[8,innerHeight],innerHeight-from.height-24)]})
      else state.change(larger(from,x,y))
    }}/>
}

// The chat opens beside the avatar until moved. Neither drag changes the avatar or the sidebar.
export const chatStyle=({chatSpot,chatSize}:Partial<Layout>)=>({
  ...chatSpot&&{'--chat-x':chatSpot[0]+'px','--chat-y':chatSpot[1]+'px'},
  ...chatSize&&{'--chat-w':chatSize[0]+'px','--chat-h':chatSize[1]+'px'},
})

function adjust(from:DOMRect,grip:string,dx:number,dy:number):Partial<Layout>{
  // A dragged edge keeps its opposite fixed. The keyboard can grow in either direction.
  function axis(at:number,size:number,delta:number,start:string,end:string,least:number,room:number){
    const far=at+size
    if(grip==='move')at+=delta
    else if(grip==='keys')size+=delta
    else if(grip.includes(start)){size=Math.min(far-8,Math.max(least,size-delta));at=far-size}
    else if(grip.includes(end))size=Math.min(room-8-at,size+delta)
    size=Math.min(room-16,Math.max(least,Math.round(size)))
    return [Math.max(8,Math.min(room-8-size,Math.round(at))),size]
  }
  const [x,w]=axis(from.left,from.width,dx,'w','e',leaderRange[0],innerWidth)
  const [y,h]=axis(from.top,from.height,dy,'n','s',tallRange[0],innerHeight)
  const change:Partial<Layout>={chatSpot:[x,y]}
  if(grip!=='move')change.chatSize=[w,h]
  return change
}

function dragChat(e:PointerEvent<HTMLElement>,state:LayoutState,grip:string){
  if(!e.isPrimary||e.button!==0)return
  e.preventDefault()
  const from=box().getBoundingClientRect(),to=shell(),{clientX:x,clientY:y}=e
  let next:Partial<Layout>|undefined
  follow(e,m=>{
    if(!next&&grip==='move'&&Math.hypot(m.clientX-x,m.clientY-y)<4)return
    next=adjust(from,grip,m.clientX-x,m.clientY-y)
    for(const [name,value] of Object.entries(chatStyle(next)))to.style.setProperty(name,value)
  },()=>{
    const saved=next
    if(saved)flushSync(()=>state.change(saved))
  })
}

function ChatGrips({state}:{state:LayoutState}){
  const corner=useRef<HTMLSpanElement>(null)
  const help='Arrow keys resize. Shift and arrow keys move. Home resets.'
  useLayoutEffect(()=>{
    const panel=box(),handle=corner.current!
    const watch=new ResizeObserver(()=>{
      if(panel.hidden)return
      handle.setAttribute('aria-valuemin',String(Math.min(leaderRange[0],innerWidth-16)))
      handle.setAttribute('aria-valuemax',String(innerWidth-16))
      handle.setAttribute('aria-valuenow',String(panel.offsetWidth))
      handle.setAttribute('aria-valuetext',panel.offsetWidth+' px wide, '+panel.offsetHeight+' px high')
      // When resizing by keyboard the message no longer has focus to keep itself in view.
      if(document.activeElement===handle)panel.querySelector('.composer')?.scrollIntoView({block:'nearest'})
    })
    watch.observe(panel);watch.observe(document.documentElement)
    return()=>watch.disconnect()
  },[])
  const reset=()=>state.change({chatSpot:null,chatSize:null})
  function keys(e:KeyboardEvent){
    if(e.altKey||e.ctrlKey||e.metaKey)return
    if(e.key==='Home'){e.preventDefault();reset();return}
    const [dx,dy]=arrow(e)
    if(!dx&&!dy)return
    e.preventDefault()
    state.change(adjust(box().getBoundingClientRect(),e.shiftKey?'move':'keys',dx,dy))
  }
  return <div className="chatGrips">
    {['n','s','e','w','nw','ne','sw'].map(edge=><span key={edge} className={edge} aria-hidden="true" onPointerDown={e=>dragChat(e,state,edge)}/>)}
    <span className="se" ref={corner} role="separator" aria-orientation="vertical" tabIndex={0} aria-label="Resize leader"
      aria-description={help} title={'Drag to resize. Double-click to reset.\nClick, then use the keys. '+help}
      onPointerDown={e=>{dragChat(e,state,'se');hear(e)}} onDoubleClick={reset} onKeyDown={keys}/>
  </div>
}

/** Which edge the pointer is at. Anywhere else the leader floats. */
const edge=(x:number,y:number):Side=>x<64?'left':x>innerWidth-64?'right':y>innerHeight-64?'bottom':'float'
/** The head of the leader. Whoever drags it takes the leader along, to an edge or over the page. */
export function Head({state,children}:{state:LayoutState;children:ReactNode}){
  const [choosing,setChoosing]=useState(false)
  const move=useRef<HTMLButtonElement>(null)
  const {profile}=useContext(LeaderIdentity),orb=state.layout.orb
  // The position button is about to disappear. Focus the message in its new place.
  function placed(){
    flushSync(()=>setChoosing(false))
    const target=document.getElementById('leader-message')??box()
    target.focus()
  }
  function drag(e:PointerEvent<HTMLElement>){
    if(e.button!==0||(e.target as Element).closest('button'))return
    if(orb)return dragChat(e,state,'move')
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
  const keys=(e:KeyboardEvent)=>{
    if(e.key!=='Escape'||!choosing)return
    e.stopPropagation()
    flushSync(()=>setChoosing(false))
    move.current?.focus()
  }
  return <div onKeyDown={keys}>{orb&&<ChatGrips state={state}/>}<div className="leaderTitle" onPointerDown={drag} onMouseDown={still}>
      {(profile.avatar||profile.image)&&<LeaderAvatar profile={profile}/>}
      <h2 title={profile.name.trim()||undefined}>{leaderName(profile)}</h2><span className="push"/>
      {!orb&&<button ref={move} className="iconButton" aria-label="Move leader" title="Move leader, or drag its head" aria-expanded={choosing} onClick={()=>setChoosing(!choosing)}><Move size={16}/></button>}
      {children}
    </div>{!orb&&choosing&&<div className="leaderSides"><Sides state={state} done={placed}/></div>}</div>
}

export function LeaderOrb({state,open}:{state:LayoutState;open:()=>void}){
  const {profile}=useContext(LeaderIdentity)
  const drag=useRef<{id:number;start:Point;base:Point;spot?:Point}>(null)
  const dragged=useRef(false)
  const [spot,setSpot]=useState<Point>()
  const name='Open '+(profile.name.trim()||'leader')
  const bound=(x:number,y:number,orb:HTMLButtonElement):Point=>
    [within(x,[8,innerWidth-8],innerWidth-orb.offsetWidth-8),within(y,[8,innerHeight-8],innerHeight-orb.offsetHeight-8)]
  function move(e:PointerEvent<HTMLButtonElement>){
    const d=drag.current
    if(!d||d.id!==e.pointerId)return
    const x=e.clientX-d.start[0],y=e.clientY-d.start[1]
    if(!d.spot&&Math.hypot(x,y)<4)return
    d.spot=bound(d.base[0]+x,d.base[1]+y,e.currentTarget)
    dragged.current=true
    setSpot(d.spot)
  }
  function stop(e:PointerEvent<HTMLButtonElement>,save:boolean){
    const d=drag.current
    if(!d||d.id!==e.pointerId)return
    drag.current=null
    if(save&&d.spot)state.change({orbSpot:d.spot})
    setSpot(undefined)
  }
  return <button className={'leaderOrb'+(spot?' dragging':'')} id="leader-orb" aria-label={name} title={name+'\nDrag or use arrow keys to move'}
    aria-keyshortcuts="ArrowLeft ArrowRight ArrowUp ArrowDown"
    style={spot?{left:spot[0],top:spot[1]}:undefined}
    onPointerDown={e=>{
      if(!e.isPrimary||e.button!==0)return
      const {left,top}=e.currentTarget.getBoundingClientRect()
      drag.current={id:e.pointerId,start:[e.clientX,e.clientY],base:[left,top]}
      dragged.current=false
      e.currentTarget.setPointerCapture(e.pointerId)
      hear(e)
    }}
    onPointerMove={move} onPointerUp={e=>stop(e,true)} onPointerCancel={e=>stop(e,false)} onLostPointerCapture={e=>stop(e,false)}
    onKeyDown={e=>{
      const [x,y]=arrow(e)
      if(!x&&!y)return
      e.preventDefault()
      const {left,top}=e.currentTarget.getBoundingClientRect()
      state.change({orbSpot:bound(left+x,top+y,e.currentTarget)})
    }}
    onClick={e=>{if(!dragged.current||e.detail===0)open();dragged.current=false}}><LeaderAvatar profile={profile} size={state.layout.orbSize-20}/></button>
}
