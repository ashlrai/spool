import { useEffect, useRef, useState, type FormEvent } from 'react'
import { ArrowUpRight } from 'lucide-react'
import { creditOf, hasConsole, said } from './accounts'
import { until } from './model'
import type { Account, ProviderPage } from './types'
import { CheckRow, Detail, Modal, Spin } from './ui'
import type { App } from './useSpool'
import { known } from './vault'

type Props={app:App;account:Account}
/** Where a provider hands out what Spool asks for, and what to do there. */
const ways:Record<string,{page:ProviderPage;credit?:ProviderPage;at:string;step:string}>={
  zai:{page:'glm',at:'Z.ai',step:'Your plan gives you a key of its own. Copy it there, under Plan Overview of your Personal Coding Plan.'},
  openai:{page:'openai',credit:'openaiCredit',at:'OpenAI',step:'Choose the organization there, make a key for it and copy it.'},
  anthropic:{page:'anthropic',credit:'anthropicCredit',at:'the Claude Console',step:'Choose the organization there, make a key for it and copy it.'},
}

function Page({app,page,at}:{app:App;page:ProviderPage;at:string}){
  return <button type="button" className="btn" onClick={()=>void app.perform(()=>app.call({op:'openPage',page}))}>Open {at}<ArrowUpRight size={14}/></button>
}

export function ConnectSheet({app,account,replacement}:Props&{replacement?:string}){
  const [name]=useState(replacement??account.needs_key),[kept,setKept]=useState(false),[round,setRound]=useState(0)
  const [key,setKey]=useState(false)
  const a=app.snapshot?.accounts?.find(a=>a.id===account.id)??account,way=ways[a.mark??'']
  const consoleWorker=hasConsole(app,a),busy=app.pendingOp||app.refreshing||app.signingIn,credit=creditOf(a)
  const here=useRef(false)
  useEffect(()=>{here.current=true;return()=>{here.current=false}},[])
  const read=a.limits.filter(l=>l.percent_left!=null)
  function signIn(e:FormEvent<HTMLFormElement>){
    e.preventDefault()
    const model=String(new FormData(e.currentTarget).get('model')??'').trim()
    void(consoleWorker?app.signIn(async()=>{
      await app.call({op:'signInConsole'})
      await app.pull()
      // It can take minutes, and this person may do something else by now.
      if(here.current&&credit&&!credit.dollars)return app.open({type:'credit',account:a})
      if(here.current)app.close()
      app.tell('Signed in to Claude Console.')
    }):app.perform(async()=>{
      await app.call({op:'prepareConsole',model})
      await app.pull()
      app.close()
      app.tell('Review the pool change, then open Connect again to sign in.')
    }))
  }
  function save(e:FormEvent<HTMLFormElement>){
    e.preventDefault()
    if(!name)return
    // As in Keys.tsx, the value leaves the page before the call starts and React never holds it.
    const field=e.currentTarget.elements.namedItem('secret') as HTMLInputElement,secret=field.value.trim()
    field.value='';setRound(round+1)
    void app.perform(async()=>{
      await app.call({op:'keyAdd',name,hosts:replacement?[]:[known[name]!],open:false,...replacement&&{replace:true},secret})
      if(replacement){
        app.close();app.tell('The next call shows whether the new key works.')
        await app.pull()
        return
      }
      await app.pull(true)
      // No provider tells a program what is left of a credit. A person reads it once.
      if(credit&&!credit.dollars)return app.open({type:'credit',account:a})
      setKept(true)
    })
  }
  const canPrepare=!navigator.platform.startsWith('Win')&&a.kind==='Organization'&&a.mark==='anthropic'&&a.groups.includes('anthropic')&&name==='ANTHROPIC_API_KEY'
  if(!replacement&&!key&&(consoleWorker||canPrepare))return <Modal app={app} title={'Connect '+a.name}>
    <form onSubmit={signIn}>
      <div className="body">
        <p>Sign in to the Claude Console with Claude Code. It uses a separate folder from your personal sign-in.</p>
        {consoleWorker?<p>Spool opens a terminal and goes on when you finish there.</p>:
          <label className="field">Exact Claude model<input name="model" required placeholder="claude-sonnet-5-6" data-focus autoComplete="off"/></label>}
      </div>
      <div className="modalActions">
        <button type="button" className="btn" onClick={app.close}>Cancel</button>
        {name&&<button type="button" className="btn" disabled={busy} onClick={()=>setKey(true)}>Use a key</button>}
        {!name&&a.fix==='credit'&&<button type="button" className="btn" disabled={busy} onClick={()=>app.open({type:'credit',account:a})}>Enter credit</button>}
        <button className="btn primary" disabled={busy}>{busy?<Spin text={consoleWorker?'Signing in':'Preparing sign-in'}/>:consoleWorker?'Sign in':'Prepare sign-in'}</button>
      </div>
    </form>
  </Modal>
  return <Modal app={app} title={replacement?'Replace the key of '+a.name:'Connect '+a.name}>
    {kept&&!busy&&(read.length||way?.credit)?<><div className="body">
        <p>{way?.credit?'Spool keeps the key. The next call shows whether it works.':'It is connected.'}</p>
        {read.map(l=><Detail key={l.id} label={l.name}>{said(l,false)}{l.resets_at&&', resets in '+until(l.resets_at,app.now)}</Detail>)}
      </div><div className="modalActions"><button className="btn primary" onClick={app.close}>Done</button></div></>:
    <form onSubmit={save}>
      <div className="body">
        <p>{way?.step??'Make a new key at the provider and copy it.'} Spool keeps it in {navigator.platform.startsWith('Mac')?'the keychain':'a private file'}.</p>
        {way&&<p><Page app={app} page={way.page} at={way.at}/></p>}
        <label className="field">Paste it here<input key={round} name="secret" type="password" required minLength={8} data-focus autoComplete="off" autoCorrect="off"
          autoCapitalize="none" spellCheck={false} data-1p-ignore data-bwignore data-lpignore="true"/></label>
        {kept&&!busy&&!app.error&&<p role="alert">Spool keeps it, but could not read what is left of the plan. {a.note??a.limits.find(l=>l.note)?.note} Look whether you copied the key of this plan, and paste it again.</p>}
      </div>
      <div className="modalActions"><button type="button" className="btn" onClick={app.close}>Cancel</button>
        <button className="btn primary" disabled={busy}>{busy?<Spin text={replacement?'Saving':'Connecting'}/>:replacement?'Save':'Connect'}</button></div>
    </form>}
  </Modal>
}

const day=(at?:number|null)=>at?new Date(at*1000).toISOString().slice(0,10):''
/** What a person reads on the billing page. Spool counts on from there. */
export function CreditSheet({app,account:a}:Props){
  const l=creditOf(a)??a.limits[0]!,way=ways[a.mark??''],open=l.state==='current'||l.state==='blocked'
  const [monthly,setMonthly]=useState(!!l.monthly),[none,setNone]=useState(false),[blocked,setBlocked]=useState(l.state==='blocked')
  function save(e:FormEvent<HTMLFormElement>){
    e.preventDefault()
    const form=new FormData(e.currentTarget),text=(name:string)=>String(form.get(name)??'').trim()
    void app.perform(async()=>{
      await app.call({op:'credit',window:l.id,left:Number(text('left')),of:Number(text('of')),...text('ends')&&{ends:text('ends')},monthly,
        ...monthly&&text('next')&&{next:Number(text('next'))},
        ...blocked&&{blockedUntil:text('until'),because:text('because')}})
      app.close();app.tell('Spool counts on from there.')
      await app.pull()
    })
  }
  return <Modal app={app} title={'Credit of '+a.name}>
    <form onSubmit={save}>
      <div className="body">
        <p>{a.maker} shows this only on its billing page. Enter it once, and Spool takes off what its own calls cost.</p>
        {way?.credit&&<p><Page app={app} page={way.credit} at="its billing page"/></p>}
        <div className="choiceGrid">
          <label className="field">Dollars left<input name="left" type="number" step="0.01" required data-focus
            onChange={e=>setNone(e.target.value!==''&&Number(e.target.value)<=0)}/></label>
          <label className="field">Dollars at first<input name="of" type="number" step="0.01" min="0.01" required defaultValue={(open?null:l.next_dollars)??l.dollars??''}/></label>
        </div>
        <label className="field">{none?'Ends on, if the page says it':'Ends on'}<input name="ends" type="date" required={!none} defaultValue={open?day(l.ends_at):''}/></label>
        <CheckRow title="A new one comes when it ends" detail="Then the pool asks you for the next one." checked={monthly} onChange={setMonthly}/>
        {monthly&&<label className="field">Dollars of the next one, if they differ<input name="next" type="number" step="0.01" min="0.01"
          defaultValue={open&&l.next_dollars!==l.dollars?l.next_dollars??'':''}/></label>}
        <CheckRow title="The page says that calls are blocked" detail="An organization can reach its own limit while credit is left." checked={blocked} onChange={setBlocked}/>
        {blocked&&<div className="choiceGrid">
          <label className="field">Opens again on<input name="until" type="date" required defaultValue={day(l.state==='blocked'?l.resets_at:null)}/></label>
          <label className="field">What blocks it<input name="because" required maxLength={120} defaultValue="its own spending limit"/></label>
        </div>}
      </div>
      <div className="modalActions"><button type="button" className="btn" onClick={app.close}>Cancel</button>
        <button className="btn primary" disabled={app.pendingOp}>Save</button></div>
    </form>
  </Modal>
}
