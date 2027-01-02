import { useEffect, useMemo, useRef, useState } from 'react'
import { ArrowUp, Check, Clock3, MessageSquareText, X } from 'lucide-react'
import { useDraft } from './lasting'
import { absolute, elapsed, formatNum, jobTitle, revisionId } from './model'
import { Empty, IconButton, Spin, WorkerLabel } from './ui'
import { placeName, samePlace, type Place } from './Diff'
import './notes.css'
import type { App } from './useSpool'
import type { Job, LineNote, Note, Notes } from './types'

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
    <WorkerLabel id={r.worker} work={{}}/><span>{r.role==='reader'?'as reviewer':'as writer'}, attempt {r.step}</span>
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

/** `send` says what to tell once the engine took the text, or nothing if it stays
    here. `more` is what goes along, so the text can be empty. `about` takes the focus.
    A `draft` is kept by whoever gives it. */
export function Composer({app,label,placeholder,action,caption,most=MAX,draft,full=false,more=false,about,send}:{app:App;label:string;placeholder:string;action:string;caption:string;most?:number;draft?:ReturnType<typeof useDraft>;full?:boolean;more?:boolean;about?:string;send:(text:string)=>Promise<string>}){
  const own=useState(''),text=draft?draft[0]:own[0],setText=draft?draft[1]:own[1]
  const box=useRef<HTMLTextAreaElement>(null)
  const bytes=new TextEncoder().encode(text.trim()).length
  useEffect(()=>{if(about)box.current?.focus()},[about])
  const ready=(!!text.trim()||more)&&bytes<=most&&!full&&!app.pendingOp
  const submit=()=>{if(ready)void app.perform(async()=>{
    const told=await send(text)
    // Keep the draft when the engine refuses it, and what was typed meanwhile.
    setText(now=>now===text?'':now)
    if(!told)return
    app.tell(told)
    await app.pull();box.current?.focus()
  })}
  return <div className="noteBar">
    <div className="composer">
      {/* Older system web views lack field-sizing, so rows follow typed lines there. */}
      <textarea ref={box} rows={Math.min(6,text.split('\n').length)} aria-label={label} placeholder={placeholder} value={text}
        disabled={full} onChange={e=>{const {value}=e.target;setText(()=>value)}} onKeyDown={e=>{
          if(e.key==='Enter'&&!e.shiftKey&&!e.nativeEvent.isComposing){e.preventDefault();submit()}
        }}/>
      <button className="send" aria-label={action} onClick={submit} disabled={!ready}><ArrowUp size={17}/></button>
    </div>
    <p className={'caption'+(bytes>most?' bad':'')}>{bytes>most?formatNum(bytes)+' of '+formatNum(most)+' bytes. Shorten it.':caption}</p>
  </div>
}

/** Stays below every tab, so you can write while you watch the trace. */
export function NoteBar({app,job:j,notes,draft,sent}:{app:App;job:Job;notes?:Notes;draft:ReturnType<typeof useDraft>;sent:(n:Notes)=>void}){
  const full=notes?.remaining===0
  return <Composer app={app} label="Note to this job’s agents" action="Send note" full={full} draft={draft}
    placeholder={full?'This job has all the notes it can hold':'Tell this job’s agents something…'}
    caption={j.status==='running'?'The agent working now won’t see it. Every later call will, unless this one passes the checks and ends the job.':
      'Every agent call from here on gets this note. The goal, files and checks stay the same.'}
    send={async text=>{
      const next=await app.call<Notes>({op:'note',id:j.id,text})
      sent(next)
      return next.duplicate?'That note was already sent':'Note saved for the next agent call'
    }}/>
}

/** What somebody was typing to its agents when the job ended. No agent of it can get that any more. */
export function LeftNote({app,draft:[text,change]}:{app:App;draft:ReturnType<typeof useDraft>}){
  return !!text.trim()&&<div className="noteBar">
    <p className="caption">The job ended before this note went out.</p>
    <p className="noteText">{text}</p>
    <div className="noteTo"><button className="link" onClick={()=>void app.copy(text)}>Copy note</button>
      <button className="link" onClick={()=>change(()=>'')}>Discard note</button></div>
  </div>
}

/** What somebody wrote on lines of this patch and did not send back yet, and the line they are at.
 * Words that are still being typed are kept with their line, so they never end up at another one. */
export function useLineNotes(file:string|undefined,job:string){
  const [kept,change]=useDraft(file,'lines.'+job),[left,leave]=useDraft(file,'begun.'+job)
  const notes=useMemo<LineNote[]>(()=>kept?JSON.parse(kept):[],[kept]),begun=useMemo<LineNote|undefined>(()=>left?JSON.parse(left):undefined,[left])
  const [place,setPlace]=useState<Place|undefined>(begun),text=begun?.text??''
  const setNotes=(next:LineNote[])=>change(()=>next.length?JSON.stringify(next):'')
  // Who presses "Send back" means this one, too, although it is not in the list yet.
  const all=begun&&text.trim()?[...notes,{...begun,text:text.trim()}]:notes
  const go=(next:LineNote[],to?:Place)=>{setNotes(next);leave(()=>'');setPlace(to)}
  const draft:ReturnType<typeof useDraft>=[text,next=>leave(was=>{
    const now=next(was?JSON.parse(was).text:'')
    return now&&place?JSON.stringify({...place,text:now}):''
  })]
  return {notes,setNotes,all,place,draft,
    /** To another line, or away from this one. What was typed here joins the others. */
    pick:(p?:Place)=>go(all,p&&samePlace(p,place)?undefined:p),clear:()=>go([])}
}

/** Below a verified patch, for all of it and for the line that was pressed. `back` takes the focus to the patch. */
export function ReviseBar({app,job:j,lines:{notes,setNotes,all,place,draft,pick,clear},back}:{app:App;job:Job;lines:ReturnType<typeof useLineNotes>;back:()=>void}){
  const patch=useDraft(app.session?.file,'patch.'+j.id)
  return <>
    {notes.length>0&&<ul className="lineNotes" aria-label="Notes on lines">{notes.map((n,i)=><li key={i} title={placeName(n)+'\n'+n.text}>
      <b>{placeName(n)}</b><span>{n.text}</span>
      <IconButton icon={X} text={'Take out the note on '+placeName(n)} run={()=>{setNotes(notes.filter((_,k)=>k!==i));back()}}/>
    </li>)}</ul>}
    {place&&<Composer app={app} label={'Note on '+placeName(place)} about={placeName(place)} action="Add note" placeholder="What should change here?"
      caption={'On '+placeName(place)+'. Press the line again to leave it.'} draft={draft} send={async()=>{pick();back();return ''}}/>}
    <Composer app={app} label="Comment on this patch" action="Send back" placeholder="What should change in this patch?" more={all.length>0} draft={patch}
      caption="Press a line to write about it. A new job makes the whole change again with your comments, and this one stays as it is."
      send={async text=>{
        const newId=revisionId(j.id,app.snapshot!.queue.jobs)
        await app.call({op:'revise',id:j.id,newId,text,...(all.length&&{notes:all})})
        clear();app.close()
        return 'Sent back as '+jobTitle(newId)+'. It waits in the queue.'
      }}/>
  </>
}
