import { useRef, useState } from 'react'
import { ArrowUp, MessageSquareText } from 'lucide-react'
import { workerName, workName } from './model'
import { WorkerMark } from './ui'
import type { TeamReport } from './Team'
import type { App } from './useSpool'

type Mail=TeamReport['messages'][number]
type Props={
  app:App; team:TeamReport; mail:Mail; disabled:boolean; close:()=>void; accepted:(team:TeamReport)=>void
  proof:{revision:number;sha256:string}; route:string[]|null; setRoute:(value:string[]|null)=>void
}

// The engine also checks the live chain, pending queue receipts and the
// actual writer's completion before reserving any capacity.
function canAsk(team:TeamReport,mail:Mail){
  if(mail.acknowledged_at!=null||mail.relay)return false
  const author=team.agents.find(a=>a.id===mail.from)
  if(!author)return false
  const client=author.channel==='mcp'&&!author.worker
  const byId=new Map(team.messages.map(m=>[m.id,m]))
  const parent=mail.reply_to?byId.get(mail.reply_to):undefined
  if(mail.to==='leader'){
    if(mail.from!=='operator'&&!client&&!author.worker)return false
  }else if(mail.to!=='operator'||parent?.from!=='operator'||parent.to!==mail.from||
    !(client||author.worker&&mail.receipt))return false
  const seen=new Set<string>()
  let row=mail
  for(;;){
    if(seen.has(row.id)||row.transport||row.outbound||row.job||row.id.startsWith('inbound-'))return false
    if(row.relay)return client&&mail.to==='operator'
    if(!row.reply_to)return true
    seen.add(row.id)
    const prior=byId.get(row.reply_to)
    if(!prior)return false
    row=prior
  }
}

export function TeamFocus({app,team,mail,proof,disabled,close,route,setRoute,accepted}:Props){
  const [question,setQuestion]=useState('')
  const [revision,setRevision]=useState(proof.revision)
  const [issue,setIssue]=useState('')
  const [busy,setBusy]=useState(false)
  const lock=useRef(false)
  // Keep a single turn identity through a lost response or rejected
  // review. The CLI refuses to rerun a turn already on disk.
  const [turnId]=useState(()=>'lead-'+crypto.randomUUID())
  const known=app.history.turns.some(t=>t.id===turnId&&t.focus?.id===mail.id)
  const eligible=team.share_all&&app.session?.access.trusted&&team.pool_sha256===app.snapshot?.pool_sha256&&
    canAsk(team,mail)&&app.leaders.length>0
  if(!eligible&&!route)return null
  const changed=!!issue||!eligible||revision!==team.revision||!!route&&(route.length!==app.leaders.length||
    route.some((id,n)=>app.leaders[n]!==id))
  const waiting=disabled||app.sending||busy
  const size=new TextEncoder().encode(question.trim()).length
  const ready=!known&&!changed&&!waiting&&size>0&&size<=8192
  const fallback=mail.receipt&&team.agents.find(a=>a.id===mail.from)?.worker!==mail.receipt.writer?mail.receipt.writer:null
  function view(){
    close()
    app.setPanel(true)
  }
  async function review(){
    if(lock.current||waiting)return
    lock.current=true;setBusy(true)
    try{
      const fresh=await app.call<TeamReport>({op:'team'})
      const current=fresh.messages.find(m=>m.id===mail.id)
      if(!fresh.enabled||!fresh.share_all||fresh.pool_sha256!==team.pool_sha256||fresh.revision<team.revision||
        !current||current.from!==mail.from||current.to!==mail.to||current.at!==mail.at||!canAsk(fresh,current))throw Error()
      const body=await app.call<{id:string;pool_sha256:string;sha256:string}>({op:'teamRead',kind:'message',id:mail.id})
      if(body.id!==mail.id||body.pool_sha256!==fresh.pool_sha256||body.sha256!==proof.sha256)throw Error()
      accepted(fresh);setRevision(fresh.revision);setRoute(app.leaders);setIssue('')
    }catch{setIssue('Unable to confirm the same pending message and audience. Check the mailbox.')}
    finally{setBusy(false);lock.current=false}
  }
  async function send(){
    if(!ready||!route||lock.current)return
    lock.current=true
    const focus={id:mail.id,sha256:proof.sha256,revision,poolSha256:team.pool_sha256}
    try{
      if(await app.ask(question.trim(),false,{review:{id:turnId,focus}}))view()
      else setIssue('No confirmed response. Check leader history or review this message again.')
    }finally{lock.current=false}
  }
  if(!route)return <div className="tmRelay">
    <button className="btn" disabled={waiting} onClick={()=>setRoute(app.leaders)}>
      <MessageSquareText size={15}/>Ask leader about this</button>
  </div>
  return <section className="tmRelay tmFocus" aria-label="Ask leader about this message">
    {fallback&&<b><WorkerMark id={fallback} of="model" size={20} work={{}}/>Written by {workName(fallback,{})} after handoff</b>}
    <label className="field">Question for the leader
      <textarea autoFocus maxLength={8192} rows={3} value={question} dir="auto" disabled={waiting||known}
        placeholder="What should we do with this finding?" onChange={e=>setQuestion(e.target.value)}/>
    </label>
    {size>8192&&<small className="bad">Shorten the question to 8,192 bytes.</small>}
    <div className="tmFocusRoute" aria-label="Eligible workers">
      {route.map(id=><span key={id} title={id}><WorkerMark id={id} of="model" size={20}/>{workerName(id)}</span>)}
    </div>
    <p className="caption">The selected workers may receive this message, your question, shared notes and fleet data. Spool omits other messages and chat history. This item stays pending.</p>
    {known?<p role="status">This turn is already in leader history.</p>:
      changed&&<p className="caption warn" role="alert">{issue||'The team or leader route changed. Review the message again.'}</p>}
    <div className="tmRelayRow">
      <button className="btn" disabled={waiting} onClick={()=>setRoute(null)}>Cancel question</button>
      {known?<button className="btn primary" disabled={waiting} onClick={view}>View leader turn</button>:
        changed?<button className="btn primary" disabled={waiting||!eligible} onClick={review}>Review again</button>:
        <button className="btn primary" disabled={!ready} onClick={send}><ArrowUp size={15}/>{app.sending?'Waiting for leader…':'Send to leader'}</button>}
    </div>
  </section>
}
