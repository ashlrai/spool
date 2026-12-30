import { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { invoke } from '@tauri-apps/api/core'
import { draw as characters } from './looks/characters'
import { draw as drawn } from './looks/drawn'
import { LeaderAvatar, leaderName, useLeaderIdentity } from './LeaderProfile'
import { chosenLook, moves, type Look, type Scene } from './looks/look'
import { Tips } from './Tip'
import './style.css'
import './companion.css'

const looks:Record<string,Look>={characters,drawn}

const FRAME=1000/12,ASK=2500
const wish=<T,>(wish:'look'|'drag'|'open')=>invoke<T>('companion',{wish})
type Picture=Omit<Scene,'status'>&{caption?:{work:string;limit:string}}
const unknown:Picture={tip:'Spool: Status unknown',waits:false,threads:[],caption:{work:'Status unknown',limit:''}}

/** Keep the summary legible without putting names on the desktop. */
function words({tip,threads,caption}:Picture){
  if(caption){
    const results=[true,false].map(passed=>{
      const n=threads.filter(t=>t.passed===passed).length
      return n?n+(passed?' passed':' failed'):''
    }).filter(Boolean).join(', ')
    return [tip,caption.limit,results].filter(Boolean).join('\n')
  }
  const lines=threads.slice(0,6).map(t=>t.name+(t.passed===null?t.agent&&', '+t.agent:t.passed?', passed':', failed'))
  return [tip,...lines,...threads.length>6?[threads.length-6+' more']:[]].join('\n')
}

function Companion(){
  const {profile}=useLeaderIdentity(),custom=profile.name.trim()||profile.avatar||profile.image
  const [scene,setScene]=useState<Picture>({...unknown})
  const canvas=useRef<HTMLCanvasElement>(null),pressed=useRef<[number,number]>(null)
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
      const {status:s,...base}=next,now=Date.now()/1000
      let picture:Picture=base
      if(s!==undefined){
        picture=unknown
        if(s&&Number.isSafeInteger(s.asOf)&&s.asOf>0&&s.asOf<=now&&now<s.asOf+30&&Number.isSafeInteger(s.running)&&s.running>=0){
          const {lowest}=s
          const known=lowest!==null&&Number.isInteger(lowest)&&lowest>=0&&lowest<=10000&&s.until>now
          const limit=s.limits===0?'No limits listed':known?(s.limits>1?'Lowest ':'')+lowest/100+'% left':'Limits unknown'
          picture={...base,caption:{work:s.running?s.running+' running':'None running',limit}}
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
      if(!document.hidden)try{show(await wish<Scene>('look'))}catch{show({...unknown,status:null})}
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
      if(element.width!==Math.round(w*dense)||element.height!==Math.round(h*dense)){element.width=Math.round(w*dense);element.height=Math.round(h*dense)}
      to.setTransform(dense,0,0,dense,0,0)
      const room=scene.caption?44:0
      if(room)to.clearRect(0,h-room,w,room)
      ;(looks[look]??characters)(to,scene,now,w,h-room,calm.matches,dark.matches)
      element.dataset.look=look
      element.dataset.drawn=String(Number(element.dataset.drawn??0)+1)
      if(!calm.matches&&moves(scene,now))timer=window.setTimeout(show,FRAME)
    }
    show()
    window.addEventListener('resize',show);document.addEventListener('visibilitychange',show);calm.addEventListener('change',show)
    dark.addEventListener('change',show)
    return()=>{clearTimeout(timer);window.removeEventListener('resize',show);document.removeEventListener('visibilitychange',show);calm.removeEventListener('change',show);dark.removeEventListener('change',show)}
  },[scene,look])
  // A press that moves drags the window, and one that does not opens Spool.
  const {caption}=scene
  const note=custom&&!caption?words(scene)+'\nLeader: '+leaderName(profile):words(scene)
  return <><canvas ref={canvas} role="img" aria-label={note} title={note}
    onPointerDown={e=>{pressed.current=e.button===0?[e.screenX,e.screenY]:null}}
    onPointerMove={e=>{
      const at=pressed.current
      if(at&&Math.hypot(e.screenX-at[0],e.screenY-at[1])>3){pressed.current=null;void wish('drag')}
    }}
    onPointerUp={()=>{if(pressed.current){pressed.current=null;void wish('open')}}}/>
    {caption?<span className="companionStatus" aria-hidden="true">
      {custom&&<LeaderAvatar profile={profile} size={16}/>}
      <span><b>{caption.work}</b>{caption.limit&&<span>{caption.limit}</span>}</span>
    </span>:custom&&<span className="companionLeader" aria-hidden="true"><LeaderAvatar profile={profile}/><span>{leaderName(profile)}</span></span>}
  </>
}
createRoot(document.getElementById('root')!).render(<><Companion/><Tips/></>)
