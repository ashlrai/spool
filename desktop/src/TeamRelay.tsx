import { useRef, useState } from 'react'
import { ArrowRight, CheckCheck, ChevronRight, Inbox } from 'lucide-react'
import { Brand, identityMark } from './brands'
import type { TeamReport } from './Team'
import type { App } from './useSpool'

type Mail=TeamReport['messages'][number]
type Selection={source:string;agent:string;root:string}
type Review=Selection&{text:string;expect:string}
type Receipt=Selection&{id:string;state:'queued'|'existing'}
type Props={
  mail:Mail; text:string; team:TeamReport; app:App
  refresh:()=>Promise<void>; openReply:(mail:Mail)=>void
}

const inbound=/^inbound-[a-f0-9]{48}$/
const relayId=/^relay-[a-f0-9]{48}$/
const digest=/^[a-f0-9]{64}$/

// Only the engine can establish receipt membership. These checks narrow the
// controls to a plausible Slack reply. No text comes from the renderer.
export function TeamRelay({mail,text,team,app,refresh,openReply}:Props){
  const [agent,setAgent]=useState('')
  const [review,setReview]=useState<{expect:string;agent:string;revision:number}|null>(null)
  const [busy,setBusy]=useState(false)
  const [issue,setIssue]=useState('')
  const [notice,setNotice]=useState('')
  const lock=useRef(false)
  const pool=team.pool_sha256
  const root=mail.reply_to
  if(mail.relay){
    const source=team.messages.find(m=>m.id===mail.relay?.source&&m.to==='operator'&&m.reply_to===mail.relay.root)
    return <div className="tmRelay">
      <b><Brand id="slack" size={16}/>Copy of an external Slack reply</b>
      <p className="caption">Untrusted text for review. This copy cannot start a worker.</p>
      {source&&<button className="link" onClick={()=>openReply(source)}>Open original reply <ChevronRight size={14}/></button>}
    </div>
  }
  if(!root||!inbound.test(mail.id)||mail.to!=='operator'||mail.transport!=='slack'||
    !team.share_all||!app.session?.access.trusted||app.snapshot?.pool_sha256!==pool)return null
  const copies=team.messages.filter(m=>m.relay?.source===mail.id&&m.relay.root===root)
  const recipients=team.agents.filter(a=>a.id!=='operator'&&a.id!=='leader'&&a.id!==mail.from&&
    a.channel==='mcp'&&!a.worker&&!copies.some(c=>c.to===a.id))
  const recipient=recipients.find(a=>a.id===agent)
  const reviewed=!!review&&review.agent===agent&&review.revision===team.revision
  const matches=(r:Selection)=>r?.source===mail.id&&r.agent===agent&&r.root===root
  async function handoff(){
    if(!recipient||lock.current)return
    lock.current=true
    setBusy(true);setIssue('');setNotice('')
    const request={op:'busRelay',source:mail.id,poolSha256:pool,agent} as const
    try {
      if(!reviewed||!review){
        const result=await app.call<Review>(request)
        if(!matches(result)||result.text!==text||!digest.test(result.expect))throw Error()
        setReview({expect:result.expect,revision:team.revision,agent})
      }else{
        const result=await app.call<Receipt>({...request,expect:review.expect})
        if(!matches(result)||!relayId.test(result.id)||!['queued','existing'].includes(result.state))throw Error()
        setReview(null);setAgent('')
        setNotice(result.state==='queued'?'Queued locally for '+agent+'.':'Already in the local mailbox for '+agent+'.')
        await refresh()
      }
    }catch{
      setReview(null)
      setIssue(reviewed?'Copy unconfirmed. Check the mailbox before reviewing again.':
        'Could not match this reply and teammate. Reopen the latest message.')
      await refresh()
    }finally{lock.current=false;setBusy(false)}
  }
  return <section className="tmRelay" aria-label="Local Slack handoff">
    <b><Brand id="slack" size={16}/>Share this reply with a teammate</b>
    <p className="caption">Copies only the text above to one local MCP inbox. The agent may share it with its model. No worker runs or Slack posts.</p>
    {copies.map(copy=>{
      const answer=team.messages.find(m=>m.reply_to===copy.id&&m.from===copy.to&&m.to==='operator')
      return <div key={copy.id} className="tmRelayRow">
        <button className="link" onClick={()=>openReply(copy)}><Inbox size={14}/>{copy.to}</button>
        <span className="caption">{copy.acknowledged_at?'Acknowledged':'Queued'}</span>
        {answer&&<button className="link" onClick={()=>openReply(answer)}>Open answer <ChevronRight size={14}/></button>}
      </div>
    })}
    {recipients.length>0?<div className="tmRelayRow">
      <label className="field">MCP teammate<select disabled={busy} value={recipient?.id??''} onChange={e=>{
        setAgent(e.target.value);setReview(null);setIssue('');setNotice('')
      }}>
        <option value="">Choose a mailbox</option>
        {recipients.map(r=><option key={r.id} value={r.id}>{r.id}</option>)}
      </select></label>
      <button className={reviewed?'btn primary':'btn'} disabled={busy||!recipient} onClick={()=>void handoff()}>
        {reviewed?<><CheckCheck size={15}/>Queue local copy</>:<>Review copy <ArrowRight size={14}/></>}
      </button>
    </div>:!copies.length&&<p className="caption">Open Members → MCP setup to add a local mailbox.</p>}
    {reviewed&&recipient&&<b className="tmRelayCheck"><Brand id={identityMark(recipient.provider)??''} size={16}/>Reviewed for {recipient.id} · External text only</b>}
    {review&&!reviewed&&recipient&&<p className="caption" role="status">The team changed. Review the copy again.</p>}
    {issue&&<div className="errorBox" role="alert">{issue}</div>}
    {notice&&<p className="tmNotice" role="status">{notice}</p>}
  </section>
}
