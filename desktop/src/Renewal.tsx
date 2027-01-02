import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react'
import { ChevronDown, X } from 'lucide-react'
import { dispatch, underway } from './dispatch'
import { lasting, restarted, stood } from './lasting'
import { Host, IconButton, Switch } from './ui'
import type { App } from './useSpool'

/** What the engine says about Spool itself. The app tells it to the page each minute. */
export type Renewal={
  answer:string; on:boolean|null; version:string; latest:string|null; notes:string[]
  /** The version of this window. On Linux the system puts a new engine beside an old window. */
  window?:string
  /** `works` if agents are at work, so what is `ready` has to wait for them. */
  ready:string|null; works:boolean
  /** macOS will ask what a new version may read, so it only comes once a person said yes. */
  asks:boolean; agreed:boolean; failed:string|null; registered:boolean
  computers:{id:string;has:string;waits:string|null;state?:string;at?:number}[]
}

const signs=['pointermove','pointerdown','keydown','wheel','input','focus'], MINUTE=60_000, opened=Date.now()
/** A text that would be lost. What somebody searched for is not worth waiting. */
const unsaved=()=>[...document.querySelectorAll<HTMLInputElement>(
  'main :is(input:not([type=checkbox],[type=radio]),textarea):not(.search *),.leader textarea')]
  .some(field=>!field.readOnly&&field.value&&!JSON.stringify(lasting).includes(JSON.stringify(field.value)))

/** The app ends for its update once nobody is at work here, and stands there again afterwards. */
export function useRenewal(loading:boolean,settled:boolean,tell:(text:string)=>void,report:(e:unknown)=>void){
  const [spool,setSpool]=useState<Renewal|null>(null)
  const [renewed,setRenewed]=useState(false)
  const touched=useRef(Date.now()),going=useRef(false),latest=useRef<Renewal|null>(null)
  const hear=useCallback((told:Renewal)=>{
    const next={...told,window:told.window??latest.current?.window}
    latest.current=next
    setSpool(next)
    const before=localStorage.getItem('spool.version'),own=next.window??next.version
    if(before&&before!==own)setRenewed(true)
    localStorage.setItem('spool.version',own)
  },[])
  /** Without `may` a person asked for it. What is half done holds it up for some seconds at most. */
  const restart=useCallback(async(may?:()=>boolean)=>{
    if(going.current)return
    going.current=true
    if(!may)tell('Spool restarts.')
    let error:unknown='Spool is still at work on something. Try again in a moment.'
    for(let tries=20;tries&&(!may||may());tries--){
      if(!underway)try{
        const page={kept:lasting,scroll:document.querySelector('main')?.scrollTop}
        await dispatch('',{op:'restart',page,seen:!document.hidden})
        return
      }catch(e){error=e}
      await new Promise(done=>setTimeout(done,1000))
    }
    going.current=false
    if(!may)report(error)
  },[tell,report])
  const install=useCallback(async()=>{
    tell('Spool installs its update.')
    try{
      const next=await dispatch<Renewal>('',{op:'updateItself'})
      hear(next)
      if(next.ready&&!next.works)void restart()
      else tell(next.answer)
    }catch(e){report(e)}
  },[tell,hear,restart,report])
  useEffect(()=>{
    const here=()=>{touched.current=Date.now()}
    const rests=(soon:boolean)=>Date.now()-touched.current>=(soon||document.hidden?MINUTE:5*MINUTE)&&!document.querySelector('dialog[open]')&&!unsaved()
    const news=(e:Event)=>{
      const next=(e as CustomEvent<Renewal>).detail
      hear(next)
      // If the last restart brought nothing, the next one has time. Whoever said
      // yes has to answer macOS, and is still near after a minute.
      const early=restarted&&Date.now()-opened<60*MINUTE
      if(next.ready&&next.on===true&&next.works===false&&!early&&rests(next.agreed)){
        const target=next.ready
        void restart(()=>{
          const current=latest.current
          // An earlier idle announcement is not permission after a newer one.
          return !!current&&current.ready===target&&current.on===true&&current.works===false&&rests(current.agreed)
        })
      }
    }
    signs.forEach(e=>window.addEventListener(e,here,true));window.addEventListener('spool-update',news)
    return()=>{signs.forEach(e=>window.removeEventListener(e,here,true));window.removeEventListener('spool-update',news)}
  },[hear,restart])
  // The page works, so the engine may take this version for a good one.
  useEffect(()=>{if(restarted&&!loading)void dispatch('',{op:'resumed'}).catch(report)},[loading,report])
  useEffect(()=>{
    if(!settled||!stood?.scroll)return
    const {scroll}=stood,began=Date.now()
    stood.scroll=0
    // What a page shows comes bit by bit. Whoever scrolls now is not pulled back.
    const timer=setInterval(()=>{
      const main=document.querySelector('main'),taken=touched.current>began
      if(!taken)main?.scrollTo(0,scroll)
      if(taken||Date.now()-began>5000||main&&main.scrollTop>=scroll-1)clearInterval(timer)
    },100)
    return()=>clearInterval(timer)
  },[settled])
  return {spool,hear,restart,install,renewed,seeRenewed:()=>setRenewed(false)}
}

const RestartNow=({app,spool,kind}:{app:App;spool:Renewal;kind:string})=>spool.asks?
  <button className={kind} onClick={()=>void app.install()}>Install now</button>:spool.ready&&!spool.works?
  <button className={kind} onClick={()=>void app.restart()}>Restart now</button>:null

/** Beside an error that a newer Spool would not have, such as a pool that one wrote. */
export const UpdateFor=({app,why}:{app:App;why:string})=>why.includes('spool upkeep self update')&&app.spool?.on!=null?
  <button className="btn" onClick={()=>void app.install()}>Update Spool</button>:null

/** Above every page but Updates, which says more. */
export function RenewalLine({app}:{app:App}){
  const {spool,renewed,seeRenewed}=app
  if(spool?.window&&spool.window!==spool.version)return <div className="renewal" role="status">
    <span>Spool {spool.version} is installed, and this window is still {spool.window}. Quit Spool and open it again.</span>
  </div>
  if(!spool||app.page==='updates'||!spool.ready&&!renewed)return null
  const [first]=spool.latest===spool.version?spool.notes:[]
  return <div className="renewal" role="status">{spool.ready?<>
    <span>Spool {spool.ready} is ready. It restarts by itself once {spool.works?'the agents make a pause':'nobody uses it'}.</span>
    <RestartNow app={app} spool={spool} kind="link"/></>:<>
    <span>This is Spool {spool.version} now.{first&&' New: '+first}</span>
    <button className="link" onClick={()=>{seeRenewed();app.navigate('updates')}}>What is new</button>
    <IconButton icon={X} text="Dismiss" run={seeRenewed}/></>}
  </div>
}

/** The answer is the head of the page Updates. Then comes each computer. */
export function Itself({app,spool,children,showComputers=true}:{app:App;spool:Renewal;children?:ReactNode;showComputers?:boolean}){
  const {on,notes,computers,answer}=spool,[head]=answer.split(/\.( |$)/)
  const turn=(on:boolean)=>void app.perform(async()=>app.hear(await app.call<Renewal>({op:'updateItself',on})))
  return <section className="upItself" aria-label="Spool itself">
    <div className="upLine">
      <div><h1>{head}</h1><p>{answer.slice(head.length+2)}</p></div>
      <div className="upActions">{children}<RestartNow app={app} spool={spool} kind="btn"/></div>
    </div>
    {spool.ready&&on===true&&!spool.works&&<p className="caption">Automatic restart also waits for {spool.agreed?'1 minute':'5 minutes (1 minute when hidden)'} of inactivity, no open dialogs or unsaved text, and unfinished app operations to end. After an update restart, another automatic attempt can wait up to an hour.</p>}
    {showComputers&&<ul className="upComputers">{computers.map(c=><li key={c.id} title={c.id==='local'?undefined:c.id}>
      <Host name={c.id==='local'?null:c.id}/><div>{c.has}</div>{c.waits&&!answer.includes(c.waits)&&<p>{c.waits}</p>}</li>)}</ul>}
    {computers.length>1&&!app.session?.access.allIn&&<p className="caption">Spool looks after the other computers once you give it <button className="link" onClick={()=>app.open({type:'access'})}>all-in access</button>.</p>}
    {notes.length>0&&<details className="upReceipts"><summary>New in Spool {spool.latest}<ChevronDown size={14}/></summary>
      <ul>{notes.map((note,i)=><li key={i}>{note}</li>)}</ul></details>}
    {on!=null&&<div className="upLine upControls">
      <span>Spool updates itself, and restarts once nobody needs it.</span>
      <Switch name="Spool updates itself" on={on} disabled={app.pendingOp} run={turn}/></div>}
  </section>
}
