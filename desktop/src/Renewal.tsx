import { useCallback, useEffect, useRef, useState } from 'react'
import { ChevronDown, X } from 'lucide-react'
import { dispatch, underway } from './dispatch'
import { lasting, restarted, stood } from './lasting'
import { Host, IconButton, Mark, Switch } from './ui'
import type { App } from './useSpool'

/** What the engine says about Spool itself. The app tells it to the page each minute. */
export type Renewal={
  answer:string; on:boolean|null; version:string; latest:string|null; notes:string[]
  /** `works` if agents are at work, so what is `ready` has to wait for them. */
  ready:string|null; works:boolean; failed:string|null; registered:boolean
  computers:{id:string;has:string;waits:string|null}[]
}

const signs=['pointermove','pointerdown','keydown','wheel','input','focus'], MINUTE=60_000, opened=Date.now()
/** A text that would be lost. What somebody searched for is not worth waiting. */
const unsaved=()=>[...document.querySelectorAll<HTMLInputElement>('main :is(input,textarea):not(.search *),.leader textarea')]
  .some(field=>!field.readOnly&&field.selectionStart!=null&&field.value&&!JSON.stringify(lasting).includes(JSON.stringify(field.value)))

/** The app ends for its update once nobody is at work here, and stands there again afterwards. */
export function useRenewal(loading:boolean,settled:boolean,tell:(text:string)=>void,report:(e:unknown)=>void){
  const [spool,setSpool]=useState<Renewal|null>(null)
  const [renewed,setRenewed]=useState(false)
  const touched=useRef(Date.now()),going=useRef(false)
  const hear=useCallback((next:Renewal)=>{
    setSpool(next)
    const before=localStorage.getItem('spool.version')
    if(before&&before!==next.version)setRenewed(true)
    localStorage.setItem('spool.version',next.version)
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
  useEffect(()=>{
    const here=()=>{touched.current=Date.now()}
    const rests=()=>Date.now()-touched.current>=(document.hidden?MINUTE:5*MINUTE)&&!document.querySelector('dialog[open]')&&!unsaved()
    const news=(e:Event)=>{
      const next=(e as CustomEvent<Renewal>).detail
      hear(next)
      // If the last restart brought nothing, the next one has time.
      const early=restarted&&Date.now()-opened<60*MINUTE
      if(next.ready&&!next.works&&!early&&rests())void restart(rests)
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
  return {spool,hear,restart,renewed,seeRenewed:()=>setRenewed(false)}
}

const RestartNow=({app,kind}:{app:App;kind:string})=>app.spool?.ready&&!app.spool.works?
  <button className={kind} onClick={()=>void app.restart()}>Restart now</button>:null

/** Above every page but Updates, which says more. */
export function RenewalLine({app}:{app:App}){
  const {spool,renewed,seeRenewed}=app
  if(!spool||app.page==='updates'||!spool.ready&&!renewed)return null
  const [first]=spool.latest===spool.version?spool.notes:[]
  return <div className="renewal" role="status">{spool.ready?<>
    <span>Spool {spool.ready} is ready. It restarts by itself once {spool.works?'the agents make a pause':'nobody uses it'}.</span>
    <RestartNow app={app} kind="link"/></>:<>
    <span>This is Spool {spool.version} now.{first&&' New: '+first}</span>
    <button className="link" onClick={()=>{seeRenewed();app.navigate('updates')}}>What is new</button>
    <IconButton icon={X} text="Dismiss" run={seeRenewed}/></>}
  </div>
}

/** The answer first, then each computer. `again` tries a version once more that did not start. */
export function Itself({app,spool,again}:{app:App;spool:Renewal;again?:()=>void}){
  const {on,notes,computers,answer}=spool
  const turn=(on:boolean)=>void app.perform(async()=>app.hear(await app.call<Renewal>({op:'updateItself',on})))
  return <section className="upScheduleBox" aria-label="Spool itself">
    <div className="upLine">
      <h2 className="inlineName"><Mark size={18}/><span>{answer}</span></h2>
      <RestartNow app={app} kind="btn primary"/>
      {!spool.ready&&spool.failed&&again&&<button className="btn" onClick={again}>Try again</button>}
    </div>
    <ul className="upComputers">{computers.map(c=><li key={c.id}>
      <Host name={c.id==='local'?null:c.id}/><b>{c.has}</b>{c.waits&&!answer.includes(c.waits)&&<span>{c.waits}</span>}</li>)}</ul>
    {computers.length>1&&!app.session?.access.allIn&&<p className="caption">Spool looks after the other computers once you give it <button className="link" onClick={()=>app.open({type:'access'})}>all-in access</button>.</p>}
    {notes.length>0&&<details className="upReceipts"><summary>What is new in {spool.latest}<ChevronDown size={14}/></summary>
      <ul>{notes.map((note,i)=><li key={i}>{note}</li>)}</ul></details>}
    {on!=null&&<div className="upLine upControls">
      <span>Spool updates itself. It takes only what carries the proof of its own releases, and restarts once nobody uses it and no agent works.</span>
      <Switch name="Spool updates itself" on={on} disabled={app.pendingOp} run={turn}/></div>}
  </section>
}
