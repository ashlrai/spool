import { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { invoke } from '@tauri-apps/api/core'
import { draw } from './looks/characters'
import { LeaderAvatar, leaderName, useLeaderIdentity } from './LeaderProfile'
import { moves, type Scene } from './looks/look'
import { Tips } from './Tip'
import './style.css'
import './companion.css'

const FRAME=1000/12,ASK=2500
const wish=<T,>(wish:'look'|'drag'|'open')=>invoke<T>('companion',{wish})
/** What one sees, in words: the state first, then a line for each thread. */
function words({tip,threads}:Scene){
  const lines=threads.slice(0,6).map(t=>t.name+(t.passed===null?t.agent&&', '+t.agent:t.passed?', passed':', failed'))
  return [tip,...lines,...threads.length>6?[threads.length-6+' more']:[]].join('\n')
}

function Companion(){
  const {profile}=useLeaderIdentity(),custom=profile.name.trim()||profile.avatar||profile.image
  const [scene,setScene]=useState<Scene>({tip:'Spool',waits:false,threads:[]})
  const canvas=useRef<HTMLCanvasElement>(null),pressed=useRef<[number,number]>(null)
  // The bridge already knows it. A scene like the last one draws nothing.
  useEffect(()=>{
    let last='',timer=0,alive=true
    async function ask(){
      if(!document.hidden)try{
        const next=await wish<Scene>('look'),now=JSON.stringify(next)
        if(alive&&now!==last){last=now;setScene(next)}
      }catch{/* The next question finds out. */}
      if(alive)timer=window.setTimeout(ask,ASK)
    }
    void ask()
    return()=>{alive=false;clearTimeout(timer)}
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
      draw(to,scene,now,w,h,calm.matches,dark.matches)
      element.dataset.drawn=String(Number(element.dataset.drawn??0)+1)
      if(!calm.matches&&moves(scene,now))timer=window.setTimeout(show,FRAME)
    }
    show()
    window.addEventListener('resize',show);document.addEventListener('visibilitychange',show);calm.addEventListener('change',show)
    dark.addEventListener('change',show)
    return()=>{clearTimeout(timer);window.removeEventListener('resize',show);document.removeEventListener('visibilitychange',show);calm.removeEventListener('change',show);dark.removeEventListener('change',show)}
  },[scene])
  // A press that moves drags the window, and one that does not opens Spool.
  const note=custom?words(scene)+'\nLeader: '+leaderName(profile):words(scene)
  return <><canvas ref={canvas} role="img" aria-label={note} title={note}
    onPointerDown={e=>{pressed.current=e.button===0?[e.screenX,e.screenY]:null}}
    onPointerMove={e=>{
      const at=pressed.current
      if(at&&Math.hypot(e.screenX-at[0],e.screenY-at[1])>3){pressed.current=null;void wish('drag')}
    }}
    onPointerUp={()=>{if(pressed.current){pressed.current=null;void wish('open')}}}/>
    {custom&&<span className="companionLeader" aria-hidden="true"><LeaderAvatar profile={profile}/><span>{leaderName(profile)}</span></span>}
  </>
}
createRoot(document.getElementById('root')!).render(<><Companion/><Tips/></>)
