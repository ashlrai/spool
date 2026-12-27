import type { ReportedCloud } from './types'

/** The owner reports these observations; neither the session nor its provider is authenticated.
 * Reject malformed receipts, and never merge this separate identity namespace with queue jobs. */
export function reportedCloudWorking(input:unknown,now:number):ReportedCloud[]{
  if(!Array.isArray(input)||input.length>128)return []
  const rows=new Map<string,ReportedCloud|null>()
  for(const raw of input){
    if(!raw||typeof raw!=='object')continue
    const {id,tool,mark,source,observed_at,until,working}=raw
    if(typeof id!=='string'||!(/^(devin|codex):[0-9a-f]{64}$/).test(id))continue
    const provider=id.split(':')[0],expected=provider==='devin'?'Devin':'Codex'
    if(mark!==provider||tool!==expected||source!=='owner_local'||typeof working!=='boolean'||
      !Number.isSafeInteger(observed_at)||!Number.isSafeInteger(until)||observed_at<=0||observed_at>now||until!==observed_at+120||now>=until){
      rows.set(id,null);continue
    }
    const row:ReportedCloud={id,tool,mark,source,observed_at,until,working}
    const previous=rows.get(id)
    if(rows.has(id)&&(previous===null||previous?.working!==working||previous.observed_at!==observed_at||previous.until!==until)){
      rows.set(id,null);continue
    }
    rows.set(id,row)
  }
  return [...rows.values()].filter((row):row is ReportedCloud=>!!row?.working)
}
export const cloudReportLabel=(row:ReportedCloud)=>row.tool+', owner-local external cloud activity report; provider session unverified'
