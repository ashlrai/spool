import { useEffect, useState, type FormEvent, type KeyboardEvent, type ReactNode } from 'react'
import { Building2, KeyRound, Plus, Trash2 } from 'lucide-react'
import { Brand } from './brands'
import { absolute, elapsed } from './model'
import type { Vault, VaultAccount, VaultKey } from './types'
import { CheckRow, Detail, Dot, IconButton, Modal } from './ui'
import type { App } from './useSpool'
import { known, markOf, servicesOf } from './vault'

type Item=VaultKey|VaultAccount
const nameOf=(item:Item)=>'account' in item?item.account:item.name
const list=(text:string)=>text.split(/[\s,]+/).filter(Boolean)
const count=(n:number,what:string)=>n+' '+what+(n===1?'':'s')
/** The day, or the month if that was in another year. */
const day=(at:number)=>{
  const date=new Date(at*1000),old=date.getFullYear()!==new Date().getFullYear()
  return date.toLocaleDateString([],{month:'short',...(old?{year:'numeric'}:{day:'numeric'})})
}
const place={keychain:'In the login keychain',file:'In a private file'}
const usedAt=(k:VaultKey,now:number)=>k.used_at?'Used '+elapsed(k.used_at,now).toLowerCase():'No use recorded'

/** The names of what is kept here. The values never come to this page. */
export function useVault(app:App){
  const {call,sheet}=app,trusted=!!app.session?.access.trusted
  const [vault,setVault]=useState<Vault|null>(null),[failure,setFailure]=useState(''),[round,setRound]=useState(0)
  useEffect(()=>{
    // Read again after a dialog, and when somebody comes back from a terminal.
    if(!trusted||sheet)return
    let alive=true
    const load=()=>void call<Vault>({op:'keys'}).then(v=>{if(alive){setVault(v);setFailure('')}},e=>{if(alive)setFailure(e instanceof Error?e.message:String(e))})
    load()
    window.addEventListener('focus',load)
    return()=>{alive=false;window.removeEventListener('focus',load)}
  },[call,trusted,sheet,round])
  return {vault:trusted?vault:null,failure,again:()=>setRound(r=>r+1)}
}

function KeyFacts({k,now}:{k:VaultKey;now:number}){
  const hosts=k.hosts.join(', ')||'Any host'
  return <>
    <span className="rsWhat"><span title={hosts}><span>{hosts}</span></span>
      <small title="What spool vault run gives a program. A worker that names the key in the pool file gets the key itself.">{k.given==='itself'?'Handed over as it is':'Lent as a stand-in'}</small></span>
    <span className="rsLeft"><span title={absolute(k.since)}>Since {day(k.since)}</span><small>{place[k.kept]}</small></span>
    <span className="rsState"><span title={k.used_at?absolute(k.used_at):undefined} className={k.used_at?undefined:'dim'}>{usedAt(k,now)}</span></span>
  </>
}
function AccountFacts({a,own}:{a:VaultAccount;own:number}){
  const services=servicesOf(a).join(', '),owners=a.owners.join(', '),key=a.ssh_key?.split(/[\\/]/).pop()
  const [first,second]=[key&&'SSH key '+key,own&&count(own,'key')+' of its own'].filter(Boolean)
  const [tone,state,title]=a.problem?['bad','SSH key is missing',a.problem]:
    services?['good','Signed in','Read from the files of this account. The services were not asked, so a sign-in can have ended.']:
    own||key?['dim','No sign-in']:['warn','Needs sign-in']
  return <>
    <span className="rsWhat"><span title={owners}><span>{owners}</span></span>{a.email&&<small title={a.email}>Commits as {a.email}</small>}</span>
    <span className="rsLeft" title={a.ssh_key??undefined}>{first&&<span>{first}</span>}{second&&<small>{second}</small>}</span>
    <span className="rsState"><span className={'status '+tone} title={title}><Dot tone={tone}/>{state}</span>{services&&<small title={services}>{services}</small>}</span>
  </>
}

export function Keys({app,vault,items,grid,arrows}:{app:App;vault:Vault;items:Item[];grid:boolean;arrows:(e:KeyboardEvent)=>void}){
  const accounts=items.filter(item=>'account' in item).length,keys=items.length-accounts
  return <div className={grid?'rsGrid':'rsList'} onKeyDown={arrows}><section className="rsGroup rsVault" aria-label="Keys and accounts">
    <header><h2><KeyRound size={16}/>Keys and accounts</h2><span className="caption">{[keys&&count(keys,'key'),accounts&&count(accounts,'account')].filter(Boolean).join(', ')}</span>
      <span className="push"/><button className="btn small" aria-label="Add a key or an account" onClick={()=>app.open({type:'keys',vault})}><Plus size={13}/>Add</button></header>
    {!items.length?<p>Keep a key here, and agents can use it without ever seeing it. Add an account for each organization, and its repositories get sign-ins of their own.</p>:<ul>{items.map(item=>{
      const name=nameOf(item),isKey=!('account' in item),mark=markOf(item),Icon=isKey?KeyRound:Building2
      const open=(forget=false)=>app.open({type:'keys',vault,item,forget})
      return <li key={(isKey?'key ':'account ')+name} className="rsRow" onClick={e=>{if(!(e.target as Element).closest('button'))open()}}>
        <span className="rsWho">{mark?<Brand id={mark} size={22}/>:<Icon className="rsIcon" size={19}/>}
          <span><button className="rsName" title={name} onClick={()=>open()}>{name}</button><small>{isKey?'Key':'Account'}</small></span></span>
        {isKey?<KeyFacts k={item} now={app.now}/>:<AccountFacts a={item} own={vault.keys.filter(k=>k.name.startsWith(name+'/')).length}/>}
        <span className="rsActs"><IconButton icon={Trash2} text={(isKey?'Forget ':'Remove ')+name} run={()=>open(true)}/></span></li>
    })}</ul>}
  </section></div>
}

function KeyForm({app,vault,old,start='',done=app.close,children}:{app:App;vault:Vault;old?:VaultKey;start?:string;done?:(added?:string)=>void;children?:ReactNode}){
  const [name,setName]=useState(start),[account,setAccount]=useState(''),[round,setRound]=useState(0)
  const [where,setWhere]=useState<string>(),[itself,setItself]=useState<boolean>()
  const bare=name.trim().toUpperCase(),full=old?.name??(account&&account+'/')+bare,kept=old??vault.keys.find(k=>k.name===full)
  const open=itself??kept?.given==='itself',hosts=where??(kept?.hosts.join(', ')||known[bare]||'')
  function save(e:FormEvent<HTMLFormElement>){
    e.preventDefault()
    const to=open?[]:list(hosts)
    if(!to.every(host=>/\.|^localhost/.test(host)))return app.report('Write each host in full, such as api.example.com.')
    // React never holds the value. It leaves the page before the call starts,
    // and the next field is a new one, so that Undo cannot bring it back. No
    // pattern may check it, because a browser keeps the last text it matched.
    const field=e.currentTarget.elements.namedItem('secret') as HTMLInputElement,secret=field.value.trim()
    field.value='';setRound(round+1)
    void app.perform(async()=>{
      await app.call({op:'keyAdd',name:full,hosts:to,open,secret})
      done(full);app.tell(full+(kept?' is replaced.':' is added.'))
    })
  }
  return <form onSubmit={save}>
    <div className="body">{children}
      {old?<p title={absolute(old.since)}>{place[old.kept]} since {day(old.since)}. {usedAt(old,app.now)}.</p>:<div className={vault.accounts.length?'inputRow':undefined}>
        <label className="field">Name<input className="ksName" required pattern="\s*[A-Za-z_][A-Za-z0-9_]*\s*" title="A name like a variable, such as OPENAI_API_KEY" placeholder="OPENAI_API_KEY"
          list="known-keys" autoComplete="off" spellCheck={false} value={name} onChange={e=>setName(e.target.value)} data-focus/></label>
        <datalist id="known-keys">{Object.keys(known).map(id=><option key={id} value={id}/>)}</datalist>
        {vault.accounts.length>0&&<label className="field">Account<select value={account} onChange={e=>setAccount(e.target.value)}><option value="">None</option>
          {vault.accounts.map(a=><option key={a.account}>{a.account}</option>)}</select></label>}</div>}
      <label className="field">Key<input key={round} name="secret" type="password" required minLength={8} placeholder={round&&app.error?'Paste the key again':old?'Paste the new key':'Paste the key'}
        autoFocus={round>0} data-focus={old&&true} autoComplete="off" autoCorrect="off" autoCapitalize="none" spellCheck={false} data-1p-ignore data-bwignore data-lpignore="true"
        onPaste={e=>{if(e.clipboardData.getData('text').trim().includes('\n')){e.preventDefault();app.report('This key has several lines, and a field keeps only one. Put it in a file and run: spool vault set NAME --open < FILE')}}}/></label>
      {!open&&<label className="field">Where it may go<input required placeholder="api.example.com" autoComplete="off" autoCapitalize="none" spellCheck={false} value={hosts} onChange={e=>setWhere(e.target.value)}/></label>}
      <CheckRow title="Hand it over as it is" detail="Only for tools that need the key itself, such as gh. They can read it and send it anywhere." checked={open} onChange={setItself}/>
      {!old&&kept&&<p className="hint">{full} is kept already. The new key takes its place.</p>}
    </div>
    <div className="modalActions">{old&&<button type="button" className="btn secondary" onClick={()=>app.open({type:'keys',vault,item:old,forget:true})}>Forget key</button>}
      <button type="button" className="btn" onClick={()=>done()}>Cancel</button><button className="btn primary" disabled={app.pendingOp}>{kept?'Replace key':'Add key'}</button></div>
  </form>
}

type Imported={kept:string[];already_different:string[];needs_a_host:string[];cleaned:boolean}
function EnvForm({app,vault,children}:{app:App;vault:Vault;children:ReactNode}){
  const [clean,setClean]=useState(false),[found,setFound]=useState<Imported|null>(null),[next,setNext]=useState(''),[added,setAdded]=useState<string[]>([])
  const choose=()=>app.perform(async()=>setFound(await app.call<Imported|null>({op:'keyImport',clean})))
  if(found&&next)return <KeyForm app={app} vault={vault} start={next} done={name=>{
    if(name){setAdded([...added,name]);setFound({...found,needs_a_host:found.needs_a_host.filter(n=>n!==next)})}
    setNext('')}}>{children}</KeyForm>
  return <><div className="body">{children}
    {!found?<><p>Spool keeps the keys of the services it knows and lists the others, so that you can say where they may go.</p>
      <CheckRow title="Take the kept keys out of the file" detail="Programs that read them there then have to be started with spool vault run." checked={clean} onChange={setClean}/></>:<>
      <Detail label="Kept">{found.kept.join(', ')||'None'}{found.cleaned&&'. Taken out of the file.'}</Detail>
      {added.length>0&&<Detail label="Added">{added.join(', ')}{clean&&'. Still in the file.'}</Detail>}
      {found.already_different.length>0&&<Detail label="Not kept">{found.already_different.join(', ')}. Another value is kept under this name.</Detail>}
      {found.needs_a_host.length>0&&<Detail label="Not known"><span className="resourceNames">{found.needs_a_host.map(name=><button key={name} type="button" className="link" onClick={()=>setNext(name)}>Add {name}</button>)}</span></Detail>}</>}
  </div>
  <div className="modalActions"><button type="button" className="btn" onClick={app.close}>{found?'Done':'Cancel'}</button>
    {!found&&<button type="button" className="btn primary" disabled={app.pendingOp} onClick={()=>void choose()}>Choose a file</button>}</div></>
}

function AccountForm({app,vault,old,children}:{app:App;vault:Vault;old?:VaultAccount;children?:ReactNode}){
  const [name,setName]=useState(old?.account??''),[owners,setOwners]=useState(old?.owners.join(', ')??''),[email,setEmail]=useState(old?.email??'')
  const [key,setKey]=useState<'keep'|'none'|'choose'>(old?.ssh_key?'keep':'none')
  function save(e:FormEvent){
    e.preventDefault()
    if(!old&&vault.accounts.some(a=>a.account===name))return app.report('There is an account called '+name+' already. Open it to change it.')
    void app.perform(async()=>{
      if(!await app.call({op:'accountAdd',name,owners:list(owners),email:email.trim(),sshKey:{keep:null,none:false,choose:true}[key]}))return
      if(old){app.close();app.tell(name+' is saved.');return}
      const next=await app.call<Vault>({op:'keys'})
      app.open({type:'keys',vault:next,item:next.accounts.find(a=>a.account===name)})
    })
  }
  return <form onSubmit={save}>
    <div className="body">{children}
      {old?<><p>{old.problem?'No program can act as this account. Spool '+old.problem+'.':old.signed_in.length?'Sign-ins found in its files: '+servicesOf(old).join(', ')+'. The services were not asked.':'Nobody has signed in yet.'}</p>
        <div className="codeBlock">Sign in to a service in a terminal:<code>spool as {name} -- gh auth login</code>The same works for aws, az, docker, gcloud, kubectl and npm.</div></>:
        <><p>In the repositories of its owners, commands that start with <code>spool as --</code> use the sign-ins of this account.</p>
        <label className="field">Name<input required placeholder="work" autoComplete="off" autoCapitalize="none" spellCheck={false} value={name} onChange={e=>setName(e.target.value)} data-focus/></label></>}
      <label className="field">Owners of its repositories<input required placeholder="acme, gitlab.com/acme" autoComplete="off" autoCapitalize="none" spellCheck={false} value={owners} onChange={e=>setOwners(e.target.value)}/></label>
      <label className="field">Email for its commits<input type="email" placeholder="The one Git uses now" autoComplete="off" value={email} onChange={e=>setEmail(e.target.value)}/></label>
      <label className="field">SSH key for Git<select value={key} onChange={e=>setKey(e.target.value as typeof key)}>
        {old?.ssh_key&&<option value="keep">{old.ssh_key}</option>}<option value="none">The ones Git uses now</option><option value="choose">Choose a file when I save</option></select></label>
    </div>
    <div className="modalActions">{old&&<button type="button" className="btn secondary" onClick={()=>app.open({type:'keys',vault,item:old,forget:true})}>Remove account</button>}
      <button type="button" className="btn" onClick={app.close}>{old?'Close':'Cancel'}</button><button className="btn primary" disabled={app.pendingOp}>{old?'Save changes':'Add account'}</button></div>
  </form>
}

function Forget({app,vault,item}:{app:App;vault:Vault;item:Item}){
  const name=nameOf(item),account='account' in item?item:null,own=account?vault.keys.filter(k=>k.name.startsWith(name+'/')):[]
  const forget=()=>app.perform(async()=>{
    await app.call({op:account?'accountForget':'keyForget',name})
    app.close();app.tell(name+(account?' is removed.':' is forgotten.'))
  })
  return <Modal app={app} own title={(account?'Remove ':'Forget ')+name+'?'}>
    <div className="body">{account?<><p><b>{name}</b> and its sign-ins are deleted from this computer. {own.length>0&&'Its keys stay until you forget them: '+own.map(k=>k.name).join(', ')+'.'}</p>
      {account.signed_in.includes('gh')&&<div className="codeBlock">gh keeps its token in the keychain. To take it out, first run:<code>spool as {name} -- gh auth logout</code></div>}</>:
      <p><b>{name}</b> is deleted from this computer. Programs that start from now on do not get it. At its service the key works until you revoke it there.</p>}</div>
    <div className="modalActions"><button type="button" className="btn" onClick={app.close} data-focus>Cancel</button>
      <button type="button" className="btn primary" disabled={app.pendingOp} onClick={()=>void forget()}>{account?'Remove account':'Forget key'}</button></div>
  </Modal>
}

const what={key:'Key',env:'.env file',account:'Account'}
/** Every dialog of the section: add, change, forget. */
export function KeySheet({app,vault,item,forget,start}:{app:App;vault:Vault;item?:Item;forget?:boolean;start?:string}){
  const [kind,setKind]=useState<keyof typeof what>('key')
  if(item&&forget)return <Forget app={app} vault={vault} item={item}/>
  if(item)return <Modal key={nameOf(item)} app={app} own title={nameOf(item)}>{'account' in item?<AccountForm app={app} vault={vault} old={item}/>:<KeyForm app={app} vault={vault} old={item}/>}</Modal>
  const Form:(p:{app:App;vault:Vault;start?:string;children:ReactNode})=>ReactNode={key:KeyForm,env:EnvForm,account:AccountForm}[kind]
  return <Modal app={app} title="Add a key or an account"><Form app={app} vault={vault} start={start}>
    <div className="segmented" role="group" aria-label="What to add">{(Object.keys(what) as (keyof typeof what)[]).map(id=>
      <button key={id} type="button" aria-pressed={kind===id} onClick={()=>{app.tell('');setKind(id)}}>{what[id]}</button>)}</div></Form></Modal>
}
