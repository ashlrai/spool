import {useEffect,useId,useState} from 'react'
import {blank,uniqueIdentity,key,read,summary,write,type Facts} from './reportedAccountFacts'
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
export function useReportedFacts(app:App,a:Account){
  const {facts,usable}=useFacts(app,a)
  return usable&&facts?summary(facts):[]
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
    <p>Optional notes on this computer. They do not change what Spool can use.</p>
    {!app.reportedFactsBound&&app.session?.access.trusted&&<p role="status">Waiting for a fresh pool reading. Reported details are not available yet.</p>}
    <label><span id={label}>Account</span><select aria-labelledby={label} value={at<0?'':option(at)} onChange={e=>setSelected(choices.find((_,i)=>option(i)===e.target.value)?.id??'')}><option value="">Choose an account</option>{choices.map(({a},i)=><option key={i} value={option(i)}>{a.name} ({a.kind})</option>)}</select></label>
    {a&&unavailable&&<p role="status">This computer could not prepare a secure identity for the reported details. Nothing was changed.</p>}
    {a&&k&&<Editor key={k} facts={facts} save={save} usable={usable}/>}
  </section>
}
function Editor({facts,save,usable}:{facts:Facts|null;save:(f:Facts|null)=>boolean;usable:boolean}){
  const labels=useId()
  const [draft,setDraft]=useState(facts??blank),[notice,setNotice]=useState('')
  const update=<K extends keyof Facts>(field:K,value:Facts[K])=>setDraft(d=>({...d,[field]:value}))
  return <>{!usable&&<p role="status">Pool reading unavailable. Editing will resume when it returns.</p>}<form onSubmit={e=>{e.preventDefault();if(!usable)return;setNotice(save({...draft,asOf:new Date().toISOString()})?'Saved on this computer.':'Not saved. Enter a valid decimal amount or leave it blank.')}}><fieldset className="reportedFacts" disabled={!usable}>
      <label><span id={labels+'-currency'}>Currency</span><select aria-labelledby={labels+'-currency'} value={draft.currency} onChange={e=>update('currency',e.target.value as Facts['currency'])}>{['USD','EUR','GBP'].map(v=><option key={v}>{v}</option>)}</select></label>
      <label>Monthly plan fee <input value={draft.fee} inputMode="decimal" placeholder="Unknown" onChange={e=>update('fee',e.target.value)}/></label>
      <label>Provider cap <input value={draft.cap} inputMode="decimal" placeholder="Unknown" onChange={e=>update('cap',e.target.value)}/></label>
      <label><span id={labels+'-period'}>Cap period</span><select aria-labelledby={labels+'-period'} value={draft.period} onChange={e=>update('period',e.target.value as Facts['period'])}>{['unknown','daily','weekly','monthly','total'].map(v=><option key={v}>{v}</option>)}</select></label>
      <label><span id={labels+'-enforcement'}>Cap enforcement</span><select aria-labelledby={labels+'-enforcement'} value={draft.enforcement} onChange={e=>update('enforcement',e.target.value as Facts['enforcement'])}>{['unknown','hard','soft'].map(v=><option key={v}>{v}</option>)}</select></label>
      <label><span id={labels+'-state'}>Reported provider state</span><select aria-labelledby={labels+'-state'} value={draft.state} onChange={e=>update('state',e.target.value as Facts['state'])}>{['unknown','enabled','disabled'].map(v=><option key={v}>{v}</option>)}</select></label>
      <div><button className="btn" type="submit">Save reported details</button> <button className="link" type="button" onClick={()=>{if(save(null)){setDraft(blank);setNotice('Cleared.')}else setNotice('Could not clear.')}}>Clear</button></div>
    </fieldset></form>
    <p aria-live="polite">{notice}</p>
  </>
}
