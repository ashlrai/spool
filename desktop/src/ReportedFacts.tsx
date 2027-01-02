import {useEffect,useId,useState} from 'react'
import {blank,blankBalance,describeBalance,previewReport,uniqueIdentity,key,read,summary,write,type Facts,type ReportedBalance} from './reportedAccountFacts'
import type {Account} from './types'
import type {App} from './useSpool'
const changed='spool-reported-facts-changed'
function scope(app:App,a:Account|undefined){
  const s=app.snapshot,ws=app.session
  return app.reportedFactsBound&&ws?.access.trusted&&a&&s?.accounts?
    uniqueIdentity(ws.token,s.pool_sha256,a,s.accounts):''
}
function useFacts(app:App,a:Account|undefined){
  const id=scope(app,a),usable=!!id&&!app.loading&&!app.readError&&!app.barred
  const [saved,setSaved]=useState<{scope:string;k:string;facts:Facts|null;unavailable:boolean}>({scope:'',k:'',facts:null,unavailable:false})
  useEffect(()=>{
    let live=true
    const update=()=>void key(id).then(k=>{
      if(live){let facts:Facts|null=null;if(k)try{facts=read(localStorage,k)}catch{};setSaved({scope:id,k,facts,unavailable:!!id&&!k})}
    }).catch(()=>{if(live)setSaved({scope:id,k:'',facts:null,unavailable:!!id})})
    update();window.addEventListener(changed,update)
    return()=>{live=false;window.removeEventListener(changed,update)}
  },[id])
  const matching=saved.scope===id?saved:{k:'',facts:null,unavailable:false}
  const save=(f:Facts|null)=>{
    if(!usable||!matching.k)return false
    try{if(!write(localStorage,matching.k,f))return false}catch{return false}
    setSaved({scope:id,k:matching.k,facts:f,unavailable:false});window.dispatchEvent(new Event(changed));return true
  }
  return {...matching,usable,save}
}
export function useReportedFacts(app:App,a:Account,used=false){
  const {facts,usable}=useFacts(app,a)
  return {details:usable&&facts?summary(facts):[],balances:usable&&facts?(facts.balances??[]).map(b=>describeBalance(b,app.now,used)):[]}
}
export function ReportedFacts({app}:{app:App}){
  const label=useId(),heading=useId()
  const choices=(app.snapshot?.accounts??[]).map(a=>({a,id:scope(app,a)})).filter(c=>c.id)
  const [selected,setSelected]=useState('')
  const at=choices.findIndex(c=>c.id===selected),a=choices[at]?.a
  useEffect(()=>{if(selected&&at<0&&!app.loading&&!app.readError)setSelected('')},[selected,at,app.loading,app.readError])
  // Keep the complete identity only in state; option values are disposable positions.
  const option=(i:number)=>'account:'+i
  const {k,facts,usable,save,unavailable}=useFacts(app,a)
  return <section aria-labelledby={heading}><h3 id={heading}>Reported account details</h3>
    <p>Optional notes and readings on this computer. They do not change what Spool can use.</p>
    {!app.reportedFactsBound&&app.session?.access.trusted&&<p role="status">Waiting for a fresh pool reading. Reported details are not available yet.</p>}
    <label><span id={label}>Account</span><select aria-labelledby={label} value={at<0?'':option(at)} onChange={e=>setSelected(choices.find((_,i)=>option(i)===e.target.value)?.id??'')}><option value="">Choose an account</option>{choices.map(({a},i)=><option key={i} value={option(i)}>{a.name} ({a.kind})</option>)}</select></label>
    {a&&unavailable&&<p role="status">This computer could not prepare a secure identity for the reported details. Nothing was changed.</p>}
    {a&&k&&<Editor key={k} facts={facts} save={save} usable={usable}/>}
    {a&&k&&['grok','claude-code','claude-duet'].includes(a.mark??'')&&<ReportPreview key={'preview:'+k} account={a} usable={usable} now={app.now}/>}
  </section>
}
function Editor({facts,save,usable}:{facts:Facts|null;save:(f:Facts|null)=>boolean;usable:boolean}){
  const labels=useId()
  const [draft,setDraft]=useState(facts??blank),[notice,setNotice]=useState('')
  const update=<K extends keyof Facts>(field:K,value:Facts[K])=>setDraft(d=>({...d,[field]:value}))
  const balances=draft.balances??[]
  const change=(i:number,patch:Partial<ReportedBalance>)=>update('balances',balances.map((b,n)=>n===i?{...b,...patch}:b))
  return <>{!usable&&<p role="status">Pool reading unavailable. Editing will resume when it returns.</p>}<form onSubmit={e=>{e.preventDefault();if(!usable)return;setNotice(save({...draft,asOf:new Date().toISOString()})?'Saved on this computer.':'Not saved. Check amounts, distinct meter names and observation dates.')}}><fieldset className="reportedFacts" disabled={!usable}>
      <label><span id={labels+'-currency'}>Currency</span><select aria-labelledby={labels+'-currency'} value={draft.currency} onChange={e=>update('currency',e.target.value as Facts['currency'])}>{['USD','EUR','GBP'].map(v=><option key={v}>{v}</option>)}</select></label>
      <label>Monthly plan fee <input value={draft.fee} inputMode="decimal" placeholder="Unknown" onChange={e=>update('fee',e.target.value)}/></label>
      <label>Provider cap <input value={draft.cap} inputMode="decimal" placeholder="Unknown" onChange={e=>update('cap',e.target.value)}/></label>
      <label><span id={labels+'-period'}>Cap period</span><select aria-labelledby={labels+'-period'} value={draft.period} onChange={e=>update('period',e.target.value as Facts['period'])}>{['unknown','daily','weekly','monthly','total'].map(v=><option key={v}>{v}</option>)}</select></label>
      <label><span id={labels+'-enforcement'}>Cap enforcement</span><select aria-labelledby={labels+'-enforcement'} value={draft.enforcement} onChange={e=>update('enforcement',e.target.value as Facts['enforcement'])}>{['unknown','hard','soft'].map(v=><option key={v}>{v}</option>)}</select></label>
      <label><span id={labels+'-state'}>Reported provider state</span><select aria-labelledby={labels+'-state'} value={draft.state} onChange={e=>update('state',e.target.value as Facts['state'])}>{['unknown','enabled','disabled'].map(v=><option key={v}>{v}</option>)}</select></label>
      {balances.map((b,i)=><section key={i} aria-label={'Reported balance '+(i+1)}>
        <label>Meter name <input value={b.meter} maxLength={48} placeholder="Weekly, promotional credit" onChange={e=>change(i,{meter:e.target.value})}/></label>
        <label>Quantity type <select aria-label="Quantity type" value={b.unit} onChange={e=>change(i,{unit:e.target.value as ReportedBalance['unit'],value:''})}><option value="percent_used">Percent used</option><option value="USD_left">USD remaining</option><option value="EUR_left">EUR remaining</option><option value="GBP_left">GBP remaining</option></select></label>
        <label>Quantity <input value={b.value} inputMode="decimal" placeholder="Unknown" onChange={e=>change(i,{value:e.target.value})}/></label>
        <label>Observed at (UTC) <input value={b.observedAt} placeholder="2030-01-01T12:00:00.000Z" onChange={e=>change(i,{observedAt:e.target.value})}/></label>
        <button type="button" className="link" onClick={()=>change(i,{observedAt:new Date().toISOString()})}>Observed just now</button>
        <label>Boundary <select aria-label="Boundary" value={b.boundary} onChange={e=>change(i,{boundary:e.target.value as ReportedBalance['boundary'],date:'',zone:'unknown'})}><option value="unknown">Unknown</option><option value="reset">Reset</option><option value="expiry">Expiry</option></select></label>
        {b.boundary!=='unknown'&&<><label>Boundary date <input type="date" value={b.date} onChange={e=>change(i,{date:e.target.value,zone:'unknown'})}/></label>
          {b.date&&<label>Date timezone <select aria-label="Date timezone" value={b.zone} onChange={e=>change(i,{zone:e.target.value as ReportedBalance['zone']})}><option value="unknown">Unknown</option><option value="UTC">UTC</option></select></label>}</>}
        <button type="button" className="link" onClick={()=>update('balances',balances.filter((_,n)=>n!==i))}>Remove reported balance</button>
      </section>)}
      {balances.length<8&&<button type="button" className="link" onClick={()=>update('balances',[...balances,{...blankBalance}])}>Add reported balance</button>}
      <div><button className="btn" type="submit">Save reported details</button> <button className="link" type="button" onClick={()=>{if(save(null)){setDraft(blank);setNotice('Cleared.')}else setNotice('Could not clear.')}}>Clear</button></div>
    </fieldset></form>
    <p aria-live="polite">{notice}</p>
  </>
}

function ReportPreview({account,usable,now}:{account:Account;usable:boolean;now:number}){
  const [expectedAccount,setExpectedAccount]=useState(''),[expectedWorkspace,setExpectedWorkspace]=useState(''),[text,setText]=useState(''),[requested,setRequested]=useState(false)
  const change=(setter:(s:string)=>void,value:string)=>{setter(value);setRequested(false)}
  // Compute freshness from the receipt time on each render, never from the preview click.
  const report=requested&&usable?previewReport(text,account,expectedAccount,expectedWorkspace,now):null
  return <section aria-label="Preview a provider report">
    <p>Preview supplied JSON for this account only. Match the visible provider account and workspace before previewing. Nothing is saved, verified with the provider or made available to Spool.</p>
    <fieldset className="reportedFacts" disabled={!usable}>
      <label>Expected provider account <input value={expectedAccount} maxLength={120} onChange={e=>change(setExpectedAccount,e.target.value)}/></label>
      <label>Expected provider workspace <input value={expectedWorkspace} maxLength={120} onChange={e=>change(setExpectedWorkspace,e.target.value)}/></label>
      <label>Provider report JSON <textarea value={text} maxLength={16384} onChange={e=>change(setText,e.target.value)}/></label>
      <button type="button" className="btn" onClick={()=>setRequested(true)}>Preview report</button>
    </fieldset>
    {requested&&usable&&(report?<section aria-label="Provider report preview">
      <h4>{report.source}</h4><ul>{report.rows.map((r,i)=><li key={i}>{r}</li>)}</ul>
      {report.missing.length>0&&<p>Not reported: {report.missing.join(', ')}.</p>}
      <p>Not a usable limit or proof of sign-in.</p>
    </section>:<p role="status">Report rejected. Check source, exact account and workspace, meter names and values.</p>)}
  </section>
}
