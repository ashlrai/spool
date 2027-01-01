import type { ReportedCloud } from './types'

// Keep only closed labels from the owner report, never arbitrary display text.
const model=/^gpt-6(?:\.3-astra|\.2-(?:astra|sol)|\.1-(?:sol|terra)|-(?:astra|sol|luna))(?:-fast)?$/
function validObservers(ids:unknown){
  return ids===undefined||Array.isArray(ids)&&ids.length>0&&ids.length<=16&&new Set(ids).size===ids.length&&
    ids.every(id=>typeof id==='string'&&/^[0-9a-f]{64}$/.test(id))
}
const fields=['requested_model','requested_mode','observed_model','observed_mode'] as const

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
    if(mark!==provider||tool!==expected||source!=='owner_local'||!validObservers(raw.observers)||typeof working!=='boolean'||
      !Number.isSafeInteger(observed_at)||!Number.isSafeInteger(until)||observed_at<=0||observed_at>now||until!==observed_at+120||now>=until){
      rows.set(id,null);continue
    }
    const row:ReportedCloud={id,tool,mark,source,observed_at,until,working}
    const previous=rows.get(id)
    if(rows.has(id)&&(previous===null||previous?.working!==working||previous.observed_at!==observed_at||previous.until!==until)){
      rows.set(id,null);continue
    }
    if(mark==='codex')for(const field of fields){
      const value=raw[field]
      if(typeof value!=='string'||previous&&previous[field]!==value)continue
      if(field.endsWith('_model')?model.test(value):value==='standard'||value==='persistent')row[field]=value
    }
    rows.set(id,row)
  }
  return [...rows.values()].filter((row):row is ReportedCloud=>!!row?.working)
}

function detail(what:string,id?:string,mode?:string){
  const name=id?.replace(/^gpt-/,'GPT-').replace(/-([a-z])/g,(_,letter:string)=>' '+letter.toUpperCase())
  return name||mode?'. '+what+' '+[name,mode&&mode+' mode'].filter(Boolean).join(', '):''
}

export const cloudReportLabel=(row:ReportedCloud)=>row.tool+', owner-local external cloud activity report; provider session unverified'
  +detail('Requested',row.requested_model,row.requested_mode)
  +detail('Owner observed',row.observed_model,row.observed_mode)
