import { useContext, useEffect, useLayoutEffect, useRef, useState, type ClipboardEvent, type DragEvent, type ReactNode, type RefObject } from 'react'
import { flushSync } from 'react-dom'
import { ArrowUp, Check, ChevronDown, CircleAlert, CircleDashed, ListRestart, LoaderCircle, MessageSquareText, PanelRight, PictureInPicture2, RefreshCw, Search, Undo2, X } from 'lucide-react'
import { mapOf } from './inventory'
import { absolute, count, jobTitle, ms, named, ownName, pretty, usesOf, when, workerName } from './model'
import type { Action, Sheet, Trace, TraceCall, Turn } from './types'
import { useSeconds, type App } from './useSpool'
import { leaderRange, type LayoutState } from './layout'
import { Corner, Head } from './LeaderPlace'
import { LeaderAvatar, LeaderIdentity, leaderName } from './LeaderProfile'
import { Resize } from './Resize'
import { useDraft, useLasting } from './lasting'
import { Empty, IconButton, Mark, WorkerMark } from './ui'
import { find, manner, obstacle, order, Picker, useAsked, Who } from './Picker'
import { spent } from './Spend'
import { kinds, openTrace } from './Trace'
import { Markdown } from './Reading'
import { Inbox } from './Inbox'
import { CarriedNote, Steering } from './Outside'

/** What the person looks at, as a map ID. The question never holds it. */
export function looking(app:App):{map:string;says:string}|null{
  const of=app.sheet
  if(!of)return null
  return lookingSheet(of)
}
function lookingSheet(of:Sheet):{map:string;says:string}|null{
  switch(of.type){
    case 'job':return {map:'job:'+of.id,says:jobTitle(of.id)}
    case 'agent':return {map:'agent:'+of.id,says:workerName(of.id)}
    case 'credit':
    case 'connect':return {map:'account:'+of.account.id,says:of.account.name}
    case 'case':return of.job?{map:'job:'+of.job,says:jobTitle(of.job)}:null
    case 'trace':{
      const job=of.run.startsWith('q-')?of.run.slice(2):null
      return job?{map:'job:'+job,says:jobTitle(job)}:null
    }
    case 'node':{
      const node=of.report.nodes.find(n=>n.id===of.id)
      return node?mapOf(node):null
    }
    case 'access':case 'work':case 'add':case 'command':case 'route':case 'phone':case 'switch':case 'alone':case 'leftovers':
    case 'factory':case 'draft':case 'challenge':case 'setup':case 'offer':case 'keys':case 'talk':
      return null
    default:{
      const never:never=of
      return never
    }
  }
}

/** Opens the leader and gives this part of it, at once, so what is typed next goes there. */
export function leaderPart(app:App,id:'leader-message'|'leader-model'){flushSync(()=>app.setPanel(true));return document.getElementById(id)}
/** Opens the list of who can answer, from anywhere. */
export const whoAnswers=(app:App)=>leaderPart(app,'leader-model')?.click()

const actions:Record<Exclude<Action,'none'>,string>={
  status:'Open Home',queue:'Open the queue',usage:'Inspect usage',agents:'See every agent',changes:'Review changes',
  refresh:'Refresh readings',pause:'Pause admissions',resume:'Open admissions',checkpoint:'Stop at checkpoint',drain:'Drain queue',
}

/** Who answers: use only recorded model information for a historical turn. */
const receiptSpeaker=(id?:string|null)=>id?'Worker '+id+', model not recorded':'Model not recorded'
function Speaker({id,uses,at,local,recorded}:{id?:string|null;uses?:{name:string;mark?:string|null;effort?:string|null;fast?:boolean};at:ReactNode;local?:boolean;recorded?:boolean}){
  const {profile}=useContext(LeaderIdentity)
  return <div className="speaker">{uses?<Who mark={uses.mark} name={uses.name} way={uses} size={20}/>:
    <>{id&&!recorded?<WorkerMark id={id} of="model" size={20}/>:local?<Mark size={16}/>:<LeaderAvatar profile={profile} size={16}/>}<b>{local?'Spool':recorded?receiptSpeaker(id):id?workerName(id):leaderName(profile)}</b></>}<small>{at}</small></div>
}
/** What an answer took: "42 s, 3,210 tokens, about $0.04, included in your plans". */
function took({elapsed_ms,bills,units,handoffs}:Turn){
  return [elapsed_ms==null?count(units,'unit'):ms(elapsed_ms<1000?elapsed_ms:Math.round(elapsed_ms/1000)*1000),
    spent((bills??[]).map(b=>({...b,end:1}))),handoffs>0&&count(handoffs,'handoff')].filter(Boolean).join(', ')
}

/** What it asked the map before it answered, in words. */
function Looked({up}:{up?:string[]|null}){
  return up?.length?<div className="turnMeta"><Search size={13}/><span>Looked up: {up.join(', ')}</span></div>:null
}

/** What it does, each with its reason, and what a person can do about it. */
function Steps({app,turn}:{app:App;turn:Turn}){
  const {steps=[],quoted}=turn,words=(text:string)=>app.snapshot?named(text,app.snapshot):text
  if(!steps.length)return null
  return <><ul className="deeds">{steps.map(s=><li key={s.id} className={s.state}>
      {s.state==='done'?<Check size={16}/>:s.state==='failed'?<CircleAlert size={16}/>:s.state==='undone'?<Undo2 size={16}/>:s.state==='began'?<LoaderCircle size={16}/>:<CircleDashed size={16}/>}
      <div><b>{s.says?words(s.says):'Something it cannot do'}</b>
        {s.text&&<q>{s.text}</q>}
        <p>{s.why}{s.state==='offered'&&s.asks&&' '+s.asks}</p>
        {s.state==='undone'&&<p>You took this back.</p>}
        {s.state==='began'&&<p>Nobody knows yet how it ended.</p>}
        {s.failed&&<p className="bad">That did not work: {s.failed}</p>}</div>
      {s.state==='offered'?<button className="btn" disabled={app.pendingOp} aria-label={words(s.says)} onClick={()=>app.leadStep(turn.id,s.n,false)}>Do it</button>:
        s.undo&&<button className="btn" disabled={app.pendingOp} aria-label={'Undo: '+words(s.says)} onClick={()=>app.leadStep(turn.id,s.n,true)}>Undo</button>}
    </li>)}</ul>
    {quoted&&steps.some(s=>s.state==='offered')&&<p className="caption">It has read what others wrote, so it does nothing of this by itself.</p>}</>
}

/** An answer while it grows. It has the shape of the finished one, so nothing jumps when that comes. */
function Growing({app,grew}:{app:App;grew:()=>void}){
  const {id,message,at,of}=app.pending!,{call}=app,[seen,setSeen]=useState<TraceCall>(),[up,setUp]=useState<string[]>([]),now=useSeconds()
  useEffect(()=>{
    let done=false,timer:ReturnType<typeof setTimeout>|undefined
    async function look(){
      // There is nothing to read before somebody is called.
      const events=await call<Trace[]>({op:'trace',run:id}).catch(()=>[] as Trace[]),last=events.flatMap(e=>e.calls??[]).at(-1)
      if(done)return
      if(last)setSeen(last)
      setUp(events.filter(e=>e.event==='looked').flatMap(e=>e.detail.says as string[]))
      timer=setTimeout(look,500)
    }
    void look()
    return()=>{done=true;clearTimeout(timer)}
  },[call,id])
  useLayoutEffect(grew,[seen])
  const chosen=of&&find(app.snapshot,{...of,name:''})[0],step=seen?.steps?.filter(s=>s.end==null).at(-1)
  const uses=chosen?{...chosen.way,mark:chosen.m.mark,name:chosen.m.name}:seen&&usesOf(seen.worker)
  const does=!seen?chosen?'Asking if it can answer':'Looking who can answer':seen.end!=null?seen.outcome==='replied'?'Reading what it said':'Going on to the next one':
    step&&step.kind!=='waiting'?kinds[step.kind].label+(step.target?' '+step.target:''):seen.text?'Finishing':'Waiting for the first word'
  return <div className="turn"><div className="question">{message}</div>
    <Speaker id={seen?.worker} uses={uses} at={ms(Math.max(1,Math.floor(now-at/1000))*1000)}/>
    <Looked up={up}/>
    {seen?.text?<div className="answer"><Markdown app={app} text={seen.text} title="The answer so far"/></div>:
      seen?.thought&&<div className="thought"><p>{seen.thought.replace(/\*\*/g,'')}</p></div>}
    <div className="turnMeta"><LoaderCircle size={13} className="spin"/><span role="status">{does}</span></div>
  </div>
}

function Reply({app,turn}:{app:App;turn:Turn}){
  const action=turn.action
  function run(action:Action){
    switch(action){
      case 'none':return
      case 'status':return app.navigate('overview')
      case 'refresh':return app.pull(true)
      case 'pause':case 'resume':case 'checkpoint':case 'drain':return app.control(action)
      default:return app.navigate(action)
    }
  }
  const known=action&&action!=='none'&&Object.hasOwn(actions,action),{uses}=turn
  const local=turn.status==='map'
  return <div className="turn">
    {turn.focus&&<div className="turnMeta" title={turn.focus.id}><MessageSquareText size={13}/>With a message from {turn.focus.from==='operator'?'you':ownName(turn.focus.from)}</div>}
    {turn.message&&<div className="question">{turn.message}</div>}
    <Speaker id={turn.writer} uses={uses} at={<time title={absolute(turn.at)}>{when(turn.at,app.now)}</time>} local={local} recorded/>
    <Looked up={turn.looked}/>
    {local?<div className="answer mapAnswer">{turn.answer}</div>:turn.status==='verified'&&turn.answer?<div className="answer"><Markdown app={app} text={turn.answer} title={'Reply from '+(uses?.name??receiptSpeaker(turn.writer))}/></div>:turn.status==='running'?<div className="turnMeta"><LoaderCircle size={13} className="spin"/><span role="status">It answers now</span></div>:<div className="held">
      <CircleAlert size={16}/><div><strong>{pretty(turn.status)}</strong>
        <p>{turn.status==='uncertain'?'The call broke off, and its agent may still work. You can resume this turn once it has ended.':turn.why??'There is no checked reply for this turn.'}</p>
        {['paused','interrupted'].includes(turn.status)&&(turn.resume?.live&&turn.resume.allIn===app.session?.access.allIn?
          <button className="link" onClick={()=>app.ask(turn.message,false,{resume:turn.id})} disabled={app.sending}>Resume turn</button>:
          <p>Review the original access and resume with <code>spool lead --id {turn.id} --resume</code> using the original flags.</p>)}</div>
    </div>}
    <Steps app={app} turn={turn}/>
    {turn.status!=='running'&&<div className="turnMeta">
      {turn.status==='verified'&&<Check size={13}/>}<span title={turn.bills?.some(b=>b.micro_usd)?'The amount is at API prices.':undefined}>{local?'From the map, no model called':<>{turn.status==='verified'&&'Checked, '}{took(turn)}</>}</span>
    </div>}
    <div className="turnNext">
      {turn.status==='verified'&&known&&!turn.steps?.length&&<button className="link" disabled={app.pendingOp} onClick={()=>run(action)}>{actions[action]}</button>}
      {turn.writer&&<button className="link" onClick={()=>openTrace(app,turn.id)}>How it went</button>}
    </div>
  </div>
}

type LeaderProps={app:App;state:LayoutState;close:()=>void;dock:()=>void;carry:{map:string;says:string}|null;drop:()=>void}
/** Where somebody was in the message field, under which version of the pool file. */
type Wrote={token:string;focused:boolean;top:number;range:Parameters<HTMLTextAreaElement['setSelectionRange']>|null}|null
/** A draft belongs to the current factory, not whether its panel is open or which version its pool file has. */
export function Leader(props:LeaderProps){
  const {token,file}=props.app.session!,[input,change]=useDraft(file,'leader.text'),wrote=useRef<Wrote>(null)
  const setInput=(text:string)=>change(()=>text)
  return props.app.panel||props.state.layout.orb?<LeaderPanel key={token} {...props} input={input} setInput={setInput} wrote={wrote}/>:null
}
function LeaderPanel({app,state,close,dock,carry,drop,input,setInput,wrote}:LeaderProps&{input:string;setInput:(text:string)=>void;wrote:RefObject<Wrote>}){
  const [includeContext,setContext]=useLasting('leader.context',false)
  const [all,setAll]=useLasting('leader.all',false)
  const {profile}=useContext(LeaderIdentity)
  const ref=useRef<HTMLDivElement>(null)
  const aside=useRef<HTMLElement>(null)
  const box=useRef<HTMLTextAreaElement>(null)
  const asked=useAsked(app),who=asked.now,[picking,setPicking]=useState<HTMLElement|null>(null)
  const seen=looking(app)??carry,[dropped,setDropped]=useState<string|null>(null)
  const tag=seen&&dropped!==seen.map?seen:null
  useEffect(()=>{if(!seen)setDropped(null)},[seen?.map])
  const {token,access:{trusted}}=app.session!,ready=trusted&&(!!app.leaders.length||!!who)
  const [fileNotice,setFileNotice]=useState(false)
  useEffect(()=>setFileNotice(false),[input,app.panel])
  const revealComposer=()=>box.current?.closest('.composer')?.scrollIntoView({block:'nearest'})
  useLayoutEffect(()=>{if(fileNotice)revealComposer()},[fileNotice])
  // A bottom panel can stack the message below the thread. A side panel can meet
  // the error as either changes width. Reserve its space before revealing the field.
  useLayoutEffect(()=>{
    const panel=aside.current!,{side,orb}=state.layout
    const atSide=!orb&&(side==='left'||side==='right')
    const alert=atSide&&app.panel&&ready&&app.error&&!app.sheet?document.querySelector<HTMLElement>('.toastError'):null
    const fit=()=>{
      if(alert){
        const {left,right}=alert.getBoundingClientRect()
        const across=left<panel.offsetLeft+panel.offsetWidth&&panel.offsetLeft<right
        // Use the resting position even while the error slides in.
        panel.style.setProperty('--leader-alert',across?innerHeight-alert.offsetTop+8+'px':null)
      }
      if(document.activeElement===box.current)revealComposer()
    }
    const watch=new ResizeObserver(fit)
    watch.observe(panel,{box:'border-box'})
    if(alert){watch.observe(alert);watch.observe(document.documentElement);fit()}
    return()=>{watch.disconnect();panel.style.removeProperty('--leader-alert')}
  },[app.panel,ready,app.error,app.sheet,state.layout,state.mini])
  // Cells of a spreadsheet and passages of a document often come with a picture of themselves. Their text is what was copied.
  const passage=(data:DataTransfer)=>!!data.getData('text/plain').trim()&&(data.types.includes('text/rtf')||
    !!new DOMParser().parseFromString(data.getData('text/html'),'text/html').body.textContent?.trim())
  // A copied picture can also carry text. Don't let that text silently replace part of a draft.
  function textOnly(e:ClipboardEvent|DragEvent){
    const data='clipboardData' in e?e.clipboardData:e.dataTransfer
    if(!data?.types.includes('Files')||'clipboardData' in e&&passage(data))return
    e.preventDefault()
    if(e.type!=='dragover')setFileNotice(true)
  }
  function position(focused=false):Wrote{
    const field=box.current
    return field?{token,focused,top:field.scrollTop,
      range:field.value?[field.selectionStart,field.selectionEnd,field.selectionDirection]:null}:null
  }
  function restoreSelection(){
    const field=box.current,saved=wrote.current
    if(field&&saved?.range){
      field.setSelectionRange(...saved.range)
      field.scrollTop=saved.top
    }
    wrote.current=null
  }
  useLayoutEffect(()=>{
    // Hide moves focus to the button first. Only a new pool version needs to move it back.
    if(wrote.current?.token===token)restoreSelection()
    else if(wrote.current?.focused)aside.current?.focus()
    else wrote.current=null
    return()=>{wrote.current=position(document.activeElement===box.current)}
  },[token,wrote])
  // Only hand off focus from the panel itself after a deliberate open before its reading.
  useLayoutEffect(()=>{
    if(!app.panel||!ready||document.activeElement!==aside.current)return
    box.current?.focus()
    restoreSelection()
  },[app.panel,ready,wrote])
  // A refusal can reach a reopened panel. Wait for the words, and leave focus where it is.
  useLayoutEffect(()=>{
    if(!input||!wrote.current||wrote.current.focused)return
    if(wrote.current.token===token)restoreSelection()
    else wrote.current=null
  },[input,token,wrote])
  const {next,passed,back}=who||!app.snapshot?{next:who?[who.m.name]:[],passed:[],back:''}:order(app.snapshot,app.leaders,app.now),held=who&&obstacle(app.snapshot!,who,app.now)
  const prompts=state.layout.prompts.filter(x=>x.trim())
  const shown=app.history.turns.slice(0,all?40:4).reverse()
  const latest=app.history.turns[0]?.id
  // The newest turn is in view from its start, so nobody has to read after text that
  // moves. Who scrolls to something else stays there until they ask again.
  const follows=useRef(true)
  function place(){
    const e=ref.current!,last=e.lastElementChild,start=last?last.getBoundingClientRect().top-e.getBoundingClientRect().top+e.scrollTop-16:0
    return Math.max(0,Math.min(start,e.scrollHeight-e.clientHeight))
  }
  // What grows is drawn before the list around it is there, if the leader opens while it answers.
  const follow=()=>{if(follows.current&&ref.current)ref.current.scrollTop=place()}
  useLayoutEffect(()=>{if(app.sending)follows.current=true;if(app.panel)follow()},[latest,app.sending,app.panel])
  async function send(){
    if(app.sending||!input.trim())return
    const message=input.trim(),retry=position()
    // It keeps the focus while it is read-only. So a late answer has none to give back, or to take.
    box.current?.focus()
    setInput('')
    if(asked.gone)asked.choose(who)
    const ok=await app.ask(message,includeContext,{of:who?.way,map:tag?.map})
    if(!ok){
      if(!box.current?.value)wrote.current=retry
      setInput(input)
    }else setContext(true)
  }
  const pickRoute=()=>{if(app.requireTrust())app.open({type:'route'})}
  // The list gave the focus back as it closed. Chrome does that without a caret, and then loses what is typed.
  const picked=()=>{flushSync(()=>setPicking(null));box.current?.blur();box.current?.focus()}
  const {side,leader:width,orb}=state.layout,recipient=profile.name.trim()||'the leader'
  return <aside ref={aside} className="leader" tabIndex={-1} hidden={!app.panel} aria-label={leaderName(profile)}>{orb?null:side==='bottom'||side==='float'?<Corner state={state}/>:
      <Resize name="Resize leader" of=".leader" variable="--leader" range={leaderRange} most={.44} usual={324}
        width={width} grows={side==='left'?1:-1} save={leader=>state.change({leader})}/>}
    <Head state={state}>
      <IconButton text="Reload conversation" icon={RefreshCw} run={()=>app.pullHistory().catch(app.report)} disabled={!trusted}/>
      <IconButton text={orb?'Dock leader in sidebar':'Collapse leader to avatar'} icon={orb?PanelRight:PictureInPicture2} run={dock}/>
      <IconButton text="Close leader" icon={X} run={close}/>
    </Head>
    <Steering app={app}/>
    <Inbox app={app} first/>
    <div className="thread" ref={ref} onScroll={e=>{follows.current=Math.abs(e.currentTarget.scrollTop-place())<32}}>
      {app.history.unreadable>0&&<p className="caption warn">{app.history.unreadable===1?'1 answer':app.history.unreadable+' answers'} could not be read.</p>}
      {shown.length>0&&app.history.turns.length>4&&<button className="link" onClick={()=>setAll(!all)}>{all?'Show only recent questions':'Show earlier questions'}</button>}
      {!shown.length&&!app.pending&&<Empty icon={MessageSquareText} title={trusted?'Ask about your fleet':'Chat is paused'}
        body={!trusted?'Review the pool file on Home before sending a message.':ready?
          'One of your agents answers. It knows how your jobs went, who can work now and what is left of each limit.':'Choose which of your agents may answer.'}/>}
      {shown.filter(t=>t.id!==app.pending?.id).map(t=><Reply app={app} key={t.id} turn={t}/>)}
      {app.pending&&<Growing app={app} key={app.pending.id} grew={follow}/>}
    </div>
    {trusted&&<div className="composeArea">
      {ready&&!app.sending&&!input&&prompts.length>0&&!app.history.turns[0]?.steps?.length&&<div className="suggestions">{prompts.map(t=><button key={t} onClick={()=>{setInput(t);box.current?.focus()}}>{t}</button>)}</div>}
      {ready&&shown.length>0&&<label className="inlineCheck"><input type="checkbox" checked={includeContext} onChange={e=>setContext(e.target.checked)}/>Include up to 4 recent questions and answers{app.history.turns.some(t=>t.focus)&&' (excludes message reviews)'}</label>}
      {asked.gone&&<p className="caption">{asked.gone} is no longer offered, so {who?who.m.name+' is selected':'Spool picks'}.</p>}
      {held&&<p className="caption warn">{next[0]} cannot answer now: {held}. <button className="link" onClick={()=>asked.choose()}>Let Spool pick</button></p>}
      {ready&&tag&&<div className="looking"><span title={tag.map}>{tag.says}</span>
        <IconButton text="Remove" icon={X} run={()=>{setDropped(tag.map);drop()}}/></div>}
      {ready?<div className="composer">
        <textarea id="leader-message" ref={box} placeholder={'Message '+recipient+'…'} aria-label={'Message '+recipient} aria-describedby="leader-dictation" rows={3} value={input}
          onPaste={textOnly} onDragOver={textOnly} onDrop={textOnly}
          onFocus={revealComposer}
          readOnly={app.sending} onChange={e=>setInput(e.target.value)} onKeyDown={e=>{
            if(e.key==='Enter'&&!e.shiftKey&&!e.nativeEvent.isComposing){e.preventDefault();void send()}
          }}/>
        <div className="between">
          <button className="whoButton" id="leader-model" title="Who answers" aria-label={'Who answers: '+(who?[who.m.name,manner(who.way)].filter(Boolean).join(', '):'Auto')} aria-haspopup="dialog" aria-expanded={!!picking} aria-keyshortcuts="Meta+J Control+J" onClick={e=>setPicking(e.currentTarget)}>
            {who?<Who mark={who.m.mark} name={who.m.name} way={who.way} size={20}/>:<><Mark size={16}/><b>Auto</b></>}<ChevronDown size={13}/>
          </button>
          <button className="send" aria-label="Send message" onClick={send} disabled={!input.trim()||app.sending}><ArrowUp size={18}/></button>
        </div>
        <p className="caption" id="leader-dictation"><span className="warn" role="status">{fileNotice&&'Files can’t be attached. Paste plain text. '}</span>Use your keyboard’s dictation, then review and send.</p>
        {picking&&<Picker app={app} state={state} asked={asked} near={picking} close={picked}/>}
      </div>:<button className="btn wideButton" onClick={pickRoute}><ListRestart size={16}/>Set up a leader</button>}
      {ready&&<details className="disclosure">
        <summary>{next.length?(who?'Selected: ':'Next eligible: ')+next[0]+'.':'Spool can answer from the map. '+back}{next[1]&&' Fallback: '+next[1]+'.'} {next.length>0&&'Data on your fleet and any notes you share with a team go along. '}<span className="link">Details</span></summary>
        {who&&<p>Nobody else gets it, even if {next[0]} cannot answer.</p>}
        {next.length>1&&<p>If one can’t, the next one gets the same: {next.join(', ')}.</p>}
        {passed.length>0&&<p>Passed over for now. {passed.map(x=>x.name+': '+x.why+'.').join(' ')}</p>}
        {!who&&<p><button className="link" onClick={pickRoute}>Change the order</button></p>}
        <p>Fleet data is how many jobs are in which state, your agents and accounts by name, who can work now, what is left of each limit and what is new in your tools.</p>
        <CarriedNote app={app}/>
        <p>Team sharing may add project notes, pending leader handoffs and a network summary.</p>
        <p>No code, goals, commands, paths or computer names are in it, unless your notes say them.</p></details>}
    </div>}
  </aside>
}
