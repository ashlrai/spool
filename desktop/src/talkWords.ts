import type { Account, TalkLine } from './types'

// What the page makes of a talk with a persistent agent. The engine keeps it, sends each message once and says how
// that went: `src/teammates/talk.rs`.

/** Whether a press on its row opens the talk. That needs no look at its work before, so nothing else goes first. */
export const talks=(a:Account)=>!!a.teammate?.talk
/** Who wrote a line, by the name that this person knows. */
export const speaker=(l:TalkLine,agent:string)=>l.by==='you'?'You':l.by==='spool'?'Spool':agent
/** Whether a line went out, in words, and why not. What the agent wrote needs none. While the words of this person are on
 * their way, `sending` keeps that apart from a message of which nobody will ever know. */
export function went(l:TalkLine,sending=false):{says:string;warn?:boolean}|undefined{
  if(l.note)return {says:'Only a note here. Nothing was sent.'}
  if(l.by!=='you'&&l.by!=='spool')return
  if(l.sent)return {says:'Sent'}
  if(l.sent===false)return {says:['Not sent.',l.why].filter(Boolean).join(' '),warn:true}
  return sending?{says:'Sending…'}:{says:'Nobody knows whether it went out. Look there before you write again.',warn:true}
}
/** Whether the words of this person stay in their field after an error. They do as long as they never left this computer.
 * If nobody knows that, they stand in the talk and no longer in the field, where one more press would send them twice. */
export function stays(before:TalkLine[],after:TalkLine[],text:string){
  const own=(l:TalkLine)=>l.by==='you'&&!l.note&&l.text===text.trim(),last=after.filter(own).at(-1)
  return !last||last.sent===false||before.some(l=>own(l)&&l.at===last.at&&l.sent===last.sent)
}

/** Local talk receipts, not a provider presence or delivery check. A sent line never
 * turns into work or an answer; invalid/future times establish neither. */
export function pendingReply(lines:TalkLine[],name:string,now:number){
  let sent=0,reply=0
  for(const l of lines){
    if(l.note||!Number.isSafeInteger(l.at)||l.at<=0||l.at>now)continue
    if(l.by==='you'||l.by==='spool'){
      if(l.sent===true)sent=Math.max(sent,l.at)
    }else if(l.by===name)reply=Math.max(reply,l.at)
  }
  // An equal timestamp cannot establish that the send followed the answer.
  return sent>reply?{sent,reply:reply||null}:undefined
}
