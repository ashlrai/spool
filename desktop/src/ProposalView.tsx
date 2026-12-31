import { useEffect, useRef, useState, type ReactNode } from 'react'
import { Archive, Bot, CheckCheck, Copy, Download, FileDiff, FileUp, FolderOpen, Plus, RefreshCw, ShieldCheck } from 'lucide-react'
import { Brand, identityMark } from './brands'
import { absolute, elapsed, formatNum, pretty } from './model'
import { CheckRow, Dot, Empty, IconButton, Spin, useMore } from './ui'
import { DialogFrame } from './dialog'
import { useReport } from './useReport'
import type { App } from './useSpool'
import type { TeamReport } from './Team'
import type { Operation } from './types'
import {
  ProposalFiles, ProposalReview, Transfer, agentId, digest, reviewable, validId, validPacket, validReview, validRow,
  type Checked, type Packet, type Review, type Row,
} from './ProposalReview'

type List={pool_sha256:string;proposals:Row[]}
type Saved={bytes:number;sha256:string}
type Offer={pool_sha256:string;offer_sha256:string;request:Packet}
type Panel={kind:'choose'}|{kind:'offer';offer:Offer}|{kind:'packet';row:Row;packet:Packet}|
  {kind:'review';row:Row;review:Review}|{kind:'close';row:Row}
const titles={choose:'New proposal',offer:'Review shared files',packet:'Proposal packet',review:'Review code proposal',close:'Close proposal?'}
const sameRequest=(row:Row,p:Packet|Row)=>validRow(row)&&row.id===p.id&&row.agent===p.agent&&row.request_sha256===p.request_sha256
const source=(s:Row['source'])=>s==='mcp'?'MCP':s==='file'?'Response file':''

export function ProposalView({app,team}:{app:App;team:TeamReport}){
  const poolSha256=team.pool_sha256
  const listing={op:'proposalList' as const,poolSha256}
  const {data,error,busy,load}=useReport<List>(app,listing)
  const [panel,setPanel]=useState<Panel|null>(null)
  const [agent,setAgent]=useState('')
  const [id,setId]=useState('')
  const [confirmed,setConfirmed]=useState(false)
  const [working,setWorking]=useState(false)
  const [notice,setNotice]=useState('')
  const [issue,setIssue]=useState<ReactNode>('')
  const [refused,setRefused]=useState<{of:Row;why:string}|null>(null)
  const [manual,setManual]=useState('')
  const [saveStatus,setSaveStatus]=useState<'cancelled'|'unconfirmed'|number|null>(null)
  const selection=useRef<HTMLTextAreaElement>(null)
  const [shown,more]=useMore(40)
  const box=useRef<HTMLDialogElement>(null)
  const lock=useRef(false)
  const mounted=useRef(true)
  const attempted=useRef(new Map<string,'held'|'refreshRequested'>())
  const agents=team.agents.filter(a=>agentId(a.id))
  const member=(name:string)=>agents.find(a=>a.id===name)
  const rows=data?.proposals
  const ready=!!rows&&Array.isArray(rows)&&rows.every(validRow)&&new Set(rows.map(r=>r.id)).size===rows.length&&!error
  const available=validId(id)&&!!member(agent)&&!rows?.some(r=>r.id===id)
  const blocked=working||busy||app.pendingOp||!ready
  const item=panel&&'row' in panel?panel.row:null
  const stale=!!item&&(!busy&&!rows?.some(r=>r.id===item.id&&r.close_sha256===item.close_sha256)||
    panel?.kind!=='close'&&!member(item.agent))||panel?.kind==='offer'&&!member(panel.offer.request.agent)
  const disabled=blocked||stale
  useEffect(()=>{
    mounted.current=true
    return ()=>{mounted.current=false}
  },[])
  useEffect(()=>{
    if(manual){selection.current?.focus();selection.current?.select()}
  },[manual])

  function show(next:Panel|null,message=''){
    setPanel(next);setConfirmed(false);setIssue('');setNotice(message);setManual('');setSaveStatus(null)
  }
  function refresh(){
    if(busy||lock.current)return
    show(null);setRefused(null)
    // Only a user-requested refresh can lead to another approval. The
    // automatic status read after a lost response keeps the review held.
    for(const pin of attempted.current.keys())attempted.current.set(pin,'refreshRequested')
    void load(listing)
  }
  async function run(action:()=>Promise<void>){
    if(disabled||lock.current)return
    lock.current=true;setWorking(true);setNotice('');setIssue('');setRefused(null);setManual('');setSaveStatus(null)
    try{await action()}
    catch{
      if(!mounted.current)return
      show(null)
      setIssue('Result unconfirmed. Check the latest proposal status before continuing. No action was retried.')
      await load(listing)
    }finally{lock.current=false;setWorking(false)}
  }
  async function told<T>(of:Row,op:Operation){
    try{return await app.call<T>(op)}catch(e){setRefused({of,why:e instanceof Error?e.message:String(e)});throw e}
  }
  async function choose(){
    if(!available)return
    const offer=await app.call<Offer|null>({op:'chooseProposal',poolSha256,id,agent})
    if(offer===null)return
    if(offer.pool_sha256!==poolSha256||!digest(offer.offer_sha256)||!validPacket(offer.request,id,agent))throw Error()
    show({kind:'offer',offer})
  }
  async function share(offer:Offer){
    if(!confirmed)return
    const packet=offer.request
    const row=await app.call<Row>({op:'shareProposal',poolSha256,id:packet.id,agent:packet.agent,offerSha256:offer.offer_sha256})
    if(!sameRequest(row,packet)||row.status!=='offered')throw Error()
    show({kind:'packet',row,packet},'Shared locally. No message was sent.')
    await load(listing)
  }
  async function open(row:Row){
    const {id,agent}=row
    if(row.status==='offered'){
      const packet=await app.call<Packet>({op:'proposalRequest',poolSha256,id,agent})
      if(!validPacket(packet,id,agent)||packet.request_sha256!==row.request_sha256)throw Error()
      show({kind:'packet',row,packet})
    }else if(reviewable(row)){
      const review=await app.call<Review>({op:'reviewProposal',poolSha256,id})
      if(!await validReview(review,row,poolSha256))throw Error()
      // Both the fresh listing and the newly opened review must still be
      // submitted. A durable checking claim can never enter this branch.
      if(review.status==='submitted'&&attempted.current.get(review.review_sha256)==='refreshRequested'){
        attempted.current.delete(review.review_sha256)
      }
      show({kind:'review',row,review})
    }
  }
  async function receive(row:Row){
    const result=await told<Row|null>(row,{op:'importProposal',poolSha256,id:row.id,agent:row.agent,requestSha256:row.request_sha256})
    if(result===null)return
    if(!sameRequest(result,row)||result.status!=='submitted'||result.source!=='file')throw Error()
    show(null,'Response imported. Review the diff before running any checks.')
    await load(listing)
  }
  async function verify(row:Row,r:Review){
    if(!confirmed||r.status!=='submitted'||attempted.current.has(r.review_sha256))return
    // A lost response cannot authorize another execution of the same review.
    attempted.current.set(r.review_sha256,'held')
    const result=await told<Checked>(row,{op:'verifyProposal',poolSha256,id:r.id,reviewSha256:r.review_sha256})
    if(!sameRequest(result,row)||result.submission_sha256!==r.submission_sha256||result.source!==r.source||
      !['verified','failed'].includes(result.status))throw Error()
    if(result.status==='verified')show(null,'Checks passed. Reopen the review to save or copy the verified patch.')
    else{
      show(null)
      // No later reading says this again.
      setIssue(<>Verification failed. {result.why} Close the proposal before you start another.{result.output&&<pre>{result.output}</pre>}</>)
    }
    await load(listing)
  }
  async function copy(text:string,message:string){
    if(!mounted.current)return
    if(await app.copy(text))setNotice(message)
    else setManual(text)
  }
  async function copyPatch(r:Review){
    if(r.status!=='verified')return
    const result=await app.call<{id:string;patch:string;patch_sha256:string}>({
      op:'proposalPatch',poolSha256,id:r.id,reviewSha256:r.review_sha256})
    if(result.id!==r.id||result.patch_sha256!==r.patch_sha256||result.patch!==r.patch)throw Error()
    await copy(result.patch,'Verified patch copied.')
  }
  async function save(file:Packet|Review){
    const patch='patch' in file
    if(patch&&file.status!=='verified')return
    try{
      const result=await app.call<Saved|null>(patch?
        {op:'saveProposalPatch',poolSha256,id:file.id,reviewSha256:file.review_sha256}:
        {op:'saveProposalPacket',poolSha256,id:file.id,agent:file.agent,requestSha256:file.request_sha256})
      if(!mounted.current)return
      if(result===null){setSaveStatus('cancelled');return}
      // Packet receipts hash the exported JSON, independently of the request
      // identity. For a patch we also have the exact reviewed UTF-8 bytes.
      if(!Number.isSafeInteger(result.bytes)||result.bytes<=0||!digest(result.sha256)||
        patch&&(result.sha256!==file.patch_sha256||result.bytes!==new TextEncoder().encode(file.patch).length))throw Error()
      setSaveStatus(result.bytes)
    }catch{
      if(mounted.current)setSaveStatus('unconfirmed')
    }
  }
  async function close(row:Row){
    const result=await app.call<Row>({op:'closeProposal',poolSha256,id:row.id,closeSha256:row.close_sha256})
    if(!sameRequest(result,row)||result.status!=='closed')throw Error()
    show(null,'Proposal closed.')
    await load(listing)
  }

  // While the proposal is as it was, no check of it has run. So the words are Spool's own and say why.
  const why=refused&&!busy&&rows?.some(r=>r.id===refused.of.id&&r.close_sha256===refused.of.close_sha256)?refused.why:''
  const says=issue&&why?<>{refused!.of.status==='offered'?'The response was not imported:':<>{issue} Spool says:</>} {why}</>:issue
  const alert=issue||error||data&&!ready
  const feedback=alert?<div role="alert" className="errorBox">{says||'Proposal metadata unavailable. Refresh to try again.'}</div>:
    notice?<p role="status" className="tmNotice"><CheckCheck size={15}/>{notice}</p>:null
  const review=panel?.kind==='review'?panel.review:null
  const mayVerify=review?.status==='submitted'&&!attempted.current.has(review.review_sha256)
  const packet=panel?.kind==='offer'?panel.offer.request:panel?.kind==='packet'?panel.packet:null
  const exportable=panel?.kind==='packet'?panel.packet:review?.status==='verified'?review:null
  const saveButton=exportable&&<button className={review?'btn primary':'btn'} disabled={disabled}
    onClick={e=>{if(e.detail<2)void run(()=>save(exportable))}}>
    <Download size={14}/>{review?'Save verified patch':'Save packet'}</button>
  return <section className="proposals" aria-label="Code proposals">
    <div className="filterRow">
      <span className="push"/>
      <IconButton icon={RefreshCw} text="Refresh proposals" busy={busy} disabled={working} run={refresh}/>
      <button className="btn" disabled={blocked||!agents.length}
        onClick={()=>{setId('');setAgent(agents.length===1?agents[0].id:'');show({kind:'choose'})}}><Plus size={15}/>New proposal</button>
    </div>
    {!panel&&feedback}
    {!agents.length&&<p className="hint">To share code, add an agent with MCP setup under Members.</p>}
    {busy&&!data?<Spin text="Reading proposal metadata…"/>:ready&&(!rows.length?
      <Empty icon={FileDiff} title="No proposals yet" body="Choose a trusted mission to preview the goal, files and allowed edits. Nothing is sent automatically."/>:
      <div className="tmList">
        {rows.slice(0,shown).map(row=>{
          const a=member(row.agent)
          const mark=identityMark(a?.provider,a?.worker)??(a?.channel==='mcp'?'mcp':null)
          return <div className="proposalRow" key={row.id}>
            <div className="tmTitle">
              <b title={row.id}>{row.id}</b>
              <span className="tmIdentity">{mark?<Brand id={mark} size={20}/>:<Bot size={16}/>}<span>{row.agent}</span></span>
            </div>
            <div className="tmTitle">
              <span className={'status '+(row.status==='verified'?'good':row.status==='failed'?'bad':row.status==='submitted'?'blue':'')}>
                <Dot tone={row.status==='closed'?'dim':''}/>{pretty(row.status)}</span>
              <small title={absolute(row.created_at)}>{row.source&&source(row.source)+', '}{elapsed(row.created_at,app.now)}</small>
            </div>
            <div className="tmControls">
              {(row.status==='offered'||reviewable(row))&&<button className="btn" disabled={blocked||!a}
                onClick={()=>void run(()=>open(row))}>{row.status==='offered'?'Open packet':'Review diff'}</button>}
              {row.status!=='closed'&&<IconButton icon={Archive} text={'Close proposal '+row.id} disabled={blocked}
                run={()=>show({kind:'close',row})}/>}
            </div>
          </div>
        })}
      </div>)}
    {ready&&more(rows.length)}
    {ready&&rows.some(row=>row.status==='checking')&&<p className="caption">Refresh to see whether checks finished. If a check was interrupted, close the proposal and use a new ID.</p>}
    {panel&&<DialogFrame box={box} dialogKey={panel.kind} label={titles[panel.kind]} className={'tmDialog proposalDialog'+(packet||review?' wide':'')}
      close={()=>show(null)} closeText="Dismiss proposal" disabled={working} title={titles[panel.kind]}>
        <div className="body">
          {feedback}
          {stale?<p role="alert" className="errorBox">The proposal or recipient changed. Dismiss and refresh this list.</p>:<>
            {manual&&<label className="field">Clipboard unavailable. Copy the selected text manually.
              <textarea ref={selection} readOnly spellCheck={false} rows={5} value={manual}
                aria-label={review?'Verified patch for manual copy':'Packet JSON for manual copy'}/></label>}
            {panel.kind==='choose'&&<>
              <label className="field">Agent<select value={agent} disabled={working} onChange={e=>setAgent(e.target.value)}>
                <option value="">Choose an agent</option>{agents.map(a=><option key={a.id} value={a.id}>{a.id}</option>)}
              </select></label>
              <label className="field">Proposal ID<input placeholder="fix-parser" autoComplete="off" spellCheck={false}
                value={id} disabled={working} onChange={e=>setId(e.target.value)}/></label>
              {id&&!validId(id)?<p className="caption bad">Use 1–64 letters, digits, underscores or hyphens. Start with a letter or digit.</p>:
                rows?.some(r=>r.id===id)&&<p className="caption bad">This proposal ID is already in use.</p>}
              <p>Choose a mission JSON you trust. Review all files before sharing with this agent. No worker starts here.</p>
            </>}
            {(item||packet)&&<div className="proposalIdentity"><FileDiff size={16}/><b>{item?.id??packet?.id}</b>
              <span>{item?.agent??packet?.agent}</span>{item?.source&&<span>{source(item.source)}</span>}
              {item&&<span className="status spacer"><Dot tone={item.status==='verified'?'good':item.status==='failed'?'bad':'blue'}/>{pretty(item.status)}</span>}
            </div>}
            {panel.kind==='offer'&&<>
              <ProposalFiles app={app} packet={panel.offer.request}/>
              <details className="proposalPins">
                <summary>Proposal identifiers, SHA-256 <code>{panel.offer.offer_sha256.slice(0,12)}</code></summary>
                <div className="proposalProof">
                  <div><b>Request</b><code>{panel.offer.request.request_sha256}</code></div>
                  <div><b>Offer</b><code>{panel.offer.offer_sha256}</code></div>
                </div>
              </details>
              <CheckRow checked={confirmed} disabled={working} onChange={setConfirmed}
                title={'Share these files with '+panel.offer.request.agent}
                detail="This agent can read the entire packet and may send files to its model. Exclude secrets and private data."/>
            </>}
            {panel.kind==='packet'&&<>
              <Transfer packet={panel.packet}/>
              <ProposalFiles app={app} packet={panel.packet}/>
            </>}
            {review&&<>
              <ProposalReview review={review}/>
              {mayVerify?<CheckRow checked={confirmed} disabled={working} onChange={setConfirmed}
                title="I trust these changes, the verifier and all guards" detail="Run this exact review once on this computer. The checkout stays unchanged."/>:
                review.status==='submitted'&&<p role="alert">Check already requested. Close this review and refresh proposals. If the status is still Submitted, reopen the diff to approve a new check.</p>}
            </>}
            {panel.kind==='close'&&<p>End access to this packet and its response. Only proposal metadata remains.
              Copies shared outside Spool cannot be recalled. Use a new ID for future work.</p>}
          </>}
        </div>
        {exportable&&saveStatus!==null&&<div className="proposalSave">
          {saveStatus==='unconfirmed'?<span role="alert" className="bad">Save unconfirmed. Check the destination before trying again.</span>:
            saveStatus==='cancelled'?<span role="status">Save canceled.</span>:
              <span role="status" className="good">{review?'Verified patch':'Packet'} saved, {formatNum(saveStatus)} bytes</span>}
        </div>}
        <div className="modalActions">
          {working&&<span className="secondary" role="status">{review?.status==='submitted'?'Running local checks…':'Working…'}</span>}
          <button className="btn" disabled={working} onClick={()=>show(null)}>{panel.kind==='packet'||review?'Done':'Cancel'}</button>
          {panel.kind==='choose'&&<button className="btn primary" disabled={disabled||!available} onClick={()=>void run(choose)}>
            <FolderOpen size={15}/>Choose mission</button>}
          {panel.kind==='offer'&&<button className="btn primary" disabled={disabled||!confirmed}
            onClick={()=>void run(()=>share(panel.offer))}>Share locally</button>}
          {panel.kind==='packet'&&<>
            <button className="btn" disabled={disabled}
              onClick={()=>void run(()=>copy(JSON.stringify(panel.packet,null,2),'Packet JSON copied.'))}><Copy size={14}/>Copy packet JSON</button>
            {saveButton}
            <button className="btn primary" disabled={disabled} onClick={()=>void run(()=>receive(panel.row))}><FileUp size={14}/>Import response</button>
          </>}
          {panel.kind==='review'&&mayVerify&&<button className="btn primary" disabled={disabled||!confirmed}
            onClick={()=>void run(()=>verify(panel.row,panel.review))}><ShieldCheck size={15}/>Run local verification</button>}
          {review?.status==='verified'&&<>
            <button className="btn" disabled={disabled}
              onClick={()=>void run(()=>copyPatch(review))}><Copy size={14}/>Copy verified patch</button>
            {saveButton}
          </>}
          {panel.kind==='close'&&<button className="btn bad" disabled={disabled} onClick={()=>void run(()=>close(panel.row))}>Close proposal</button>}
        </div>
    </DialogFrame>}
  </section>
}
