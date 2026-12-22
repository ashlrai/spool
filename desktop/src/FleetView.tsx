import { lazy, Suspense, useState } from 'react'
import { ArrowRight, CheckCircle2, Clock3, RotateCw, TicketCheck } from 'lucide-react'
import type { AnalyticsReport } from './Analytics'
import type { ComputeReport } from './Compute'
import type { ConnectionReport } from './Connections'
import type { ProviderReport } from './Providers'
import { TimeSpent } from './TimeSpent'
import { Usage } from './Overview'
import { GrokUsage } from './GrokUsage'
import { GrantUsage } from './GrantUsage'
import { MacAccess } from './MacAccess'
import { absolute, duration, elapsed, views } from './model'
import { ResourceName, Spin } from './ui'
import type { Operation, TraceSummary } from './types'
import { useReport, type Report } from './useReport'
import type { App } from './useSpool'
import './fleet-view.css'

const Analytics=lazy(()=>import('./Analytics').then(m=>({default:m.Analytics})))
const Compute=lazy(()=>import('./Compute').then(m=>({default:m.Compute})))
const Connections=lazy(()=>import('./Connections').then(m=>({default:m.Connections})))
const Models=lazy(()=>import('./Models').then(m=>({default:m.Models})))
const Updates=lazy(()=>import('./Updates').then(m=>({default:m.Updates})))
const Providers=lazy(()=>import('./Providers').then(m=>({default:m.Providers})))

type Props={app:App}

function NeedAccess({app}:Props){
  return <div className="reviewAccess"><p>Review this factory to inspect connected resources.</p>
    <button className="link" onClick={()=>app.open({type:'access'})}>Review access <ArrowRight size={15}/></button></div>
}
function Failure({error}:{error:string}){
  return error?<div className="fleetError" role="alert">{error}</div>:null
}

export function FleetView({app}:Props){
  const [days,setDays]=useState(7)
  const {page}=app
  const monitoring=!!app.session?.access.monitorCompute
  const op:Operation|null=page==='analytics'?{op:'analytics',days}:page==='compute'||page==='integrations'?{op:page,refresh:false}:null
  const report=useReport<AnalyticsReport|ComputeReport|ConnectionReport>(app,op,
    page==='compute'&&monitoring?10000:page==='analytics'&&app.snapshot?.queue.consumer_active?12000:0)
  const spent=useReport<TraceSummary>(app,page==='analytics'?{op:'traceSummary',days}:null,app.snapshot?.queue.consumer_active?60000:0)
  if(!app.session?.access.trusted)return <div className="view"><h1>{views[page]}</h1><NeedAccess app={app}/></div>
  const shared={snapshot:app.snapshot!,busy:report.busy,onWorker:(id:string)=>app.open({type:'agent',id}),onSettings:()=>app.open({type:'access'})}
  return <Suspense fallback={<Spin text={'Opening '+views[page]+'…'}/>}>
    <Failure error={report.error||spent.error}/>
    {page==='analytics'&&<Analytics {...shared} data={report.data as AnalyticsReport|null}
      days={days} onDays={setDays} onRefresh={()=>{void report.load({op:'analytics',days});void spent.load({op:'traceSummary',days})}}>
      <TimeSpent app={app} data={spent.data}/></Analytics>}
    {page==='compute'&&<Compute {...shared} app={app} data={report.data as ComputeReport|null}
      monitoring={monitoring} onRefresh={()=>void report.load({op:'compute',refresh:true})}/>}
    {page==='integrations'&&<Connections app={app} {...shared} data={report.data as ConnectionReport|null}
      onUpdates={()=>app.navigate('updates')} onRefresh={()=>void report.load({op:'integrations',refresh:true})}/>}
    {page==='models'&&<Models app={app}/>}
    {page==='updates'&&<Updates app={app}/>}
  </Suspense>
}

type Benefit={observed_at:number;weekly_expires_at:number|null;boost_until:number|null;matched:boolean;holiday_weekly:boolean;
  remaining_bps:number;reset_at:number;source:string;duet:boolean;claim:{status:string;requested_at:number}|null}
type OfferReport=Report&{state:string;native:boolean;supported:boolean;offer:Benefit|null}
const states:Record<string,string>={
  unknown:'No reading',unmatched:'Check account',stale:'Refresh needed',available:'Banked',ready:'Ready',
  submitted:'Awaiting a new balance',unconfirmed:'Review in Claude',observed:'Reset observed',expired:'Expired',
  confirming:'Confirming balance',boost:'Bonus active',none:'No active offer',
}

function Offers({app}:Props){
  const access=app.session!.access
  const {data,error,busy,load}=useReport<OfferReport>(app,{op:'offers',refresh:false},access.monitorOffers?15000:0)
  const o=data?.offer
  const stale=!!o&&app.now-o.observed_at>=900
  const expires=o?.weekly_expires_at
  const bonus=o?.boost_until
  const claim=o?.claim
  const state=stale&&!claim?'stale':data?.state??'unknown'
  const remaining=expires?expires-app.now:0
  const labels=claim?.status==='observed'?'The usage panel shows restored capacity. The ledger checks the new balance separately.':
    claim?'The request was recorded. Spool won’t repeat it. Check the provider’s displayed balance.':
    state==='unmatched'?'The usage panel and CLI must agree on the weekly reset and percentage.':
    stale?'Refresh the usage panel to confirm your offer.':
    o?.weekly_expires_at&&remaining>0?access.redeemFree?
    'Spool will check twice and use this reset at exhaustion or in the final 30 minutes if you have usage to restore.':
    'Use your remaining allowance before resetting. Scheduled redemption is off.':
    'Spool checks the weekly meter and the expiry shown on your account.'
  return <>
    <Failure error={error}/>
    <div className="benefit">
      <div className="benefitTop">
        <h2><ResourceName id="claude">Claude</ResourceName></h2>
        <span className="subtle">{states[state]??'Check usage'}</span>
        <span className="push"/>
        {data?.native&&<button className="btn" disabled={busy||!data.supported}
          onClick={()=>void load({op:'offers',refresh:true,openUsage:true})}>
          <RotateCw size={14} className={busy?'spin':''}/>{busy?'Reading…':'Check offers'}</button>}
      </div>
      <div className="benefitStats">
        <div><span><TicketCheck size={15}/>Weekly reset</span><strong>{claim?states[claim.status]:expires?remaining>0?duration(remaining)+' left':'Expired':'—'}</strong>
          <small>{expires?absolute(expires):'No verified deadline'}</small></div>
        <div><span><Clock3 size={15}/>Usage bonus</span><strong>{bonus&&bonus>app.now&&!stale?'Up to 2×':'—'}</strong>
          <small>{bonus?'Ends '+absolute(bonus):'No current bonus reading'}</small></div>
        <div><span><CheckCircle2 size={15}/>Weekly usage</span><strong>{o&&!stale?(100-o.remaining_bps/100).toLocaleString()+'%':'—'}</strong>
          <small>{o?'Panel checked '+elapsed(o.observed_at,app.now):'Waiting for Usage'}</small></div>
      </div>
      <p>{labels}</p>
      {o?.holiday_weekly&&<p>Weekly and five-hour usage reset together, including eligible Fable usage. API credits and Duet keep their own balances.</p>}
      {!data?.native&&data&&<p>Use the Spool browser reader to sync the displayed offer. Free resets can be used in Claude Settings under Usage.</p>}
      {data?.native&&<button className="link" onClick={()=>app.open({type:'access'})}>Offer settings <ArrowRight size={14}/></button>}
    </div>
  </>
}

function ResourceCatalog({app,onGrok}:Props&{onGrok?:()=>void}){
  const {data,error,busy,load}=useReport<ProviderReport>(app,{op:'providers',refresh:false})
  return <Suspense fallback={<Spin text="Opening resources…"/>}>
    <Failure error={error}/>
    <Providers data={data} snapshot={app.snapshot!} busy={busy} allIn={!!app.session?.access.allIn}
      onRefresh={cloud=>void load({op:'providers',refresh:true,cloud})}
      onWorker={id=>app.open({type:'agent',id})} onSettings={()=>app.open({type:'access'})} onGrok={onGrok} onCopy={app.copy}/>
  </Suspense>
}
export function UsageView({app}:Props){
  const [tab,setTab]=useState('Allowances')
  const canRead=app.session?.access.trusted
  const week=app.snapshot!.windows['claude-week']
  // Custom profiles can map Grok to any observed window.
  const mac=navigator.platform.toLowerCase().includes('mac')
  const grok=mac&&
    (!!app.session?.grokBinding||Object.values(app.snapshot!.windows).some(r=>r.kind==='observed'))
  const choices=['Allowances','Resources',...(week?['Offers']:[]),...(grok?['Grok']:[]),...(mac?['Grants']:[])]
  return <Usage app={app} show={tab==='Allowances'} showRefresh={tab!=='Grok'&&tab!=='Grants'}>
    <div className="usageTabs" role="group" aria-label="Usage views">
      {choices.map(t=><button key={t} aria-pressed={t===tab} onClick={()=>setTab(t)}>{t}</button>)}
    </div>
    {tab!=='Allowances'&&!canRead?<NeedAccess app={app}/>:tab==='Resources'?
      <ResourceCatalog app={app} onGrok={grok?()=>setTab('Grok'):undefined}/>:
      tab==='Offers'?<Offers app={app}/>:tab==='Grok'&&grok?<GrokUsage app={app}/>:
      tab==='Grants'&&mac?<GrantUsage app={app}/>:null}
    {mac&&canRead&&(tab==='Offers'||tab==='Grok'||tab==='Grants')&&<MacAccess app={app}/>}
  </Usage>
}
