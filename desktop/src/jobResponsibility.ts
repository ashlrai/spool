import type { Entry, Job, Snapshot } from './types'

type Evidence = {state:'confirmed';entry:Entry;at:number|null}|{state:'stale'|'missing'|'ambiguous'}

// A job waiting for an answer is not itself an approval receipt. Only a current
// matching Inbox question identifies its requester; the decision owner is not
// a field in either receipt. The 30s bound follows the snapshot polling ceiling.
export function heldQuestion(s:Pick<Snapshot,'as_of'|'inbox'>,job:Pick<Job,'id'|'status'|'reason'>,now:number,error:string):Evidence|null{
  if(job.status!=='held'||job.reason!=='asked')return null
  if(error||!Number.isSafeInteger(s.as_of)||s.as_of<=0||s.as_of>now||now-s.as_of>=30)return {state:'stale'}
  const entries=s.inbox?.entries??[]
  const found=entries.filter(e=>e.kind==='question'&&e.job===job.id&&Number.isSafeInteger(e.waiting)&&e.waiting>0&&!!e.id)
  if(found.length!==1)return {state:found.length?'ambiguous':'missing'}
  if(entries.filter(e=>e.id===found[0].id).length!==1)return {state:'ambiguous'}
  const entry=found[0], at=entry.since
  return {state:'confirmed',entry,at:typeof at==='number'&&Number.isSafeInteger(at)&&at>0&&at<=s.as_of?at:null}
}
