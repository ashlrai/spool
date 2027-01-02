import { FileCode, ShieldAlert } from 'lucide-react'
import { Brand } from './brands'
import { commandLine, duration, formatNum } from './model'
import { Markdown, ReadButton } from './Reading'
import { patchTone } from './ui'
import type { App } from './useSpool'

type Target={id:string;agent:string}
export type Row=Target&{
  request_sha256:string;created_at:number;close_sha256:string
  status:'offered'|'submitted'|'verified'|'failed'|'closed'|'checking'
  source?:'file'|'mcp';submission_sha256?:string
}
/** The answer to a check. Only here a failed one says why, with the end of what it printed. */
export type Checked=Row&{why?:string;output?:string}
export type Packet=Target&{
  version:1;request_sha256:string;role:'writer';goal:string;files:Record<string,string>;writable:string[]
}
type Command={verify:string[];timeout_ms:number}
export type Review=Target&Command&{
  pool_sha256:string;source:'file'|'mcp';status:'submitted'|'failed'|'verified'
  input_sha256:string;definition_sha256:string;request_sha256:string;submission_sha256:string
  review_sha256:string;patch:string;patch_sha256:string;candidate_sha256:string
  guards:Command[];verify_files:Record<string,string>;verify_failure_line:string|null
}

export const validId=(value:string)=>typeof value==='string'&&/^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/.test(value)
export const digest=(value:string)=>typeof value==='string'&&/^[a-f0-9]{64}$/.test(value)
export const agentId=(id:string)=>validId(id)&&id!=='operator'&&id!=='leader'
export const reviewable=(r:Row)=>r.status==='submitted'||r.status==='failed'||r.status==='verified'
export function validRow(r:Row){
  return validId(r?.id)&&agentId(r.agent)&&digest(r.request_sha256)&&digest(r.close_sha256)&&
    Number.isSafeInteger(r.created_at)&&r.created_at>0&&
    (['offered','closed'].includes(r.status)||(r.status==='checking'||reviewable(r))&&
      (r.source==='mcp'||r.source==='file')&&digest(r.submission_sha256!))
}

// Only the public writer request goes on the clipboard. Reject any extra
// fields so a newer private envelope cannot be copied by this renderer.
export function validPacket(p:Packet,id:string,agent:string){
  return p?.version===1&&p.id===id&&p.agent===agent&&p.role==='writer'&&digest(p.request_sha256)&&
    Object.keys(p).length===8&&typeof p.goal==='string'&&!!p.goal.trim()&&
    p.files!==null&&typeof p.files==='object'&&!Array.isArray(p.files)&&
    Object.values(p.files).every(text=>typeof text==='string')&&
    Array.isArray(p.writable)&&p.writable.length>0&&new Set(p.writable).size===p.writable.length&&
    p.writable.every(path=>typeof path==='string'&&Object.hasOwn(p.files,path))
}

const command=(c:Command)=>Number.isSafeInteger(c?.timeout_ms)&&c.timeout_ms>0&&
  Array.isArray(c.verify)&&c.verify.length>0&&!!c.verify[0]&&c.verify.every(arg=>typeof arg==='string')
export async function validReview(r:Review,row:Row,pool:string){
  if(r?.id!==row.id||r.agent!==row.agent||r.status!==row.status||r.source!==row.source||r.pool_sha256!==pool||
    !digest(r.input_sha256)||!digest(r.definition_sha256)||r.request_sha256!==row.request_sha256||
    r.submission_sha256!==row.submission_sha256||!digest(r.review_sha256)||!digest(r.patch_sha256)||!digest(r.candidate_sha256)||!command(r)||
    !Array.isArray(r.guards)||!r.guards.every(command)||!r.verify_files||typeof r.verify_files!=='object'||
    Array.isArray(r.verify_files)||!Object.values(r.verify_files).every(digest)||
    r.verify_failure_line!==null&&typeof r.verify_failure_line!=='string'||
    typeof r.patch!=='string'||!r.patch.length)return false
  // The native verified-patch command independently enforces the pin. On
  // secure webviews, also check the bytes before presenting the review.
  if(!crypto.subtle)return true
  const bytes=await crypto.subtle.digest('SHA-256',new TextEncoder().encode(r.patch))
  return Array.from(new Uint8Array(bytes),b=>b.toString(16).padStart(2,'0')).join('')===r.patch_sha256
}

export function ProposalFiles({app,packet:p}:{app:App;packet:Packet}){
  const files=Object.entries(p.files)
  return <>
    <div className="statement"><Markdown app={app} text={p.goal} title="Goal"/></div>
    <div className="between"><h3>Shared files: {files.length}</h3><small>{p.writable.length} writable</small></div>
    <div className="proposalFiles">
      {files.map(([path,text])=><details key={path}>
        <summary><span><FileCode size={15}/><code>{path}</code>
          <small>{formatNum(new TextEncoder().encode(text).length)} bytes</small>
          {p.writable.includes(path)?<b className="blue">Writable</b>:<span>Read only</span>}
        </span></summary>
        {/\.(md|markdown)$/i.test(path)&&<ReadButton app={app} text={text} title={path}/>}
        <pre tabIndex={0}>{text}</pre>
      </details>)}
    </div>
  </>
}

export function Transfer({packet:p}:{packet:Packet}){
  const response={version:1,request_sha256:p.request_sha256,edits:{[p.writable[0]]:'full replacement text'}}
  return <div className="proposalTransfer">
    <h3>Another computer</h3>
    <p>Save the packet as a new JSON file or copy it to a trusted agent. It includes file contents.
      Ask for one JSON response with full replacement text for changed writable paths, or null to
      delete one.</p>
    <details><summary>Response format</summary><pre>{JSON.stringify(response,null,2)}</pre></details>
    <h3><Brand id="mcp" size={20}/>Proposal-only MCP client</h3>
    <p>This configuration limits the client to this request and its response. The team inbox stays separate.
      Run under the same OS user, replacing POOL_PATH with this pool’s path. Add the configuration to a trusted client. Refresh proposals after submission.</p>
    <pre>spool --pool "POOL_PATH" mcp --config --agent {p.agent} --proposal {p.id} --contribute</pre>
  </div>
}

function Argv({label,of:c}:{label:string;of:Command}){
  return <div className="proposalCommand">
    <div className="between"><h3>{label}</h3><small>at most {duration(c.timeout_ms/1000)}</small></div>
    <pre>{commandLine(c.verify)}</pre>
  </div>
}

export function ProposalReview({review:r}:{review:Review}){
  const lines=r.patch.split('\n')
  const files=Object.entries(r.verify_files)
  return <>
    {r.status==='submitted'&&<div className="proposalWarning"><ShieldAlert size={18}/>
      <span>Verification can run untrusted code with your OS permissions. Review the changes and commands first.
        Use an isolated sandbox for untrusted submissions.</span></div>}
    {r.status==='failed'&&<div className="errorBox">Verification failed. Close this proposal and use a new ID to try again.
      {r.verify_failure_line&&<pre>{r.verify_failure_line}</pre>}</div>}
    {r.status==='verified'&&<p className="good">Local checks passed. Save preserves exact line endings in a new patch file.
      Your checkout stays unchanged.</p>}
    <div className="diff" role="region" aria-label="Proposed Git patch" tabIndex={0}>
      <pre>{lines.length>4000?r.patch:lines.map((line,i)=>
        <span key={i} className={patchTone(line)}>
          {line}{i<lines.length-1?'\n':''}</span>)}</pre>
    </div>
    <Argv label="Check" of={r}/>
    {r.guards.map((guard,i)=><Argv key={i} label={'Guard '+(i+1)} of={guard}/>)}
    <div className="proposalProof">
      <h3>Files of the checks</h3>
      {files.map(([path,hash])=><div key={path}><b>{path}</b><code>{hash}</code></div>)}
    </div>
    <details className="proposalPins">
      <summary>Review identifiers, SHA-256 <code>{r.review_sha256.slice(0,12)}</code></summary>
      <div className="proposalProof">
        <div><b>Inputs</b><code>{r.input_sha256}</code></div>
        <div><b>Definition</b><code>{r.definition_sha256}</code></div>
        <div><b>Request</b><code>{r.request_sha256}</code></div>
        <div><b>Submission</b><code>{r.submission_sha256}</code></div>
        <div><b>Candidate</b><code>{r.candidate_sha256}</code></div>
        <div><b>Patch</b><code>{r.patch_sha256}</code></div>
        <div><b>Review</b><code>{r.review_sha256}</code></div>
      </div>
    </details>
  </>
}
