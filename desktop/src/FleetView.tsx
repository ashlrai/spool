import { Clock3, Gauge, RotateCw, TicketCheck } from 'lucide-react'
import { BenefitStat, NeedAccess } from './Benefit'
import { useLasting } from './lasting'
import { Analytics, type AnalyticsReport } from './Analytics'
import { Compute, type ComputeReport } from './Compute'
import { Connections, type ConnectionReport } from './Connections'
import { Spend } from './Spend'
import { Updates } from './Updates'
import { TimeSpent } from './TimeSpent'
import { Usage } from './Overview'
import { GrokUsage } from './GrokUsage'
import { GrantUsage } from './GrantUsage'
import { MoreOffers } from './Offers'
import { mac, MacAccess, readable } from './MacAccess'
import { absolute, duration, elapsed, percent, views } from './model'
import { Itself } from './Renewal'
import { ResourceName } from './ui'
import type { MoreOffer, Operation, TraceSummary } from './types'
import { useReport, type Report } from './useReport'
import type { App } from './useSpool'
import './fleet-view.css'

type Props={app:App}

function Failure({error}:{error:string}){
  return error?<div className="fleetError" role="alert">{error}</div>:null
}

export function FleetView({app}:Props){
  const [days,setDays]=useLasting('days',7)
  const {page}=app
  const monitoring=!!app.session?.access.monitorCompute
  const counts=page==='analytics'||page==='spend'
  const op:Operation|null=counts?{op:'analytics',days}:page==='compute'||page==='integrations'?{op:page,refresh:false}:null
  const report=useReport<AnalyticsReport|ComputeReport|ConnectionReport>(app,op,
    page==='compute'?10000:counts&&app.snapshot?.queue.consumer_active?12000:0)
  const spent=useReport<TraceSummary>(app,page==='analytics'?{op:'traceSummary',days}:null,app.snapshot?.queue.consumer_active?60000:0)
  if(!app.session?.access.trusted)return <div className="view">
    {page==='updates'&&app.spool?<Itself app={app} spool={app.spool}/>:<h1>{views[page]}</h1>}<NeedAccess app={app}/></div>
  const shared={snapshot:app.snapshot!,busy:report.busy,onWorker:(id:string)=>app.open({type:'agent',id}),onSettings:()=>app.open({type:'access'})}
  return <>
    <Failure error={report.error||spent.error}/>
    {page==='analytics'&&<Analytics {...shared} app={app} data={report.data as AnalyticsReport|null}
      days={days} onDays={setDays} onRefresh={()=>{void report.load({op:'analytics',days});void spent.load({op:'traceSummary',days})}}>
      <TimeSpent app={app} data={spent.data}/></Analytics>}
    {page==='spend'&&<Spend {...shared} data={report.data as AnalyticsReport|null}
      days={days} onDays={setDays} onRefresh={()=>void report.load({op:'analytics',days})}/>}
    {page==='compute'&&<Compute {...shared} app={app} data={report.data as ComputeReport|null}
      monitoring={monitoring} readFailed={!!report.error} onRefresh={()=>void report.load({op:'compute',refresh:true})}
      onCores={cores=>void report.load({op:'compute',refresh:false,cores})}/>}
    {page==='integrations'&&<Connections app={app} {...shared} data={report.data as ConnectionReport|null}
      onUpdates={()=>app.navigate('updates')} onRefresh={()=>void report.load({op:'integrations',refresh:true})}/>}
    {page==='updates'&&<Updates app={app}/>}
  </>
}

type Benefit={observed_at:number;weekly_expires_at:number|null;boost_until:number|null;matched:boolean;holiday_weekly:boolean;
  remaining_bps:number;reset_at:number;source:string;duet:boolean;claim:{status:string;requested_at:number}|null}
type OfferReport=Report&{state:string;native:boolean;supported:boolean;offer:Benefit|null;more:MoreOffer[]}
const states:Record<string,string>={
  unknown:'No reading yet',unmatched:'The numbers do not agree',stale:'Last reading is too old',available:'You have a free reset',ready:'Ready to use',
  submitted:'Used, waiting for the new week',unconfirmed:'Look in Claude',observed:'The week started over',expired:'Has ended',
  confirming:'Checking twice',boost:'A bonus is on',none:'No offer now',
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
  const labels=claim?.status==='observed'?'Claude shows a new week. Spool works with it once its own reading says the same.':
    claim?'Spool asked for the reset once and will not do it again. Look at the balance in Claude.':
    state==='unmatched'?'The usage page and Claude Code show different numbers. Are both signed in to the same account?':
    stale?'Check again to see if the offer still stands.':
    o?.weekly_expires_at&&remaining>0?access.redeemFree?
    'Spool uses it by itself once the week is used up, or in the last hour of the offer.':
    'Use up the week first. Spool does not use the reset by itself.':
    'Spool looks for free resets and bonuses on the usage page of Claude.'
  return <>
    <Failure error={error}/>
    {!!app.snapshot!.windows['claude-week']&&<div className="benefit">
      <div className="benefitTop">
        <h2><ResourceName id="claude">Claude</ResourceName></h2>
        <span className="subtle" role="status">{states[state]??'Look in Claude'}</span>
        <span className="push"/>
        {data?.native&&<button className="btn" disabled={busy||!data.supported}
          onClick={()=>void load({op:'offers',refresh:true,openUsage:true})}>
          <RotateCw size={14} className={busy?'spin':''}/>{busy?'Reading…':'Check offers'}</button>}
      </div>
      {o&&<div className="benefitStats">
        <BenefitStat icon={<TicketCheck size={15}/>} label="Free reset"
          value={claim?'Used':expires?remaining>0?duration(remaining)+' left':'Has ended':'—'}
          note={expires?absolute(expires):'None on offer'}/>
        <BenefitStat icon={<Clock3 size={15}/>} label="Usage bonus"
          value={bonus&&bonus>app.now&&!stale?'Up to 2×':'—'}
          note={bonus?'Ends '+absolute(bonus):'None now'}/>
        <BenefitStat icon={<Gauge size={15}/>} label="Left this week"
          value={stale?'—':percent(o.remaining_bps/100)}
          note={'Read '+elapsed(o.observed_at,app.now).toLowerCase()}/>
      </div>}
      <p>{labels}</p>
      {o?.holiday_weekly&&<p>It starts the week and the five hours over, also for Fable. API credits and Duet stay as they are.</p>}
      {!data?.native&&data&&<p>On this computer Spool’s Chrome extension reads the offer. You can use a free reset in the settings of Claude, under Usage.</p>}
      {data?.native&&<button className="link" onClick={()=>app.open({type:'access'})}>Offer settings</button>}
    </div>}
    {data&&(data.more.length?<MoreOffers app={app} rows={data.more}/>:<p className="secondary">Spool knows no offer for the accounts in this pool.</p>)}
  </>
}

export function UsageView({app}:Props){
  const [chosen,setTab]=useLasting('usage.tab',app.query),{grok,grants}=readable(app)
  // A maker offers something to those who pay it.
  const offered=app.snapshot!.windows['claude-week']||Object.values(app.snapshot!.groups).some(g=>g.billing!=='local')
  const choices=['Allowances',...(offered?['Offers']:[]),...(grok?['Grok']:[]),...(grants?['Grants']:[])]
  // Another page, or the sidebar beside this one, can ask for a tab. That holds until somebody picks one.
  const tab=[app.query,chosen].find(t=>choices.includes(t))??'Allowances'
  return <Usage app={app} show={tab==='Allowances'} showRefresh={tab==='Allowances'}>
    {choices.length>1&&<div className="segmented" role="group" aria-label="Usage views">
      {choices.map(t=><button key={t} aria-pressed={t===tab} onClick={()=>{setTab(t);app.setQuery('')}}>{t}</button>)}
    </div>}
    {tab!=='Allowances'&&(app.session?.access.trusted?<>
      {tab==='Offers'?<Offers app={app}/>:tab==='Grok'?<GrokUsage app={app}/>:<GrantUsage app={app}/>}
      {mac&&<MacAccess app={app}/>}</>:<NeedAccess app={app}/>)}
  </Usage>
}
