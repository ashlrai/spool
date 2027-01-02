import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react'
import { flushSync } from 'react-dom'
import { ChevronDown, ChevronRight, ChevronsDownUp, ChevronsUpDown, ChevronUp, Ellipsis, type LucideIcon } from 'lucide-react'
import { creditDollars, creditOf, share, windowContext, observedForecast, forecastPace, uncertainForecast, arranged, drawn, gist, glance, helpFor, lacks, mateAllowance, multiplePlans, mateActive, mateWork, modelHere, modelsOf, reading, appearanceResting, roughly, said, spoken, tightest, mood, type LocalModel } from './accounts'
import { Brand } from './brands'
import { shareNow, value as computeValue } from './Compute'
import { PoolSettings, useSort } from './Customize'
import type { LayoutState } from './layout'
import { count, duration, elapsed, formatNum, jobName, jobsOf, readingValid, staleQueue, workerName, workerState, workName, workOf } from './model'
import { hostIn, hostName, loginOf, ownLogin } from './names'
import { outsideOf } from './Outside'
import { useReportedFacts } from './ReportedFacts'
import { amount } from './Share'
import { bytes } from './Storage'
import { talks } from './talkWords'
import { beside, useTip } from './Tip'
import type { Account, Limit, Snapshot } from './types'
import { RingThread } from './ui'
import type { App } from './useSpool'
import './pool.css'
import './poolReadings.css'

/** An old headline flag is not proof that this window's forecast is confident. */
function forecastWords(s:Snapshot,l:Limit,now:number):string|undefined{
  if(!l.runs_out_at&&!l.lasts_until_reset)return
  const unknown='Forecast unconfirmed.'
  const end=l.resets_at??l.ends_at,r=s.windows[l.id]
  if(l.state!=='current'||end==null||!Number.isSafeInteger(end)||end<=now||!r||!readingValid(r,now)||r.doubt||
    l.runs_out_at!=null&&(!Number.isSafeInteger(l.runs_out_at)||l.runs_out_at<=now||l.runs_out_at>end||l.lasts_until_reset===true))return unknown
  const headline=l.runs_out_at&&l.runs_out_at>now?'At this window’s pace it runs out '+clock(l.runs_out_at,now)+', in '+duration(l.runs_out_at-now)+'.':
    l.lasts_until_reset?'At this window’s pace it lasts until then.':unknown
  // Counted windows retain their own estimate. Only direct observed receipts supply a measured rate/range here.
  if(r.kind!=='observed')return headline
  const f=observedForecast(r,now,l)
  if(!f)return unknown
  return f.sure?headline+' '+forecastPace(f):uncertainForecast(f,!!l.resets_at)
}

/** Without what its group and its mark already say. */
const short=(a:Account)=>a.kind==='Persistent agent'?a.name.replace(/^(Claude|OpenAI) /,''):a.name.replace(/ (subscription|organization)\b/,'')

/** The clock can cross a reset while the next snapshot is still pending. Keep the
 * original account for actions and reports. Its old balance cannot carry over. */
function poolRow(source:Account,now:number){
  const limits=source.limits.map((l):Limit=>{
    if((l.resets_at??l.ends_at??Infinity)>now||!['current','old','used_up'].includes(l.state))return l
    return {...l,state:l.resets_at!=null?'started_over':'ended',percent_left:undefined,units_left:undefined,
      dollars_left:undefined,runs_out_at:undefined,lasts_until_reset:undefined}
  })
  return {...source,source,limits}
}

/** What this factory draws from, always in sight: every account with what is left and when it starts over. */
export function Pool({app,state}:{app:App;state:LayoutState}){
  const {pool}=state.layout,{mini}=state
  const {groups,ids,groupOf,set}=arranged(app,state)
  const [at,setAt]=useState(''),[open,setOpen]=useState(false)
  const root=useRef<HTMLElement>(null),menu=useRef<HTMLDivElement>(null),list=useRef<HTMLDivElement>(null),[more,setMore]=useState({below:0,above:0})
  const {drag,row,place}=useSort(ids,order=>set({order}),groupOf)
  // Folded, the sidebar has no words to open anything with, so nothing is closed there.
  const shut=pool.shut&&!mini,full=pool.full&&!mini,closed=(name:string)=>!mini&&pool.closed.includes(name)
  const listed=ids.filter(id=>!pool.hidden.includes(id)),shown=listed.filter(id=>!closed(groupOf(id)!.name)),stop=shown.includes(at)?at:shown[0]
  const find=(what:string)=>root.current!.querySelector<HTMLElement>(what)!
  useLayoutEffect(()=>{if(menu.current)beside(root.current!,menu.current)})
  useEffect(()=>{
    if(!open)return
    const outside=(e:PointerEvent)=>{if(!(e.target as Element).closest('.poolHead,.poolMenu'))setOpen(false)}
    // Safari leaves a clicked button without focus, so the menu itself would not hear this key.
    const escape=(e:globalThis.KeyboardEvent)=>{if(e.key==='Escape'){e.stopPropagation();setOpen(false);find('.poolHead [aria-expanded]').focus()}}
    window.addEventListener('pointerdown',outside);window.addEventListener('keydown',escape,true)
    return()=>{window.removeEventListener('pointerdown',outside);window.removeEventListener('keydown',escape,true)}
  },[open])
  const {accounts}=app.snapshot??{},rowIds=shown.join()
  // How many rows are not wholly in sight. The line that says so takes room itself, and goes where they would fit without it.
  const count=()=>{
    const el=list.current!,box=el.getBoundingClientRect(),line=root.current!.querySelector('.poolMore')?.clientHeight??0
    const rows=el.scrollHeight>el.clientHeight+line?[...el.querySelectorAll('.account,.poolComputers dt')].map(e=>e.getBoundingClientRect()):[]
    const [below,above]=[rows.filter(r=>r.bottom>box.bottom+2).length,rows.filter(r=>r.top<box.top-2).length]
    setMore(was=>was.below===below&&was.above===above?was:{below,above})
  }
  useLayoutEffect(()=>{
    if(!list.current)return
    count()
    const watch=new ResizeObserver(count)
    watch.observe(list.current)
    // Folded, the pager can give the last row enough room without the list growing.
    if(mini)watch.observe(root.current!)
    return()=>watch.disconnect()
  },[rowIds,mini,shut,full,!accounts,app.computers])
  // An older engine has no list.
  if(!accounts)return null
  const numbers=(rows:Account[])=>rows.map(tightest).filter(l=>l?.percent_left!=null)
  const visible=groups.map(g=>({name:g.name,rows:g.accounts.filter(a=>listed.includes(a.id)).map(a=>poolRow(a,app.now))})).filter(g=>g.rows.length)
  // All groups share the columns, so only the first one with numbers names them, and one where they mean something else.
  const top=visible.find(g=>!closed(g.name)&&numbers(g.rows).length),fact=shut?gist(visible.flatMap(g=>g.rows),app.now,pool.used):undefined
  // The button that was pressed can be gone then, so the next one takes its place for the keyboard.
  const resize=(to:Partial<LayoutState['layout']['pool']>)=>{flushSync(()=>{setOpen(false);set(to)});find('.poolStep,.poolFact').focus()}
  const step=(says:string,to:Parameters<typeof resize>[0],Icon:LucideIcon)=><button className="iconButton poolStep" aria-label={says} title={says} onClick={()=>resize(to)}><Icon size={16}/></button>
  function keys(e:KeyboardEvent){
    const i=shown.indexOf(stop),to=({ArrowDown:i+1,ArrowUp:i-1,Home:0,End:shown.length-1} as Record<string,number>)[e.key]
    if(to===undefined||!(e.target as Element).matches('.account'))return
    e.preventDefault()
    const next=shown[to]
    if(!next)return
    if(e.altKey)place(stop,next)
    else find(`[data-account="${CSS.escape(next)}"]`).focus()
  }
  return <section className={'pool'+(shut?' shut':'')} aria-label="Resource pool" ref={root}>
    <header className="poolHead">{shut?
      <h2><button className="poolFact" aria-label={'Open the resource pool'+(fact?'. '+fact.a.name+', '+fact.says:'')} title="Open the resource pool" onClick={()=>resize({shut:false})}>
        {fact&&<AccountMark a={fact.a}/>}<b>{fact?short(fact.a):'Resource pool'}</b>{fact&&<span className={fact.warn?'warn':undefined}>{fact.says}</span>}<ChevronsUpDown size={14}/></button></h2>:<>
      {!mini&&<h2>Resource pool</h2>}
      {!mini&&!full&&step('Show every limit',{full:true},ChevronsUpDown)}
      {!mini&&step(full?'One line for each account':'Close the resource pool',full?{full:false}:{shut:true},ChevronsDownUp)}
      <button className={'iconButton'+(open?' active':'')} aria-label="Arrange the resource pool" title="Arrange the resource pool" aria-expanded={open}
        onClick={()=>setOpen(!open)}><Ellipsis size={17}/></button></>}</header>
    {open&&<div className="poolMenu customizeBody" role="group" aria-label="Arrange the resource pool" ref={menu}><PoolSettings app={app} state={state}/></div>}
    {!shut&&<div className="poolList" onKeyDown={keys} onScroll={count} ref={list}>{visible.map(g=>{
      const {name,rows}=g,known=numbers(rows),ends=known.length>0&&known.every(l=>l!.ends_at),agents=rows.every(a=>a.kind==='Persistent agent'),away=closed(name),fact=away?gist(rows,app.now,pool.used):undefined
      const agentNumbers=agents&&(known.length>0||rows.some(a=>mateAllowance(a,accounts,pool.used,app.now)?.number?.endsWith('%')))
      return <section key={name} aria-label={name}>
        {!mini&&<h3><button aria-expanded={!away} onClick={()=>set({closed:away?pool.closed.filter(n=>n!==name):[...pool.closed,name]})}>{name}<ChevronRight size={12}/></button>
          {away?<span className={fact?.warn?'warn':undefined}>{fact?.warn?fact.says:rows.length}</span>:agents?agentNumbers&&<><span/><span>{pool.used?'used':'left'}</span></>:(g===top||ends)&&<><span>{pool.used?'used':'left'}</span><span>{ends?'ends':'resets'}</span></>}</h3>}
        {!away&&rows.map(a=><div key={a.id} className={drag===a.id?'moving':undefined} {...row(a.id)}>
          <Row app={app} a={a} mini={mini} full={full} used={pool.used} quiet={open||drag!==null} stop={a.id===stop} onStop={()=>setAt(a.id)}/></div>)}
      </section>})}
      {!listed.length&&!mini&&<p>{ids.length?'All accounts are hidden.':<>No account is connected yet. <button className="link" onClick={()=>app.navigate('integrations')}>Connect one</button></>}</p>}
      {!mini&&<PoolComputers app={app}/>}
    </div>}
    {/* Account arrows and the Compute link take the keyboard there. */}
    {!shut&&more.below+more.above>0&&<button className="poolMore" tabIndex={-1} onClick={()=>list.current!.scrollBy(0,(more.below?1:-1)*list.current!.clientHeight)}>
      {more.below?<ChevronDown size={14}/>:<ChevronUp size={14}/>}{mini?more.below||more.above:more.below?more.below+' more below':more.above+' more above'}</button>}
  </section>
}

/** Use the bundled blossom on blue only for the API account, never for a ChatGPT plan or model. */
function AccountMark({a,size=16}:{a:Account;size?:number}){
  const mark=<Brand id={a.mark??'local'} size={size}/>
  return a.mark==='openai'&&['Organization','API credit','API key'].includes(a.kind)?<span className="apiMark">{mark}</span>:mark
}

function PoolComputers({app}:{app:App}){
  const report=app.computers,now=Math.floor(Date.now()/1000)
  if(report===null)return <p>Computer readings unavailable. <button className="link" onClick={()=>app.navigate('compute')}>Open Compute</button></p>
  const hosts=Object.entries(report?.machines??{}).sort(([a],[b])=>a==='local'?-1:b==='local'?1:a.localeCompare(b))
  if(!report||!hosts.length)return null
  return <section className="poolComputers" aria-label="Computer readings">
    <button className="link" aria-label="Open Compute" onClick={()=>app.navigate('compute')}>Compute</button>
    <span title="CPU threads">CPU</span><span title="CPU busy">Busy</span><span title="Installed RAM">RAM</span>
    {hosts.map(([id,m],i)=>{
      // Show only simple aliases. Addresses and connection strings stay out of the rail.
      const name=id==='local'?'Here':/^[a-z][a-z0-9_-]*$/i.test(id)?id:'Remote '+(i+1)
      const s=m.sample,status=app.readError?'Read failed':m.scan_failed?'Check failed':!s?'Not read':
        s.observed_at>now||report.as_of>now?'Clock ahead':null
      const age=s&&s.observed_at<=now?'Read '+elapsed(s.observed_at,now).toLowerCase():undefined
      const busy=computeValue(s,'cpu'),ram=bytes(s?.ram_total_bytes)
      return <dl key={id}><dt title={age}>{name}</dt>
        {status||!s?<dd className="unreadComputer">{status}</dd>:<>
          <dd title="CPU threads">{s.cpu_threads??'—'}</dd>
          {/* No page reads the computers all the time. How busy one is changes by then, and what is built in does not. */}
          {shareNow(m,report.as_of,now,false)?<><dd title={s.cpu_busy_bps==null?'CPU busy unknown':'CPU busy'}>{busy}</dd>
            <dd title={'Installed RAM, '+(s.ram_available_bytes==null?'available memory unknown':bytes(s.ram_available_bytes)+' available')}>{ram}</dd></>:<>
            <dd title="Age of the last reading">{roughly(now-s.observed_at)+' ago'}</dd><dd title="Installed RAM">{ram}</dd></>}
        </>}
      </dl>
    })}
  </section>
}

const messagesBlocked=(a:Account)=>a.teammate?.closed===true
const messagesBlockedWords='Last reported Messages check was blocked in one launcher. Retry from Inbox to check this launcher, or use GitHub without Messages.'

function Row({app,a,mini,full,used,quiet,stop,onStop}:{app:App;a:ReturnType<typeof poolRow>;mini:boolean;full:boolean;used:boolean;quiet:boolean;stop:boolean;onStop:()=>void}){
  const {now}=app,s=app.snapshot!,l=tightest(a),mate=a.teammate,help=helpFor(a),threads=drawn(a),allowance=mateAllowance(a,s.accounts,used,now)
  const busy=a.groups.reduce((n,id)=>n+(s.groups[id]?.active??0),0),{known,word,number,time}=glance(a,now,used,busy,allowance),wait=lacks(a),models=modelsOf(s,a),here=modelHere(a,models)
  // Everything is the usual case, so the row names a share or leftovers only.
  const part=a.may_use&&a.may_use.how!=='all'?amount(a.may_use):undefined
  const own=a.kind==='Subscription'?outsideOf(app,a.id):null,context=part||own
  // With room for them, each limit has a line of its own, and the first line says how long all of it lasts.
  const lines=full?a.limits:[],out=Math.min(...a.limits.map(l=>!l.only_for&&l.runs_out_at||Infinity)),sign=full&&mate?.seen_at?(mate.seen??'Seen')+', '+roughly(now-mate.seen_at)+' ago':''
  const {details:facts,balances:reported}=useReportedFacts(app,a.source,used)
  const balanceRows=full?reported:reported.slice(0,2)
  const on=useTip(()=><AccountTip s={s} a={a} now={now} used={used} queueCurrent={!staleQueue(s,app.readError)} outside={own?.tip} facts={[...facts,...reported.map(b=>b.detail)]}/>,quiet)
  const open=()=>help?help[2](app,a.source):talks(a)?app.requireTrust()&&app.open({type:'talk',id:a.id}):mate?.url?app.copy(mate.url):/^(Organization|API credit)$/.test(a.kind)&&creditOf(a)?app.requireTrust()&&app.open({type:'credit',account:a.source}):a.limits.length?app.navigate('usage'):a.workers.length===1?app.open({type:'agent',id:a.workers[0]}):app.navigate('agents')
  return <button className={'account'+(appearanceResting(a,now)?' resting':'')+(lines.length||sign||reported.length?' full':threads.length?'':' plain')+(context&&!mini?' part':'')+(mate?' mate '+mate.state:allowance?' mate':'')} data-thread={a.mark??''} data-account={a.id} aria-label={spoken(a,now,used,allowance)+(models.length?', uses '+models.map(m=>m.words).join(' and '):'')+(part?', '+part:'')+(own?'. '+own.words+(own.agents?', '+count(own.agents,'agent'):''):'')+(messagesBlocked(a)?'. '+messagesBlockedWords:'')+(reported.length?'. '+reported.map(b=>b.detail).join(' '):'')+(help?'. '+help[1]:talks(a)?'. Open the talk with it':mate?.url?'. Copy the link to that':'')}
    aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown" tabIndex={stop?0:-1} onClick={open} {...on} onFocus={onStop}>
    {mini?<Ring a={a}/>:<>{messagesBlocked(a)?<span className="messagesCheckMark"><AccountMark a={a}/><em aria-hidden="true">!</em></span>:<AccountMark a={a}/>}<b className={known?undefined:'wide'}>{here?.name??short(a)}</b>
      {lines.length&&!mate?(wait||out<Infinity)&&<em className={wait?'help':'warn'}>{wait?.[0]??'out in '+roughly(out-now)}</em>:<>
        {known&&<small className={wait?'help':undefined}>{known}</small>}
        {word||here&&!number?<em className={wait?'help':undefined}>{word||here!.word}</em>:<><span className={'share'+(l?.runs_out_at?' warn':'')} aria-hidden={number==='∞'||undefined}>{number}</span>{!mate&&!allowance&&<time>{time}</time>}</>}</>}
      {context&&<small className="may">{part&&<span>{part}</span>}{own&&<span>{own.words}{own.agents>0&&' '+own.agents}</span>}</small>}
      {lines.length>0?lines.map(l=><Line key={l.id} l={l} now={now} used={used}/>):threads.length>0&&<span className="threads">{threads.map(l=><Strand key={l.id} l={l}/>)}</span>}
      {sign&&<span className="sign">{sign}</span>}
      {balanceRows.flatMap(b=>[<span key={b.meter+'-amount'} className="sign" title={b.detail}>{b.short}</span>,<span key={b.meter+'-date'} className="sign" title={b.detail}>{b.meter}</span>,<span key={b.meter+'-boundary'} className="sign" title={b.detail}>{b.boundary}</span>])}
      {reported.length>balanceRows.length&&<span className="sign" title="Open the account tooltip for every reported balance">{reported.length-balanceRows.length} more reported</span>}</>}
  </button>
}

/** One limit with its name. The one that a person set for Spool says so in the tooltip. */
function Line({l,now,used}:{l:Limit;now:number;used:boolean}){
  const {word,number,time}=reading(l,now,used)
  return <span className={'line '+l.state}><span>{l.id==='own'?'Your limit':l.name.replace(/ credit$/,'')}</span>{word?<em>{word}</em>:<><span className={l.runs_out_at?'warn':undefined}>{number}</span><time>{time}</time></>}<Strand l={l}/></span>
}

/** The thread of a limit is its meter. It has the color of whatever says `data-thread` around it. */
function Strand({l}:{l:Limit}){
  return <span className={'strand '+l.state+(l.percent_left==null?' none':'')} aria-hidden="true">{!!l.percent_left&&<i style={{'--left':l.percent_left} as CSSProperties}/>}</span>
}

/** Folded, the same thread goes around the mark. */
function Ring({a}:{a:Account}){
  const [l,second]=drawn(a)
  return <span className={'ring '+(l?.state??'')}>{l&&<RingThread left={l.percent_left} second={second?.percent_left}/>}
    <AccountMark a={a}/>{(a.state==='signed_out'||a.teammate?.state==='waits'||messagesBlocked(a))&&<em aria-hidden="true">!</em>}</span>
}

/** "Friday 6:00 PM", or "at 6:00 PM" where that is today. */
function clock(at:number,now:number){
  const day=new Date(at*1000),hours=day.toLocaleTimeString([],{hour:'numeric',minute:'2-digit'})
  if(day.toDateString()===new Date(now*1000).toDateString())return 'at '+hours
  return Math.abs(at-now)<6*86400?day.toLocaleDateString('en-US',{weekday:'long'})+' '+hours:day.toLocaleDateString('en-US',{month:'long',day:'numeric'})+', '+hours
}
const tidy=(text:string)=>text.replace(/'/g,'’')

/** What says that a persistent agent is there. Its words and titles are those of others, so they are only text. */
function Signs({a,now}:{a:Account;now:number}){
  const {state,seen,seen_at,asks,open,failed}=a.teammate!,word=mood(a,now)!
  return <><p className={state==='waits'?'warn':undefined}>{word[0].toUpperCase()+word.slice(1)}{asks&&': “'+tidy(asks)+'”'}. {seen_at&&(seen??'Seen')+' '+(now-seen_at<60?'just now':roughly(now-seen_at)+' ago')+'. '}
    {failed&&'GitHub did not answer the last time.'}</p>
    {messagesBlocked(a)&&<p className="warn">{messagesBlockedWords}</p>}
    {a.fix==='refresh'&&mateActive(a,now)&&<p>{mateWork(a,now)}.</p>}
    {open.length>0&&<ul>{open.slice(0,4).map(o=><li key={o.url}><b>#{o.number}</b> {o.title}</li>)}{open.length>4&&<li>and {open.length-4} more</li>}</ul>}</>
}

/** A recorded expectation at the UTC boundary adds nothing to today's balance. */
function expectedCredit(l:Limit,now:number){
  const {next_at:at,next_dollars:amount}=l
  if(l.state!=='current'||!l.monthly||!at||at!==l.ends_at||at<=now||!Number.isSafeInteger(at))return
  if(amount==null||amount<.01||!Number.isFinite(amount))return
  const day=new Date(at*1000)
  if(!Number.isFinite(day.getTime()))return
  return 'A separate $'+formatNum(amount)+' credit is expected on '+day.toLocaleDateString('en-US',{month:'long',day:'numeric',year:'numeric',timeZone:'UTC'})+' (UTC). '
}

/** What a local model takes, beside the number that stands with its name. */
const takes=({disk,memory}:Pick<LocalModel,'disk'|'memory'>)=>[memory!=null?bytes(memory)+' of memory while it runs.':disk!=null&&'How much memory it takes is not known.',
  disk==null&&'What it takes on the disk'+(memory==null?' and in memory':'')+' is not known. A shift looks for that.'].filter(Boolean).join(' ')

/** All there is to know about an account. There is nothing in it to click. */
export function AccountTip({s,a,now,used,queueCurrent,outside,facts=[]}:{s:Snapshot;a:Account;now:number;used:boolean;queueCurrent:boolean;outside?:ReactNode;facts?:string[]}){
  const first=s.workers[a.workers[0]],own=first&&ownLogin(first),login=own??(first&&loginOf(first.provider,first.peer))
  // What holds for all limits is said once.
  const same=<K extends 'read_at'|'help'>(key:K)=>a.limits.every(l=>l[key]===a.limits[0][key])?a.limits[0]?.[key]:undefined
  const read=(at:number)=>'Read '+(now-at<60?'just now':roughly(now-at)+' ago')+'. ',at=same('read_at'),help=same('help')
  const jobs=a.workers.flatMap(id=>jobsOf(s,id).map(job=>[workName(id,workOf(job,id)),jobName(job.id)]))
  // Those that do nothing now, by the reason.
  const idle=new Map<string,string[]>()
  for(const id of a.workers)if(s.workers[id]&&!jobsOf(s,id).length){
    const state=workerState(s,id,s.workers[id]).toLowerCase()
    idle.set(state,[...idle.get(state)??[],workerName(id)])
  }
  const separate=multiplePlans(a,s.accounts),others=separate?[]:s.accounts?.filter(o=>o.uses===a.id)??[],allowance=mateAllowance(a,s.accounts,used,now),models=modelsOf(s,a)
  // Where nobody saw any of them yet, that is said once.
  const sized=models.some(m=>m.disk!=null||m.memory!=null)
  return <div className="accountTip" data-thread={a.mark??''}>
    <header><AccountMark a={a} size={20}/><span><b>{a.name}</b>
      <small>{a.kind}{a.maker&&a.maker!==a.name&&' from '+a.maker}{a.tool&&a.tool!==a.name&&', through '+a.tool}</small></span></header>
    {a.state==='signed_out'&&<p className="warn">It needs a sign-in.{login&&' Run '+login+' on '+hostIn(hostName(own?null:first.peer))+'.'}</p>}
    {a.paused_until&&<p className="warn">A call was refused. Spool uses it again {clock(a.paused_until,now)}, in {duration(a.paused_until-now)}.</p>}
    {a.may_use?.says&&<p>{tidy(a.may_use.says)}</p>}
    {outside}
    {facts.length>0&&<section>{facts.map(f=><p key={f}>{f}</p>)}</section>}
    {a.teammate&&<Signs a={a} now={now}/>}
    {models.map(m=><section key={m.id}>
      <h4>{m.words}{m.disk!=null&&<b>{bytes(m.disk)} on the disk</b>}</h4>
      {sized&&<p>{takes(m)}</p>}
    </section>)}
    {models.length>0&&!sized&&<p>{takes({})}</p>}
    {a.limits.map(l=>{
      const end=l.resets_at??l.ends_at,over=l.state==='ended'||l.state==='started_over',context=windowContext(s,l.id,now)
      const pace=context?.skipForecast?undefined:forecastWords(s,l,now)
      const duet=l.id==='duet-day'||l.id==='duet-week',validDollar=duet&&['current','old','used_up'].includes(l.state)&&typeof l.read_at==='number'&&Number.isFinite(l.read_at)&&l.read_at>0&&l.read_at<=now&&(!end||end>now)&&!!creditDollars(l,used)
      const amount=duet&&!validDollar?said({...l,dollars:undefined,dollars_left:undefined},used):said(l,used)
      return <section key={l.id} className={l.state}>
        <h4>{l.name}<b className={l.state==='used_up'?'warn':undefined}>{duet&&validDollar&&l.state==='old'?'Last known ':''}{amount}</b></h4>
        <Strand l={l}/>
        <p>{l.units_left!=null&&formatNum(l.units_left)+' of '+formatNum(l.units??0)+' units are left. '}
          {end&&(l.state==='blocked'?'Opens again ':l.resets_at?over?'Reset ':'Resets ':over?'Ended ':'Ends ')+clock(end,now)+(over?'. ':', in '+duration(end-now)+'. ')}
          {l.state==='started_over'&&'Current limit unknown. '}
          {l.dollars!=null&&(!duet||validDollar)&&'It was $'+formatNum(l.dollars)+' at first. '}
          {(a.kind==='Organization'||a.kind==='API credit')&&expectedCredit(l,now)}
          {duet&&!validDollar&&'Dollar amount unconfirmed. '}
          {duet&&validDollar&&l.state==='used_up'&&creditDollars(l,used)+(l.percent_left!=null?' ('+share({...l,dollars:undefined,dollars_left:undefined},used)+')':'')+(used?' used. ':' left. ')}
          {context&&<span className={context.blocked?'warn':undefined}>{context.detail} </span>}
          {pace&&<span className={l.runs_out_at?'warn':undefined}>{pace} </span>}
          {l.only_for&&'Only for '+l.only_for.map(workerName).join(', ')+'. '}
          {l.note&&tidy(l.note)+' '}{!at&&l.read_at&&read(l.read_at)}{!help&&l.help&&tidy(l.help)}</p>
      </section>})}
    {(at||help)&&<p>{at&&read(at)}{help&&tidy(help)}</p>}
    {a.free_reset&&<p>There is a free reset. It can be used until {clock(a.free_reset.use_by,now).replace(/^at /,'')}.</p>}
    {(jobs.length>0||idle.size>0||others.length>0)&&<ul>
      {jobs.length>0&&!queueCurrent&&<li>Last queue reading. Current activity unknown.</li>}
      {jobs.slice(0,4).map(([name,job])=><li key={name+job}><b>{name}</b> {queueCurrent?'works on':'was on'} {job}</li>)}
      {jobs.length>4&&<li>and {jobs.length-4} more</li>}
      {[...idle].map(([state,names])=><li key={state}><b>{names.join(', ')}</b> {state}</li>)}
      {others.map(o=><li key={o.id}><b>{o.name}</b> draws from it too</li>)}</ul>}
    {allowance&&<p>{allowance.says.replace(/^./,c=>c.toUpperCase())}.</p>}
    {/* What its models take stands above, so only the time is left to say. */}
    {separate&&<p>Separate subscription accounts. These readings do not establish a persistent agent's account.</p>}
    {[a.note,a.cost?.jobs&&(models.length?'A job keeps it busy for about '+duration(a.cost.seconds_per_job??0)+', from '+count(a.cost.jobs,'job')+'.':a.cost.says),separate?null:a.about].map(text=>text&&<p key={text}>{tidy(text)}</p>)}
  </div>
}
