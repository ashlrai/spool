import { useMemo } from 'react'
import { absolute, count, time } from './model'
import type { Activity } from './types'
import { useWidth } from './ui'

/** The graph measures recorded check results, not jobs, calls, or merged changes.
 * A run with a final status but no dated check mark contributes no invented result. */
function checkBuckets(data:Activity,minutes:number,places:number){
  const through=data.as_of
  const dated=Number.isFinite(through)&&through>0&&through<=8.64e12
  const wanted=dated?through-minutes*60:0
  const from=dated&&Number.isFinite(data.since)&&data.since>0&&data.since<through?Math.max(wanted,data.since):wanted
  const span=dated?(through-from)/places:minutes*60/places
  const buckets=Array.from({length:places},(_,i)=>({from:from+i*span,to:from+(i+1)*span,passed:0,failed:0}))
  let unplaced=0
  for(const run of data.runs)for(const mark of run.marks){
    if(mark.kind!=='passed'&&mark.kind!=='failed')continue
    if(!dated||!Number.isFinite(mark.at)||mark.at<=0||mark.at>through){unplaced++;continue}
    if(mark.at<from)continue
    const bucket=buckets[Math.min(places-1,Math.floor((mark.at-from)/span))]
    bucket[mark.kind]++
  }
  const passed=buckets.reduce((n,b)=>n+b.passed,0),failed=buckets.reduce((n,b)=>n+b.failed,0)
  return {buckets,passed,failed,unplaced,dated,from,partial:from>wanted}
}

export function CheckRail({data,minutes}:{data:Activity;minutes:number}){
  const [ref,width]=useWidth<HTMLDivElement>(600,20)
  const places=width<360?4:width<660?6:12
  const {buckets,passed,failed,unplaced,dated,from,partial}=useMemo(()=>checkBuckets(data,minutes,places),[data,minutes,places])
  const peak=Math.max(1,...buckets.map(b=>Math.max(b.passed,b.failed)))
  return <section className="graphChecks" aria-label="Recorded check results">
    <div className="sectionHead"><h3>Check results</h3><span className="push"/>
      <span className="graphCheckTotal"><i className="passed"/>{count(passed,'pass','passes')}, <i className="failed"/>{count(failed,'failure')}</span></div>
    <div ref={ref}>
      {!!(passed+failed)&&<div className="graphBins" role="list" aria-label="Check results by time" style={{gridTemplateColumns:'repeat('+places+',minmax(0,1fr))'}}>
        {buckets.map(({from,to,passed,failed})=><div className="graphBin" role="listitem" key={from}
          aria-label={absolute(from)+' to '+absolute(to)+': '+count(passed,'pass','passes')+', '+count(failed,'failure')}>
          <div className="graphBars" aria-hidden="true">
            <i className="passed" style={{height:passed?Math.max(3,passed/peak*28):0}}/>
            <i className="failed" style={{height:failed?Math.max(3,failed/peak*28):0}}/>
          </div>
          <span aria-hidden="true" className="graphCounts"><span>{passed}</span><span>{failed}</span></span>
          <time dateTime={new Date(from*1000).toISOString()} aria-hidden="true">{time(from)}</time>
        </div>)}
      </div>}
      {!(passed+failed)&&<p className="caption">No dated check result in this range.</p>}
    </div>
    <p className="caption">{dated?'Recorded through '+absolute(data.as_of)+'. ':'Reading time unknown. '}{partial&&'Reading starts at '+absolute(from)+'. '}{unplaced>0&&count(unplaced,'check result')+' without a usable time. '}These are check records, not merged changes.</p>
  </section>
}
