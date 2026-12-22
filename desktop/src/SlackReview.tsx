import {useEffect, useRef, useState} from 'react'
import {CheckCheck, LockKeyhole, Send, X} from 'lucide-react'
import {Brand} from './brands'
import {IconButton, Spin, openDialog} from './ui'
import type {App} from './useSpool'
import type {BusReport} from './Bus'

type Item = BusReport['deliveries'][number]
type Review = {
  state:'review'; id:string; agent:string; workspace:string; target:string; submitted:boolean
  expect:string; text:string; thread?:string|null; thread_root?:string|null; sender?:string|null; issue?:string|null
  workspace_name?:string; sender_name?:string; channel_name?:string
}
type Result = Review | {state:string}
export type OpenReview = {pool:string; item:Item; result:Promise<Result>}
type Props = {app:App; initial:OpenReview; stale:boolean; close:()=>void; refresh:()=>void}

const timestamp=/^[1-9][0-9]{9}\.[0-9]{6}$/
const encoder=new TextEncoder()
function Identity({title,id,label,prefix=''}:{title:string;id:string;label?:string;prefix?:string}){
  const show=!!label&&/^[\p{L}\p{N} _.-]{1,80}$/u.test(label)
  return <div><dt>{title}</dt><dd>{show&&<b>{prefix}{label}</b>}<span>{id}</span></dd></div>
}

function matches(result:Result,item:Item):result is Review{
  if(result?.state!=='review'||!('expect' in result))return false
  return result.id===item.id && result.agent===item.agent && result.submitted===(item.state==='submitted') &&
    !!result.text && typeof result.text==='string' && /^[a-f0-9]{64}$/.test(result.expect) &&
    /^T[A-Z0-9]{7,23}$/.test(result.workspace) && /^[CG][A-Z0-9]{7,23}$/.test(result.target) &&
    (item.thread_root!=null?result.thread_root===item.thread_root&&timestamp.test(result.thread??''):
      result.thread_root==null&&result.thread==null)
}

function problem(code?:string|null){
  switch(code){
    case 'missing_oauth':return 'Slack is disconnected. Set SPOOL_SLACK_TOKEN outside Spool and restart the desktop app.'
    case 'invalid_auth':case 'token_revoked':return 'Slack rejected the connection. Renew access outside Spool.'
    case 'missing_scope':case 'not_in_channel':case 'channel_not_approved':return 'The connected Slack account lacks access to this channel.'
    case 'different_workspace':case 'different_sender':case 'unknown_sender':return 'Check the Slack workspace and the original sending account.'
    case 'clock_mismatch':return 'Slack’s time could not be confirmed. Check automatic time sync on this computer before reviewing again.'
    case 'sender_unbound':return 'The original bridge must verify this receipt. This attempt has no saved Slack sender.'
    case 'rate_limited':case 'ratelimited':return 'Slack is limiting requests. Check the local receipt before reviewing again.'
    case 'message_too_long':return 'Slack drafts can contain up to 4,000 characters and 4,096 UTF-8 bytes. Save a shorter reply from the original thread.'
    case 'preview_changed':case 'pool_changed':case 'local_hold':return 'The local record changed. Close this review and refresh Network.'
    case 'different_sender_or_time':case 'invalid_receipt':case 'changed_body':return 'Slack did not confirm the original sender, destination, timestamp and message.'
    case 'busy':return 'Another Slack request is running.'
    default:return 'Spool could not verify this Slack request.'
  }
}

// The event that opens this dialog performs a single preview. Effects, renders
// and network polling can never submit, repeat or reconcile a message.
export function SlackReview({app,initial,stale,close,refresh}:Props){
  const dialog=useRef<HTMLDialogElement>(null)
  const consumed=useRef(false)
  const [response,setResponse]=useState<Result|null>(null)
  const [stamp,setStamp]=useState('')
  const [busy,setBusy]=useState(false)
  const [outcome,setOutcome]=useState('')
  const {pool,item,result}=initial
  useEffect(()=>{
    const shut=openDialog(dialog.current!)
    let current=true
    void result.then(value=>{if(current)setResponse(value??{state:'unavailable'})})
    return ()=>{current=false;shut()}
  },[result])
  const review=response&&matches(response,item)?response:null
  const pending=item.state==='submitted'
  const oversized=review&&!pending&&(Array.from(review.text).length>4000||encoder.encode(review.text).length>4096)
  const issue=review?.issue||(oversized?'message_too_long':
    !/^([UW])[A-Z0-9]{7,23}$/.test(review?.sender??'')?'unknown_sender':null)
  const allowed=!busy&&!stale&&!outcome&&review&&!issue&&(!pending||timestamp.test(stamp))
  function dismiss(){if(!busy)close()}
  async function submit(){
    if(!allowed||consumed.current||!review?.sender)return
    consumed.current=true
    setBusy(true)
    try{
      const answer=await app.call<{state:string}>({op:'slackConfirm',poolSha256:pool,id:item.id,
        sender:review.sender,expect:review.expect,...(pending?{timestamp:stamp}:{})})
      setOutcome(answer?.state||'unavailable')
    }catch{setOutcome('unavailable')}
    finally{setBusy(false);refresh()}
  }
  const title=pending?'Verify a Slack receipt':item.thread_root?'Review Slack reply':'Review Slack post'
  return <dialog ref={dialog} className="bsReview" aria-label={title} onKeyDown={e=>e.stopPropagation()}
    onCancel={e=>{e.preventDefault();dismiss()}}>
    <div className="modalContent">
      <div className="modalTitle"><h2><Brand id="slack" size={24}/>{title}</h2>
        <IconButton icon={X} text="Close Slack review" disabled={busy} run={dismiss}/></div>
      <div className="body">
        {outcome==='delivered'?<p role="status" className="good"><CheckCheck size={16}/> Slack delivery verified. The local receipt is saved.</p>:
          outcome==='cancelled'?<p role="status">Cancelled. No message sent.</p>:
          outcome?<div role="alert" className="errorBox">{problem(outcome)} Refresh Network and check the delivery before taking any further action. Spool will not resend.</div>:
          stale&&!busy?<p role="alert" className="errorBox">This review is out of date. Close it and check Network again.</p>:
          !response?<Spin text="Checking the message and Slack account…"/>:
          !review?<div role="alert" className="errorBox">{problem(response.state)}</div>:<>
            <dl>
              <Identity title="Workspace" label={review.workspace_name} id={review.workspace}/>
              <Identity title="Channel" label={review.channel_name} prefix="#" id={review.target}/>
              <Identity title="Sender" label={issue?undefined:review.sender_name} id={issue?'Unconfirmed':review.sender!}/>
              <Identity title="Destination" label={review.thread?'Thread reply':undefined} id={review.thread??'New channel post'}/>
            </dl>
            <div className="bsMessage"><strong>{pending?'Submitted message':'Exact message'}</strong>
              <pre dir="auto">{review.text}</pre></div>
            {issue?<p role="alert" className="hint">{problem(issue)}</p>:pending?
              <label className="field">Slack message timestamp
                <input value={stamp} onChange={e=>setStamp(e.target.value)} placeholder="1711111111.000123"
                  maxLength={17} spellCheck={false} autoComplete="off" disabled={busy}/>
                <span className="caption">Use the exact timestamp of the existing message. This reads Slack and never posts.</span>
              </label>:
              <p className="caption"><LockKeyhole size={13}/> Verify the sender and channel. Spool will ask you to confirm before posting to Slack.</p>}
          </>}
      </div>
      <div className="modalActions">
        <button className="btn" disabled={busy} onClick={dismiss}>{outcome?'Done':'Close'}</button>
        {review&&!outcome&&!issue&&<button className="btn primary" disabled={!allowed} onClick={()=>void submit()}>
          {pending?<CheckCheck size={15}/>:<Send size={15}/>}{busy?'Checking…':pending?'Verify existing message':'Continue to confirmation'}
        </button>}
      </div>
    </div>
  </dialog>
}
