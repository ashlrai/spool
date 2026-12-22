import { useCallback, useEffect, useRef, useState } from 'react'
import { AlertTriangle, BookOpen, ChevronDown, Cpu, Gauge, Link2, Newspaper, RefreshCw, ShieldAlert, Sparkles, Wrench, X, type LucideIcon } from 'lucide-react'
import { absolute, elapsed, soloWriters, workerName } from './model'
import { IconButton, ResourceName, Spin, WorkerMark } from './ui'
import { Phrase } from './Reading'
import type { App } from './useSpool'
import type { Finding, News } from './types'

const kinds:Record<Finding['kind'],[string,LucideIcon,string]>={
  breaking:['Will break',AlertTriangle,'warn'],security:['Security',ShieldAlert,'warn'],limits:['Limits and price',Gauge,'blue'],
  model:['New model',Cpu,'blue'],feature:['New feature',Sparkles,'blue'],fix:['Fixed',Wrench,'good'],
}
const marks:Record<string,string>={'claude-api':'anthropic','openai-api':'openai','gemini-api':'gemini','grok-build':'grok','grok-api':'grok','devin-cli':'devin'}
const mark=(id:string)=>marks[id]??id

/** One preferred reader. Others the policy already names stay behind it. */
export function Reader({app,value,set}:{app:App;value:string[];set:(v:string[])=>void}){
  const workers=app.snapshot?soloWriters(app.snapshot):[]
  const ids=[...new Set([...value,...workers])]
  return <label className="newsReader">Read by<select value={value[0]??''} onChange={e=>set(e.target.value?[e.target.value,...value.filter(v=>v!==e.target.value)]:[])}>
    <option value="">No one, only collect</option>{ids.map(id=><option key={id} value={id}>{workerName(id)}</option>)}</select>
    <small>{value.length?'One call a pass, only when something is new.':'Uses no calls.'}</small></label>
}

function Item({app,f,dismiss}:{app:App;f:Finding;dismiss:()=>void}){
  const [label,Icon,tone]=kinds[f.kind]
  return <li className="newsItem">
    <span className={'newsKind '+tone}><Icon size={15}/></span>
    <div>
      <p className="newsMeta"><ResourceName id={mark(f.source)}>{f.name??f.source}</ResourceName><span>{f.title}</span>
        {!!f.at&&<span title={absolute(f.at)}>{elapsed(f.at,app.now)}</span>}<b className={tone}>{label}</b></p>
      <h3><Phrase app={app} text={f.summary}/></h3><p><Phrase app={app} text={f.advice}/></p>
      {(f.spool||f.job)&&<p className="newsNote">{f.job?'Queued as '+f.job:'Spool itself could adopt this.'}</p>}
    </div>
    <div className="newsActions"><IconButton icon={Link2} text="Copy link to the entry" run={()=>app.copy(f.url)}/>
      <IconButton icon={X} text="Dismiss" run={dismiss}/></div>
  </li>
}

export function WhatsNew({app,locked}:{app:App;locked:boolean}){
  const {call}=app
  const [news,setNews]=useState<News>()
  const [busy,setBusy]=useState<'check'|'read'|''>(''),[error,setError]=useState(''),[said,say]=useState('')
  const [all,setAll]=useState(false)
  const alive=useRef(true)
  const act=useCallback(async(what:typeof busy,work:()=>Promise<News>)=>{
    if(what){setBusy(what);setError('');say('')}
    try{
      const next=await work()
      if(!alive.current)return
      if(next.findings)setNews(next)
      if(next.read)say(next.read.found?'':`${workerName(next.read.by)} read ${next.read.entries} ${next.read.entries===1?'entry':'entries'} and found nothing that affects this factory.`)
      else if(what==='read'&&next.status!=='nothing_new')setError('The reading did not finish. The entries stay unread.')
    }catch(e){if(alive.current)setError(e instanceof Error?e.message:String(e))}
    finally{if(alive.current&&what)setBusy('')}
  },[])
  useEffect(()=>{
    alive.current=true
    void act('',()=>call<News>({op:'news'}))
    return()=>{alive.current=false}
  },[act,call])
  const workers=app.snapshot?soloWriters(app.snapshot):[]
  const readers=[...new Set([...app.leaders,...workers])].slice(0,16)
  const shown=all?news?.findings:news?.findings.slice(0,4)
  const followed=news?.sources.filter(s=>s.read_at)??[]
  const failing=followed.filter(s=>s.failing)
  return <section className="news" aria-label="What’s new">
    <div className="sectionHead"><h2 className="inlineName"><Newspaper size={18}/>What’s new</h2>
      <div className="upActions">
        {!!news?.checked_at&&<span className="secondary" title={absolute(news.checked_at)}>Checked {elapsed(news.checked_at,app.now).toLowerCase()}</span>}
        <button className="btn" disabled={!!busy||locked} onClick={()=>void act('check',()=>call<News>({op:'newsCheck',all:false}))}>
          <RefreshCw size={14} className={busy==='check'?'spin':''}/>{busy==='check'?'Checking…':'Check changelogs'}</button>
      </div></div>
    {error&&<div className="upLine upError" role="alert">{error}</div>}
    {!news?!error&&<Spin text="Reading what’s new…"/>:<>
      {!!news.unread&&<div className="newsUnread" role="status">
        <WorkerMark id={readers[0]} size={26}/>
        <div><b>{news.unread} new {news.unread===1?'entry':'entries'}</b>
          <small>{readers.length?`${workerName(readers[0]!)} can read them and pick out what affects this factory. One call.`:'Enable a worker that can write alone to have them read.'}</small></div>
        <button className="btn primary" disabled={!!busy||locked||!readers.length} onClick={()=>void act('read',()=>call<News>({op:'newsRead',resources:readers}))}>
          {busy==='read'?<Spin text="Reading…"/>:<><BookOpen size={14}/>Read them</>}</button>
      </div>}
      {said&&<div className="upMessage" role="status">{said}</div>}
      {shown?.length?<ul className="newsList">{shown.map(f=><Item key={f.id} app={app} f={f}
        dismiss={()=>void act('',()=>call<News>({op:'newsDismiss',id:f.id}))}/>)}</ul>:
        !news.unread&&!said&&<p className="caption">{news.checked_at?'Nothing upstream needs you.':'Spool can follow the official changelogs of every tool your workers use, and tell you what is worth acting on.'}</p>}
      {news.findings.length>4&&<button className="link" onClick={()=>setAll(!all)}>{all?'Show fewer':`Show all ${news.findings.length}`}</button>}
      {!!followed.length&&<details className="newsSources"><summary><ChevronDown size={14}/>{followed.length} official {followed.length===1?'source':'sources'}
        {!!failing.length&&<span className="warn">{failing.length} unavailable</span>}</summary>
        <ul>{followed.map(s=><li key={s.id}><ResourceName id={mark(s.id)}>{s.name}</ResourceName>
          <span>{s.failing?'Unavailable':s.latest?.title??'No stable release listed'}</span>
          <small>{s.latest?.at?elapsed(s.latest.at,app.now):''}</small>
          {s.url&&<IconButton icon={Link2} text={'Copy link to '+s.name} run={()=>app.copy(s.url!)}/>}</li>)}</ul></details>}
    </>}
  </section>
}
