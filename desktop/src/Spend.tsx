import { useState, type ReactNode } from 'react'
import { ChartNoAxesCombined } from 'lucide-react'
import { barsOf, range, ReportPage, type AnalyticsReport, type ReportProps } from './Analytics'
import { Bars } from './Bars'
import { Brand } from './brands'
import { count, formatNum, percent, pretty, usd } from './model'
import type { ActivityCall } from './types'
import { Empty, MetricBar, useMore } from './ui'
import './spend.css'

const kinds = {included_micro_usd:['about ',', included in your plans'],credit_micro_usd:['about ',' from credits'],paid_micro_usd:['',' paid with keys']} as const
/** What nobody told is missing. The money of a job that passed and what was lost are at API prices, whoever paid. */
type Row = Partial<Record<keyof typeof kinds|'tokens'|'finished'|'unpriced_calls'|'from_cache_bps'|'lost_micro_usd'|
  'per_finished_micro_usd'|'per_finished_added_lines'|'per_finished_removed_lines',number>> & {calls?:number}
type Model = Row & {model:string; effort?:string|null; fast?:boolean|null; name?:string|null; mark?:string|null}
export type Spending = {
  total:Row; accounts:Record<string,Row>; models:Model[]; jobs:Record<string,Row>; unpriced:Record<string,Row>
  per_landed_change:Row|null; days:(Row&{day_start:number})[]|null
}
const paid = Object.keys(kinds) as (keyof typeof kinds)[]
/** At API prices, whoever paid. Nobody sends a bill for work on your own computer, and it still takes memory, power and time. */
const own = (r:Row)=>!r.unpriced_calls&&!paid.some(k=>r[k])
const cost = (r:Row)=>paid.some(k=>r[k])?paid.reduce((n,k)=>n+(r[k]??0),0):null
export const short = (n:number)=>n<100_000?formatNum(n):n.toLocaleString('en-US',{notation:'compact',maximumFractionDigits:1})
const lines = (r:Row)=>r.per_finished_added_lines==null?null:'+'+formatNum(r.per_finished_added_lines)+' −'+formatNum(r.per_finished_removed_lines??0)

/** An estimate and money that was paid are never one number. The largest comes first. */
const phrases = (r:Row)=>paid.filter(k=>r[k]).sort((a,b)=>r[b]!-r[a]!).map(k=>kinds[k][0]+usd(r[k]!)+kinds[k][1])
/** What some calls took, such as "22,300 tokens, about $0.42, included in your plans". It was more if one of them has no price. */
export function spent(calls:Pick<ActivityCall,'end'|'tokens'|'micro_usd'|'billing'>[]){
  const row:Row={}, tokens=calls.reduce((n,c)=>n+(c.tokens??0),0)
  for(const {billing,micro_usd} of calls){
    const kind=billing==='api'?'paid_micro_usd':billing==='credit'?'credit_micro_usd':'included_micro_usd'
    row[kind]=(row[kind]??0)+(micro_usd??0)
  }
  const all=phrases(row).join(' and '), more=calls.some(c=>c.end&&c.micro_usd==null&&c.billing!=='local')
  return [tokens&&short(tokens)+' tokens',all&&more?'at least '+all.replace(/about /g,''):all].filter(Boolean).join(', ')
}
function answer(s:Spending,when:string){
  const {total}=s, [first,...rest]=phrases(total)
  if(first)return [first[0].toUpperCase()+first.slice(1),'For the work of '+when+(total.included_micro_usd||total.credit_micro_usd?', at API prices.':'.')+(rest.length?' Also '+rest.join(' and ')+'.':'')]
  if(own(total))return [(total.tokens?short(total.tokens)+' tokens':'All')+' on your own computers','For the work of '+when+'. No bill comes for it, but it takes memory, power and time.']
  return [total.tokens?short(total.tokens)+' tokens, without a price':'Nobody told what it cost','For the work of '+when+'.']
}

function Answer({spend,when}:{spend:Spending;when:string}){
  const [lead,more]=answer(spend,when), {total,per_landed_change:landed}=spend
  const facts=[['Each job that passed',total.per_finished_micro_usd,usd],['Each change that landed',landed&&cost(landed),usd],
    ['Input from the cache',total.from_cache_bps,(n:number)=>percent(Math.round(n/100))]] as const
  const known=facts.filter(([,n])=>n!=null)
  return <><p className="lead">{lead}</p><p>{more}</p>
    {known.length>0&&<div className="summary">{known.map(([name,n,show])=><p key={name}><span>{name}</span><b>{show(n!)}</b></p>)}</div>}</>
}

function Days({report,spend}:{report:AnalyticsReport;spend:Spending}){
  const {total}=spend, all=cost(total), lost=total.lost_micro_usd??0, told=new Map(spend.days?.map(d=>[d.day_start,d]))
  if(told.size<2)return null
  const sum=(days:Row[],of:(r:Row)=>number|null|undefined)=>days.reduce((n,d)=>n+(of(d)??0),0)
  return <section><div className="sectionHead"><h2>Day by day</h2></div>
    {!!all&&<p className="caption">{lost?percent(Math.round(lost*100/all))+' went into calls that brought nothing: no answer, one of no use, or a change that failed its check.':'Every call with a price brought something.'}</p>}
    {all?<Bars name="Cost over time" format={n=>usd(n*1e6).replace('.00','')} bars={barsOf(report.trend.map(d=>told.get(d.day_start)??{day_start:d.day_start}),days=>{
      const rest=sum(days,r=>r.lost_micro_usd), value=sum(days,cost)-rest
      return {value:value/1e6,rest:rest/1e6,says:[usd(value)+' brought something',usd(rest)+' for nothing']}
    })}/>:<Bars name="Tokens over time" format={short} bars={barsOf(report.trend.map(d=>told.get(d.day_start)??{day_start:d.day_start}),days=>{
      const value=sum(days,r=>r.tokens)
      return {value,says:[short(value)+' tokens']}
    })}/>}
  </section>
}

const tables = {models:'Models',accounts:'Accounts',jobs:'Jobs'}
function Where({spend,snapshot}:{spend:Spending}&Pick<ReportProps,'snapshot'>){
  const [by,setBy]=useState<keyof typeof tables>('models'), [shown,more]=useMore(12,50,by)
  const all:[string,ReactNode,Row][]=by==='models'?spend.models.map(m=>[[m.model,m.effort,m.fast].join(),<span className="inlineName" title={m.name?m.name+' ('+m.model+')':m.model}><Brand id={m.mark??m.model} size={19}/><span>{m.name??m.model}</span></span>,m])
    :Object.entries(spend[by]).map(([id,r])=>{
      const account=by==='accounts'?snapshot.accounts?.find(a=>a.groups.includes(id)):undefined
      return [id,by==='jobs'?pretty(id):<span className="inlineName" title={account?.name??id}><Brand id={account?.mark??id} size={19}/><span>{account?.name??id}</span></span>,r]
    })
  // Without any price, the tokens say who used the most.
  const priced=!!cost(spend.total), size=(r:Row)=>(priced?cost(r):r.tokens)??-1, show=priced?usd:short
  const rows=all.sort(([,,a],[,,b])=>size(b)-size(a)||(b.tokens??0)-(a.tokens??0)), most=Math.max(1,...rows.map(([,,r])=>size(r)))
  const cells:[string,(r:Row)=>ReactNode][]=[['Passed',r=>formatNum(r.finished??0)],
    ...priced?[['Cost of each',r=>r.per_finished_micro_usd==null?null:usd(r.per_finished_micro_usd)],['For nothing',r=>cost(r)==null?null:usd(r.lost_micro_usd??0)]] as [string,(r:Row)=>ReactNode][]:[],
    ['Lines of each',lines]]
  return <section><div className="sectionHead"><h2>Where it goes</h2>
      <div className="segmented" role="group" aria-label="Split by">{(Object.keys(tables) as (keyof typeof tables)[]).map(k=>
        <button type="button" key={k} aria-pressed={by===k} onClick={()=>setBy(k)}>{tables[k]}</button>)}</div></div>
    {priced&&<p className="caption">The cost of each job that passed includes the tries that failed. {by==='models'&&'A model that only helped has no jobs.'}</p>}
    <div className="tableWrap"><table className="spendRows" aria-label={tables[by]}>
      <thead><tr><th scope="col">{tables[by].slice(0,-1)}</th><th scope="col">{priced?'Cost':'Tokens'}</th>{cells.map(([name])=><th scope="col" key={name}>{name}</th>)}</tr></thead>
      <tbody>{rows.slice(0,shown).map(([id,name,r])=><tr key={id}><td>{name}</td>
        <td><div className="barCell"><MetricBar value={Math.max(0,size(r))*100/most}/><b>{size(r)>=0?show(size(r)):own(r)?'Local':'—'}</b></div></td>
        {cells.map(([name,of])=><td key={name}>{of(r)??'—'}</td>)}</tr>)}</tbody></table></div>
    {more(rows.length)}
  </section>
}

export function Spend(page:ReportProps){
  return <ReportPage {...page} name="Spend" head={r=>r?.spend?.total.calls?<Answer spend={r.spend} when={range(r)}/>:null}>
    {r=>{
      const spend=r.spend, total=spend?.total
      if(!spend||!total?.calls)return <Empty icon={ChartNoAxesCombined} title="No agent worked in this period" body="Choose a longer period or add a job."/>
      const why=Object.entries(spend.unpriced).sort(([,a],[,b])=>b.unpriced_calls!-a.unpriced_calls!)
      return <>
        <Days report={r} spend={spend} key={r.days}/>
        <Where spend={spend} snapshot={page.snapshot}/>
        {!!total.unpriced_calls&&<p className="caption">{formatNum(total.unpriced_calls)} of {count(total.calls,'call')} {total.unpriced_calls===1?'has':'have'} no price and {total.unpriced_calls===1?'is':'are'} in no average. {why.slice(0,3).map(([text,r])=>text.slice(0,-1)+' ('+formatNum(r.unpriced_calls!)+').').join(' ')}</p>}
      </>
    }}
  </ReportPage>
}
