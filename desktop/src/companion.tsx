import { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { ChevronDown, ChevronUp, ArrowUpRight } from 'lucide-react'
import { invoke } from '@tauri-apps/api/core'
import { characters as signs, draw as characters, type Cell } from './looks/characters'
import { draw as drawn } from './looks/drawn'
import { LeaderAvatar, leaderName, useLeaderIdentity } from './LeaderProfile'
import { ARRIVES, chosenLook, moves, type Look, type Scene } from './looks/look'
import { Wordmark } from './Spools'
import { Kbd, MetricBar, shortcut } from './ui'
import { Tips } from './Tip'
import './style.css'
import './companion.css'

const looks:Record<string,Look>={characters,drawn}

const FRAME=1000/12,ASK=2500,EDGE=8,WIDE=7,HIGH=12
const wish=<T,>(wish:'look'|'drag'|'open'|'resize'|'pointer',extra?:{edge?:string})=>invoke<T>('companion',{wish,...extra})
type Caption={work:string;limit:string;pool:string;left?:number}
type Picture=Omit<Scene,'status'>&{caption?:Caption}
type Pointer={x:number;y:number;inside:boolean}
const unknown=(pool='No reading'):Picture=>({tip:'Spool: Status unknown',waits:false,threads:[],caption:{work:'Status unknown',limit:'',pool}})

/** Keep the summary legible without putting names on the desktop. */
function words({tip,threads,caption}:Picture){
  const results=[true,false].map(passed=>{
    const n=threads.filter(t=>t.passed===passed).length
    return n?n+(passed?' passed':' failed'):''
  }).filter(Boolean).join(', ')
  return [tip,caption?.limit,results].filter(Boolean).join('\n')
}

const shadowed=(color:string)=>{
  const rgb=color.slice(1).match(/../g)!
  return 'rgb('+rgb.map(c=>Math.round(parseInt(c,16)*.45)).join(',')+')'
}
const same=(a:Cell|undefined,b:Cell|undefined)=>a===b||!!a&&!!b&&a.sign===b.sign&&a.color===b.color&&a.light===b.light
const edgeAt=(x:number,y:number,w:number,h:number)=>{
  const n=y<EDGE,s=y>h-EDGE,e=x>w-EDGE,west=x<EDGE
  return (n?'n':'')+(s?'s':'')+(e?'e':'')+(west?'w':'')
}
const cursorOf=(edge:string)=>edge==='n'||edge==='s'?'ns-resize':edge==='e'||edge==='w'?'ew-resize':edge==='ne'||edge==='sw'?'nesw-resize':edge==='nw'||edge==='se'?'nwse-resize':'default'

function paintCell(to:CanvasRenderingContext2D,cell:Cell,left:number,top:number,dark:boolean){
  to.globalAlpha=.72;to.strokeText(cell.sign,left,top)
  to.globalAlpha=cell.light;to.fillStyle=dark?cell.color:shadowed(cell.color);to.fillText(cell.sign,left,top)
}

/** Draw only the signs that changed. A first picture, a new size or the large look still draws all of it. */
function paintSigns(to:CanvasRenderingContext2D,scene:Scene,now:number,w:number,h:number,still:boolean,dark:boolean,before:(Cell|undefined)[][]|null){
  const wide=Math.floor(w/WIDE),high=Math.floor(h/HIGH)
  if(wide>=50&&high>=14||!before)return null
  const time=still?Math.max(0,...scene.threads.map(t=>t.at))+ARRIVES:now
  const rows=signs(scene,time,wide,high)
  if(before.length!==high||before[0]?.length!==wide)return null
  const x0=Math.floor((w-wide*WIDE)/2),y0=Math.floor((h-high*HIGH)/2)
  const dirty:boolean[][]=rows.map(row=>row.map(()=>false))
  let n=0
  rows.forEach((row,y)=>row.forEach((cell,x)=>{
    if(same(cell,before[y][x]))return
    for(let dy=-1;dy<=1;dy++)for(let dx=-1;dx<=1;dx++){
      const yy=y+dy,xx=x+dx
      if(yy>=0&&yy<high&&xx>=0&&xx<wide)dirty[yy][xx]=true
    }
  }))
  to.font='600 11px ui-monospace,Menlo,Consolas,monospace';to.textAlign='center';to.textBaseline='middle'
  to.lineJoin='round';to.lineWidth=2;to.strokeStyle=dark?'#141522':'#f2f4fa'
  dirty.forEach((row,y)=>row.forEach((changed,x)=>{
    if(!changed)return
    n++
    to.clearRect(x0+x*WIDE-1,y0+y*HIGH-1,WIDE+2,HIGH+2)
    const cell=rows[y][x]
    if(cell)paintCell(to,cell,x0+(x+.5)*WIDE,y0+(y+.5)*HIGH,dark)
  }))
  to.globalAlpha=1
  return {rows,n}
}

function Companion(){
  const {profile}=useLeaderIdentity(),custom=profile.name.trim()||profile.avatar||profile.image
  const [scene,setScene]=useState<Picture>(()=>unknown())
  const [expanded,setExpanded]=useState(false)
  const toggle=useRef<HTMLButtonElement>(null)
  const canvas=useRef<HTMLCanvasElement>(null),pressed=useRef<[number,number]>(null),pulling=useRef('')
  const grid=useRef<(Cell|undefined)[][]|null>(null),heard=useRef(0),seen=useRef('')
  const [look,setLook]=useState(chosenLook)
  useEffect(()=>{
    const sync=()=>setLook(chosenLook())
    window.addEventListener('storage',sync)
    return()=>window.removeEventListener('storage',sync)
  },[])
  // The bridge already knows it. A scene like the last one draws nothing.
  useEffect(()=>{
    let last='',timer=0,expiry=0,alive=true
    function show(next:Scene){
      if(!alive)return
      clearTimeout(expiry)
      const {status:s,tip,waits}=next,now=Date.now()/1000
      // The wide terminal look paints labels. Give every look only public facts.
      const threads=next.threads.map(({mark,at,passed})=>({id:'',name:'Job',agent:'Worker',mark,at,passed}))
      const base={tip,waits,threads}
      let picture:Picture=base
      if(s!==undefined){
        const dated=s&&Number.isSafeInteger(s.asOf)&&s.asOf>0&&s.asOf<=now
        picture=unknown(dated&&now>=s.asOf+30?'Reading expired':undefined)
        if(dated&&now<s.asOf+30&&Number.isSafeInteger(s.running)&&s.running>=0){
          const {lowest,limits,until}=s
          const counted=Number.isSafeInteger(limits)&&limits>=0
          const measured=counted&&limits>0&&lowest!==null&&Number.isInteger(lowest)&&lowest>=0&&lowest<=10000&&Number.isSafeInteger(until)
          const known=measured&&until>now
          const limit=limits===0?'No limits listed':known?(limits>1?'Lowest ':'')+lowest/100+'% left':'Limits unknown'
          const pool=!counted?'Count unknown':measured&&!known?'Limit expired':limits+(limits===1?' limit':' limits')
          picture={...base,caption:{work:s.running?s.running+' running':'None running',limit,pool,left:known?lowest/100:undefined}}
          // Expire the reading locally even if the next bridge reply gets stuck.
          const end=Math.min(s.asOf+30,known?s.until:Infinity)
          expiry=window.setTimeout(()=>show(next),Math.ceil(end*1000-Date.now()))
        }
      }
      // A newer timestamp alone must not wake a still picture.
      const key=JSON.stringify(picture)
      if(key!==last){last=key;setScene(picture)}
    }
    async function ask(){
      if(!document.hidden)try{show(await wish<Scene>('look'))}catch{show({...unknown(),status:null})}
      if(alive)timer=window.setTimeout(ask,ASK)
    }
    void ask()
    return()=>{alive=false;clearTimeout(timer);clearTimeout(expiry)}
  },[])
  useEffect(()=>{
    const element=canvas.current!,to=element.getContext('2d')!,calm=matchMedia('(prefers-reduced-motion: reduce)')
    const dark=matchMedia('(prefers-color-scheme: dark)')
    let timer=0
    function show(){
      clearTimeout(timer)
      if(document.hidden)return
      const {innerWidth:w,innerHeight:h,devicePixelRatio:dense}=window,now=Date.now()/1000
      const sized=element.width!==Math.round(w*dense)||element.height!==Math.round(h*dense)
      if(sized){element.width=Math.round(w*dense);element.height=Math.round(h*dense)}
      const stamp=look+'/'+dark.matches+'/'+calm.matches+'/'+w+'x'+h+'/'+(scene.caption?1:0)
      if(sized||stamp!==seen.current){grid.current=null;seen.current=stamp}
      to.setTransform(dense,0,0,dense,0,0)
      const room=scene.caption?44:0
      if(room)to.clearRect(0,h-room,w,room)
      const still=calm.matches,lookName=look
      let painted=0
      if(lookName==='characters'){
        const dirty=paintSigns(to,scene,now,w,h-room,still,dark.matches,grid.current)
        if(dirty){grid.current=dirty.rows;painted=dirty.n}
        else{
          characters(to,scene,now,w,h-room,still,dark.matches)
          const wide=Math.floor(w/WIDE),high=Math.floor((h-room)/HIGH)
          if(wide<50||high<14){
            const time=still?Math.max(0,...scene.threads.map(t=>t.at))+ARRIVES:now
            grid.current=signs(scene,time,wide,high)
            painted=grid.current.reduce((n,row)=>n+row.filter(Boolean).length,0)
          }else{grid.current=null;painted=-1}
        }
      }else{
        ;(looks[lookName]??characters)(to,scene,now,w,h-room,still,dark.matches)
        grid.current=null;painted=-1
      }
      element.dataset.look=lookName
      element.dataset.signs=String(painted)
      element.dataset.drawn=String(Number(element.dataset.drawn??0)+1)
      if(!calm.matches&&moves(scene,now))timer=window.setTimeout(show,FRAME)
    }
    show()
    window.addEventListener('resize',show);document.addEventListener('visibilitychange',show);calm.addEventListener('change',show)
    dark.addEventListener('change',show)
    return()=>{clearTimeout(timer);window.removeEventListener('resize',show);document.removeEventListener('visibilitychange',show);calm.removeEventListener('change',show);dark.removeEventListener('change',show)}
  },[scene,look])
  // WebKit may not tell a window without the keyboard about the pointer.
  useEffect(()=>{
    const element=canvas.current!
    const hear=()=>{heard.current=Date.now()}
    element.addEventListener('pointermove',hear);element.addEventListener('pointerover',hear)
    let timer=0,alive=true,over=false
    const tell=(type:string,x:number,y:number,target:EventTarget)=>{
      target.dispatchEvent(new PointerEvent(type,{bubbles:true,cancelable:true,clientX:x,clientY:y,pointerType:'mouse',view:window}))
    }
    async function ask(){
      if(!alive)return
      if(!document.hidden&&Date.now()-heard.current>400)try{
        const at=await wish<Pointer|Scene>('pointer')
        if(at&&typeof (at as Pointer).inside==='boolean'){
          const {x,y,inside}=at as Pointer
          if(inside){
            const target=document.elementFromPoint(x,y)??element
            tell(over?'pointermove':'pointerover',x,y,target)
            over=true
          }else if(over){tell('pointerout',x,y,element);over=false}
        }else alive=false
      }catch{/* A page without the native window keeps the browser's own pointer. */}
      if(alive)timer=window.setTimeout(ask,100)
    }
    timer=window.setTimeout(ask,400)
    return()=>{alive=false;clearTimeout(timer);element.removeEventListener('pointermove',hear);element.removeEventListener('pointerover',hear)}
  },[])
  // A press that moves drags the window, a pull at the edge changes its size, and one that does not opens Spool.
  const {caption}=scene
  const note=custom&&!caption?words(scene)+'\nLeader: '+leaderName(profile):words(scene)
  return <><canvas ref={canvas} role="img" aria-label={note} title={note}
    onPointerDown={e=>{
      if(e.button!==0){pressed.current=null;pulling.current='';return}
      const edge=edgeAt(e.clientX,e.clientY,innerWidth,innerHeight)
      if(edge){
        // Or nobody hears when the button goes up outside of this window.
        e.currentTarget.setPointerCapture(e.pointerId)
        pulling.current=edge;pressed.current=null;void wish('resize',{edge});return
      }
      pulling.current='';pressed.current=[e.screenX,e.screenY]
    }}
    onPointerMove={e=>{
      if(pulling.current&&e.isTrusted&&!e.buttons){pulling.current='';void wish('resize',{edge:''})}
      const edge=pulling.current||edgeAt(e.clientX,e.clientY,innerWidth,innerHeight)
      e.currentTarget.style.cursor=cursorOf(pulling.current||edge)
      if(pulling.current){void wish('resize',{edge:pulling.current});return}
      // One that the page made up above says nothing about where on the screen it is.
      const at=e.isTrusted&&pressed.current
      if(at&&Math.hypot(e.screenX-at[0],e.screenY-at[1])>3){pressed.current=null;void wish('drag')}
    }}
    onPointerUp={()=>{
      if(pulling.current){pulling.current='';void wish('resize',{edge:''});return}
      if(pressed.current){pressed.current=null;void wish('open')}
    }}/>
    {caption?<div className="companionPool" onKeyDown={e=>{
      if(e.key==='Escape'&&expanded){setExpanded(false);toggle.current?.focus()}
    }}>
      <div className="companionRow">
        <span className="companionMark" aria-hidden="true">{custom?<LeaderAvatar profile={profile} size={16}/>:<Wordmark height={22}/>}</span>
        <span className="companionStatus"><b>{caption.work}</b>{caption.limit&&<span>{caption.limit}</span>}</span>
        <button ref={toggle} type="button" aria-label="Resource pool" title="Resource pool" aria-expanded={expanded}
          aria-controls="companion-details" onClick={()=>setExpanded(!expanded)}>
          {expanded?<ChevronDown size={16}/>:<ChevronUp size={16}/>}
        </button>
      </div>
      <section id="companion-details" aria-label="Resource pool" hidden={!expanded}>
        <div className="between"><b>Resource pool</b>{caption.pool}</div>
        {caption.left!==undefined&&<div role="meter" aria-label="Lowest limit left" aria-valuenow={caption.left} aria-valuetext={caption.left+'% left'}>
          <MetricBar value={caption.left}/>
        </div>}
        <button type="button" className="btn primary" aria-description={'Leader in Spool, '+shortcut('L').replace('Meta','Command')}
          onClick={()=>void wish('open')}>Open Spool <ArrowUpRight size={16}/></button>
        <small><span>Leader<span> in Spool</span></span> <Kbd command>L</Kbd></small>
      </section>
    </div>:custom&&<span className="companionLeader" aria-hidden="true"><LeaderAvatar profile={profile}/><span>{leaderName(profile)}</span></span>}
  </>
}
createRoot(document.getElementById('root')!).render(<><Companion/><Tips/></>)
