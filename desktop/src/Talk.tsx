import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { Check, Copy } from 'lucide-react'
import { useDraft } from './lasting'
import { absolute, elapsed } from './model'
import { Composer } from './Notes'
import { pendingReply, speaker, stays, went } from './talkWords'
import { Empty, Modal, Spin } from './ui'
import type { Account, TalkLine } from './types'
import type { App } from './useSpool'

/** The most that the engine sends at once, in bytes. */
const LONG=4000

/** The talk as the engine has it. An answer can come at any time, so it is read again while it is in sight. */
function useTalk({call}:App,name:string){
  const [lines,setLines]=useState<TalkLine[]>(),[failure,setFailure]=useState(''),turn=useRef(0)
  const read=useCallback(async()=>{
    const mine=++turn.current
    try{
      const said=await call<{lines:TalkLine[]}>({op:'talk',name})
      if(mine===turn.current){setLines(said.lines);setFailure('')}
      return said.lines
    }catch(e){if(mine===turn.current)setFailure(e instanceof Error?e.message:String(e))}
  },[call,name])
  useEffect(()=>{
    let done=false,timer:ReturnType<typeof setTimeout>
    const look=async(first=false)=>{
      if(first||!document.hidden)await read()
      if(!done)timer=setTimeout(look,5000)
    }
    void look(true)
    return()=>{done=true;clearTimeout(timer)}
  },[read])
  return {lines,failure,read}
}

function Lines({lines,agent,now,sending}:{lines:TalkLine[];agent:string;now:number;sending:boolean}){
  return <div className="notes">{lines.map((l,i)=>{
    const state=went(l,sending&&l.by==='you'&&i===lines.length-1)
    return <article key={l.at+'.'+i}>
      <div><b>{speaker(l,agent)}</b>{l.issue!=null&&<> <span className="secondary" title={l.project}>#{l.issue}</span></>}</div>
      <p className="noteText">{l.text}</p>
      <div className="between">{state&&<p className={'noteTo'+(state.warn?' warnText':'')}>{state.says}</p>}
        <time title={absolute(l.at)}>{elapsed(l.at,now)}</time></div>
    </article>
  })}</div>
}

function Talk({app,a,name}:{app:App;a:Account;name:string}){
  const {lines,failure,read}=useTalk(app,name),draft=useDraft(app.session?.file,'talk.'+name),[,setText]=draft
  const box=useRef<HTMLDivElement>(null),follows=useRef(true),[copied,setCopied]=useState(false),url=a.teammate!.url
  // The newest line is in sight, unless somebody reads further up.
  useLayoutEffect(()=>{if(follows.current)box.current!.scrollTop=box.current!.scrollHeight},[lines])
  // What went out while this was closed is no draft any more.
  const busy=app.pendingOp
  const pending=!failure&&lines?pendingReply(lines,name,app.now):undefined
  useEffect(()=>{if(!busy)setText(was=>was)},[busy,setText])
  async function send(text:string){
    follows.current=true
    try{await app.call({op:'talkWrite',name,text})}
    catch(e){
      const now=await read()
      if(now&&!stays(lines??[],now,text))setText(was=>was===text?'':was)
      throw e
    }
    await read()
    return 'Sent to '+a.name
  }
  return <Modal app={app} own title={a.name}>
    {failure&&<div className="errorBox" role="alert">{failure}</div>}
    {!failure&&(pending||a.teammate?.closed===true)&&<div className="secondary" role="status" aria-label="Recorded talk status" style={{padding:'0 16px'}}>
      {pending&&<p>Last confirmed send <time title={absolute(pending.sent)}>{elapsed(pending.sent,app.now)}</time>.
        {pending.reply?<> Last recorded reply <time title={absolute(pending.reply)}>{elapsed(pending.reply,app.now)}</time>. No later reply is shown in this talk.</>:' No reply is recorded yet.'}</p>}
      {a.teammate?.closed===true&&<p>The last Messages read was blocked. Current reply status is unknown.</p>}
    </div>}
    <div className="body" ref={box} role="region" aria-label={'Talk with '+a.name} tabIndex={0}
      onScroll={e=>{const {scrollHeight,scrollTop,clientHeight}=e.currentTarget;follows.current=scrollHeight-scrollTop-clientHeight<24}}>
      {!lines?!failure&&<Spin text="Reading the talk…"/>:!lines.length?
        <Empty title="Nothing was said yet" body="Write the first line below. What Spool writes to it stands here too."/>:
        <Lines lines={lines} agent={a.name} now={app.now} sending={busy}/>}
    </div>
    <Composer app={app} label={'Message to '+a.name} placeholder={'Write to '+a.name+'…'} action="Send message" most={LONG} draft={draft}
      caption="It goes out once, just as you write it, from your own account." send={send}/>
    {url&&<div className="modalActions"><button className="btn" onClick={async()=>setCopied(await app.copy(url))}>
      {copied?<Check size={14} aria-label="Copied"/>:<Copy size={14}/>}Copy link to its last sign</button></div>}
  </Modal>
}

/** What was said with a persistent agent, the oldest first, and a field to write along. */
export function TalkSheet({app,id}:{app:App;id:string}){
  const a=app.snapshot?.accounts?.find(a=>a.id===id),name=a?.teammate?.talk
  return a&&name?<Talk key={name} app={app} a={a} name={name}/>:
    <Modal app={app} title="No address"><p className="body">The pool file has no address of this agent now, so there is nobody to write to.</p></Modal>
}
