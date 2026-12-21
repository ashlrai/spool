import { useEffect, useRef, useState } from 'react'
import { CheckCheck, Copy, Plus, X } from 'lucide-react'
import { Brand, identityMark } from './brands'
import { IconButton } from './ui'
import type { TeamReport } from './Team'
import type { App } from './useSpool'

type Props={team:TeamReport;app:App;refresh:()=>Promise<void>;accepted:(report:TeamReport)=>void;close:()=>void}
type Config={mcpServers:{'spool-team':{command:string;args:string[]}}}
const providers=[
  ['custom','Other client'],['openai','OpenAI'],['anthropic','Anthropic'],['google','Google'],
  ['grok','Grok'],['devin','Devin'],['zai','Z.ai'],['local','Local model'],
]

// A mailbox does not provision a provider account or grant a model budget.
// Configuration stays in this dialog and is never copied on creation.
export function TeamClient({team,app,refresh,close,accepted}:Props){
  const box=useRef<HTMLDialogElement>(null)
  const output=useRef<HTMLTextAreaElement>(null)
  const lock=useRef(false)
  const clients=team.agents.filter(a=>a.channel==='mcp'&&!a.worker&&a.id!=='operator'&&a.id!=='leader')
  const [id,setId]=useState('')
  const [provider,setProvider]=useState('custom')
  const [selected,setSelected]=useState(clients.length===1?clients[0].id:'')
  const [creating,setCreating]=useState(clients.length===0)
  const [grant,setGrant]=useState(false)
  const [request,setRequest]=useState<{id:string;write:boolean;json:string}|null>(null)
  const [busy,setBusy]=useState(false)
  const [issue,setIssue]=useState('')
  const [notice,setNotice]=useState('')
  const member=clients.find(a=>a.id===selected)
  const available=/^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/.test(id)&&!id.startsWith('gb-')&&!team.agents.some(a=>a.id===id)
  const current=team.pool_sha256===app.snapshot?.pool_sha256&&app.session?.access.trusted
  const ready=creating?available:!!member&&team.share_all
  const config=current&&member&&team.share_all&&request?.id===member.id&&request.write===grant?request.json:''
  useEffect(()=>{
    const d=box.current!
    d.showModal()
    return ()=>d.close()
  },[])
  function reset(){
    setNotice('');setIssue('');setRequest(null)
  }
  async function submit(){
    if(!ready||!current||lock.current)return
    lock.current=true;setBusy(true);reset()
    const poolSha256=team.pool_sha256
    try{
      if(creating){
        const result=await app.call<TeamReport>({op:'addClient',poolSha256,revision:team.revision,agent:id,provider})
        if(result.pool_sha256!==poolSha256||!result.agents.some(a=>a.id===id&&a.channel==='mcp'&&!a.worker&&a.provider===provider))throw Error()
        accepted(result)
        setSelected(id);setCreating(false);setGrant(false);setId('')
        setNotice('Mailbox created for '+id+'.')
        await refresh()
      }else{
        const row=await app.call<Config>({op:'clientConfig',poolSha256,agent:selected,contribute:grant})
        const server=row?.mcpServers?.['spool-team']
        if(!server?.command||!Array.isArray(server.args)||server.args[4]!==selected||
          server.args[6]!==poolSha256||server.args.includes('--contribute')!==grant)throw Error()
        setRequest({id:selected,write:grant,json:JSON.stringify(row,null,2)})
      }
    }catch{
      setIssue(creating?'Mailbox unconfirmed. Review the latest member list before retrying.':'Could not confirm the current mailbox and sharing settings.')
      await refresh()
    }finally{lock.current=false;setBusy(false)}
  }
  async function copy(){
    if(!config||lock.current)return
    lock.current=true;setBusy(true);setIssue('');setNotice('')
    try{await navigator.clipboard.writeText(config);setNotice('Private configuration copied.')}
    catch{output.current?.select();setIssue('Clipboard unavailable. Copy the selected configuration manually.')}
    finally{lock.current=false;setBusy(false)}
  }
  return <dialog ref={box} aria-label="MCP setup" className="tmDialog tmClient"
    onCancel={e=>{e.preventDefault();if(!busy)close()}} onKeyDown={e=>e.stopPropagation()}>
    <div className="modalContent">
      <div className="modalTitle"><h2><Brand id="mcp" size={19}/>MCP setup</h2>
        <IconButton icon={X} text="Close MCP setup" disabled={busy} run={close}/></div>
      <div className="body">
        <p>Give a local agent its own inbox on this computer. The client starts Spool over standard input and output.</p>
        {clients.length>0&&<div className="tmTabs" role="group" aria-label="Setup step">
          <button aria-pressed={!creating} disabled={busy} onClick={()=>{reset();setGrant(false);setCreating(false)}}>Connect an agent</button>
          <button aria-pressed={creating} disabled={busy} onClick={()=>{reset();setCreating(true)}}>New mailbox</button>
        </div>}
        {creating?<>
          <label className="field">Mailbox ID<input value={id} disabled={busy} spellCheck={false} autoComplete="off" placeholder="release-review"
            maxLength={64} onChange={e=>{reset();setId(e.target.value)}}/></label>
          {id&&!available&&<p className="caption bad">Use a new ID with letters, digits, hyphens or underscores. Start with a letter or digit. The gb- prefix is reserved.</p>}
          <label className="field">Provider label<span className="tmProvider">
            <Brand id={identityMark(provider)??'mcp'} size={18}/>
            <select value={provider} disabled={busy} onChange={e=>{reset();setProvider(e.target.value)}}>
              {providers.map(([value,name])=><option key={value} value={value}>{name}</option>)}
            </select>
          </span></label>
          <p className="caption">Adds a teammate under Leader. This label grants no login, paid calls or execution rights.</p>
        </>:<>
          <label className="field">Mailbox<select disabled={busy} value={selected} onChange={e=>{reset();setGrant(false);setSelected(e.target.value)}}>
            <option value="">Choose a teammate</option>
            {clients.map(c=><option key={c.id} value={c.id}>{c.id}</option>)}
          </select></label>
          {team.share_all&&<label className="tmGrant"><input type="checkbox" checked={grant} disabled={busy||!member}
            onChange={e=>{reset();setGrant(e.target.checked)}}/>
            <span>Allow local contributions<small>Send and acknowledge messages, and write shared notes. No Slack posting or worker dispatch.</small></span>
          </label>}
        </>}
        <p className="caption">{team.share_all?
          'A connected client can read this inbox and shared project memories. Its model provider may receive them.':
          'Sharing is off. Review Sharing before connecting an agent.'}</p>
        {config&&<>
          <label className="field">Private client configuration
            <textarea ref={output} spellCheck={false} readOnly value={config} rows={6}/>
          </label>
          <p className="caption">Merge this entry into the client’s local MCP settings. Keep the paths private. Requires Python 3.9 or later.</p>
        </>}
        {issue&&<div className="errorBox" role="alert">{issue}</div>}
        {notice&&<p className="tmNotice" role="status"><CheckCheck size={15}/>{notice}</p>}
      </div>
      <div className="modalActions">
        <button className="btn" disabled={busy} onClick={close}>Close</button>
        {config?<button className="btn primary" disabled={busy} onClick={()=>void copy()}><Copy size={15}/>Copy configuration</button>:
          <button className="btn primary" disabled={busy||!current||!ready} onClick={()=>void submit()}>
            {creating?<><Plus size={15}/>Create mailbox</>:'Show configuration'}
          </button>}
      </div>
    </div>
  </dialog>
}
