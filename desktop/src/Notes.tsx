import { useEffect, useRef, useState } from 'react'
import { ArrowUp, Check, Clock3, MessageSquareText } from 'lucide-react'
import { absolute, elapsed, formatNum, jobTitle, revisionId } from './model'
import { Empty, Spin, WorkerLabel } from './ui'
import './notes.css'
import type { App } from './useSpool'
import type { Job, Note, Notes } from './types'

// A finished job can still have notes to read, but only these can take one.
const OPEN=['queued','blocked','running','paused','uncertain','interrupted','held']
const MAX=2000
export const takesNotes=(j:Job)=>OPEN.includes(j.status)&&!j.id.startsWith('community-')

/** Notes reload when the job moves, and keep pace with a running one. */
export function useNotes(app:App,j:Job){
  const [notes,setNotes]=useState<Notes>()
  const [failure,setFailure]=useState('')
  const call=app.call
  const wanted=takesNotes(j)||!!j.notes
  useEffect(()=>{
    if(!wanted)return
    let alive=true
    let timer:ReturnType<typeof setTimeout>
    async function get(){
      try{
        const next=await call<Notes>({op:'notes',id:j.id})
        if(!alive)return
        setNotes(next);setFailure('')
      }catch(e){if(alive)setFailure(String(e))}
      if(alive&&j.status==='running')timer=setTimeout(get,1800)
    }
    void get()
    return()=>{alive=false;clearTimeout(timer)}
  },[call,wanted,j.id,j.status,j.units,j.notes])
  return {notes,failure,setNotes}
}

function Delivery({note:n,status}:{note:Note;status:string}){
  if(n.recipients.length)return <ul className="noteTo">{n.recipients.map((r,i)=><li key={i} title={absolute(r.at)}>
    <WorkerLabel id={r.worker}/><span>{r.role==='reader'?'as reviewer':'as writer'}, attempt {r.step}</span>
    {r.replied?<span className="good"><Check size={13}/>Replied</span>:<span>{status==='running'?'Working on it':'No reply recorded'}</span>}
  </li>)}</ul>
  const waiting=status==='running'?'Waiting for the next agent call':status==='held'?'Waiting for you to reconsider this job':
    status==='queued'||status==='blocked'?'Waiting for the job to start':'Waiting for the job to resume'
  return <p className={'noteTo'+(n.state==='waiting'?'':' warnText')}><Clock3 size={13}/>{n.state==='waiting'?waiting:
    n.state==='too_large'?'Left out. The agent had no room for it beside the files.':'Not read. The job ended before another agent call.'}</p>
}

export function NoteList({app,job:j,notes,failure}:{app:App;job:Job;notes?:Notes;failure:string}){
  if(!notes)return failure?<div className="errorBox" role="alert">{failure}</div>:<Spin text="Reading notes…"/>
  if(!notes.notes.length)return <Empty icon={MessageSquareText} title="No notes yet" body="Write one below to steer the agents on this job."/>
  return <>{failure&&<div className="errorBox" role="alert">{failure}</div>}<ol className="notes">{notes.notes.map(n=><li key={n.id}>
    <p className="noteText">{n.text}</p>
    <div className="between"><Delivery note={n} status={j.status}/><time title={absolute(n.at)}>{elapsed(n.at,app.now)}</time></div>
  </li>)}</ol></>
}

/** `send` says what to tell once the engine took the text. */
function Composer({app,label,placeholder,action,caption,full=false,send}:{app:App;label:string;placeholder:string;action:string;caption:string;full?:boolean;send:(text:string)=>Promise<string>}){
  const [text,setText]=useState('')
  const box=useRef<HTMLTextAreaElement>(null)
  const bytes=new TextEncoder().encode(text.trim()).length
  const ready=!!text.trim()&&bytes<=MAX&&!full&&!app.pendingOp
  const submit=()=>{if(ready)void app.perform(async()=>{
    const told=await send(text)
    // Keep the draft when the engine refuses it, and what was typed meanwhile.
    setText(now=>now===text?'':now);app.tell(told)
    await app.pull();box.current?.focus()
  })}
  return <div className="noteBar">
    <div className="composer">
      {/* Older system web views lack field-sizing, so rows follow typed lines there. */}
      <textarea ref={box} rows={Math.min(6,text.split('\n').length)} aria-label={label} placeholder={placeholder} value={text}
        disabled={full} onChange={e=>setText(e.target.value)} onKeyDown={e=>{
          if(e.key==='Enter'&&!e.shiftKey&&!e.nativeEvent.isComposing){e.preventDefault();submit()}
        }}/>
      <button className="send" aria-label={action} onClick={submit} disabled={!ready}><ArrowUp size={17}/></button>
    </div>
    <p className={'caption'+(bytes>MAX?' bad':'')}>{bytes>MAX?formatNum(bytes)+' of '+formatNum(MAX)+' bytes. Shorten it.':caption}</p>
  </div>
}

/** Stays below every tab, so you can write while you watch the trace. */
export function NoteBar({app,job:j,notes,sent}:{app:App;job:Job;notes?:Notes;sent:(n:Notes)=>void}){
  const full=notes?.remaining===0
  return <Composer app={app} label="Note to this job’s agents" action="Send note" full={full}
    placeholder={full?'This job has all the notes it can hold':'Tell this job’s agents something…'}
    caption={j.status==='running'?'The agent working now won’t see it. Every later call will, unless this one passes the checks and ends the job.':
      'Every agent call from here on gets this note. The goal, files and checks stay the same.'}
    send={async text=>{
      const next=await app.call<Notes>({op:'note',id:j.id,text})
      sent(next)
      return next.duplicate?'That note was already sent':'Note saved for the next agent call'
    }}/>
}

/** Below a verified patch. */
export function ReviseBar({app,job:j}:{app:App;job:Job}){
  return <Composer app={app} label="Comment on this patch" action="Send back" placeholder="What should change in this patch?"
    caption="A new job makes the whole change again with your comment. This job and its patch stay as they are."
    send={async text=>{
      const newId=revisionId(j.id,app.snapshot!.queue.jobs)
      await app.call({op:'revise',id:j.id,newId,text})
      app.close()
      return 'Sent back as '+jobTitle(newId)+'. It waits in the queue.'
    }}/>
}
