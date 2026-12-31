import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react'
import { ArrowLeft, Check, ChevronRight, CircleAlert, Clock3, Copy, ExternalLink, Mail, MessageCircle, Send, Trash2, type LucideIcon } from 'lucide-react'
import { Brand } from './brands'
import { time } from './model'
import { QrCode } from './QrCode'
import { IconButton, Spin } from './ui'
import type { App } from './useSpool'
import type { ChatApps, ChatLink, ChatService } from './types'

const manifest={
  display_information:{name:'Spool',description:'Talk to your software factory'},
  features:{bot_user:{display_name:'Spool',always_online:true},
    app_home:{home_tab_enabled:false,messages_tab_enabled:true,messages_tab_read_only_enabled:false}},
  oauth_config:{scopes:{bot:['chat:write','im:history','im:write']}},
}
type About={name:string;icon?:LucideIcon;brand?:string;effort:string;steps:string[];open?:[string,string]
  secret:[string,string];person?:[string,string,string]}
// Each service differs in what it calls things. Say exactly what to press.
export const about:Record<ChatService,About>={
  telegram:{name:'Telegram',icon:Send,effort:'About a minute. The easiest to set up',
    steps:['Message @BotFather in Telegram and send /newbot.','Pick any name, then a username that ends in “bot”.','Paste the token it gives you here.'],
    open:['Open BotFather','https://t.me/BotFather'],secret:['Bot token','123456789:AA…']},
  slack:{name:'Slack',brand:'slack',effort:'About two minutes, in a workspace where you can add apps',
    steps:['Create the app from Spool’s link. Its permissions are filled in: it can only read and answer its own direct messages.','Select Install to Workspace, then copy the Bot User OAuth Token.','In Slack, open your profile, select the three dots, then Copy member ID.'],
    open:['Create the Slack app','https://api.slack.com/apps?new_app=1&manifest_json='+encodeURIComponent(JSON.stringify(manifest))],
    secret:['Bot User OAuth Token','xoxb-…'],person:['Your member ID','U0123ABCDEF','text']},
  discord:{name:'Discord',icon:MessageCircle,effort:'About three minutes, with a server you share with the bot',
    steps:['Create an application, open Bot, then select Reset Token and copy it.','Turn on Developer Mode in Discord’s Advanced settings.','Right-click your own name and select Copy User ID.'],
    open:['Open the Discord developer page','https://discord.com/developers/applications'],
    secret:['Bot token','MTIz…'],person:['Your user ID','123456789012345678','text']},
  email:{name:'Email',icon:Mail,effort:'Gmail, iCloud and Fastmail. Slower, and works from any phone',
    steps:['Create an app password for your mailbox. Your normal password will not work.','Spool gives you a secret address to write to. Only mail from you to that address counts.'],
    open:['Create a Gmail app password','https://myaccount.google.com/apppasswords'],
    secret:['App password','abcd efgh ijkl mnop'],person:['Your email address','you@gmail.com','email']},
}
const order:ChatService[]=['telegram','slack','discord','email']
// What does not pass by itself.
const lasting=['bad_secret','bad_person','missing_scope']

export function ServiceMark({id,size=20}:{id:ChatService;size?:number}){
  const {brand,icon:Icon}=about[id]
  return brand?<Brand id={brand} size={size}/>:Icon?<Icon className={'chatMark '+id} size={size}/>:null
}

type ChatRow=ChatApps['services'][number]
function channelStatus(row:ChatRow|undefined,on:boolean,serving:boolean|undefined,unavailable:boolean){
  if(unavailable||serving===undefined)return 'Connection status not confirmed.'
  if(!row)return 'Not set up.'
  if(row.problem)return row.problem
  if(!row.linked.length)return 'Configured. Link your own chat.'
  if(!on&&!serving)return 'Linked. Access is off.'
  if(!on||!serving)return 'Linked. Server status not confirmed.'
  if(row.state==='starting')return 'Linked. The service is starting.'
  if(row.state==='ready')return 'Linked. The service last reported ready.'
  return 'Linked. Service status not confirmed.'
}

export function Chats({app,on,leader}:{app:App;on:boolean;leader:boolean}){
  const {call}=app
  const [apps,setApps]=useState<ChatApps>()
  const [pick,setPick]=useState<ChatService|null>(null)
  const [link,setLink]=useState<ChatLink|null>(null)
  const [secret,setSecret]=useState(''),[person,setPerson]=useState('')
  const [busy,setBusy]=useState(false),[error,setError]=useState('')
  const [statusError,setStatusError]=useState(''),statusUnavailable=!!statusError
  const alive=useRef(true)
  const pull=useCallback(async()=>{
    try{const next=await call<ChatApps>({op:'chatApps'});if(alive.current){setApps(next);setStatusError('')}}
    catch(e){if(alive.current){setStatusError(String(e instanceof Error?e.message:e))}}
  },[call])
  useEffect(()=>{
    alive.current=true;void pull()
    const timer=setInterval(()=>void pull(),2500)
    return()=>{alive.current=false;clearInterval(timer)}
  },[pull])
  async function act<T>(work:()=>Promise<T>,done:(v:T)=>void){
    setBusy(true);setError('')
    try{const v=await work();if(alive.current)done(v)}
    catch(e){if(alive.current)setError(e instanceof Error?e.message:String(e))}
    finally{if(alive.current)setBusy(false)}
  }
  const back=()=>{setPick(null);setLink(null);setSecret('');setPerson('');setError('')}
  function connect(e:FormEvent){
    e.preventDefault()
    void act(()=>call<ChatLink>({op:'chatAdd',service:pick!,secret,person:person.trim()||null,servers:null}),
      v=>{setLink(v);setSecret('');void pull()})
  }
  const mine=(id:ChatService)=>apps?.services.find(s=>s.service===id)
  const found=pick?mine(pick):undefined
  const foundReady=on&&apps?.serving===true&&!statusUnavailable&&found?.state==='ready'&&!found.problem
  const joined=!!link&&!!found?.linked.some(l=>l.paired_at>=link.expires_at-600)
  const info=pick?about[pick]:undefined

  if(!apps&&!error&&!statusError)return <p className="caption" role="status"><Spin text="Checking chat apps"/></p>
  if(!pick||!info)return <div className="chats">
    <p className="phoneLead">{leader?'Message the leader, check on work and hear when something needs you, in an app you already use.':'Check on work, steer it and hear when something needs you, in an app you already use.'}</p>
    {(error||statusError)&&<div className="errorBox" role="alert">{error||statusError}</div>}
    <ul className="chatList">{order.map(id=>{
      const s=mine(id),linked=!!s?.linked.length
      const status=channelStatus(s,on,apps?.serving,statusUnavailable)
      return <li key={id}><button type="button" className="chatRow" onClick={()=>setPick(id)}>
        <ServiceMark id={id} size={24}/><span><b>{about[id].name}</b><small className={statusUnavailable||s?.problem?'warnText':''}>
          {status}{!s&&apps&&!statusUnavailable?' '+about[id].effort:''}</small></span>
        {linked&&!statusUnavailable&&<Check size={16} aria-label="Linked chat"/>}<ChevronRight size={16}/></button></li>
    })}</ul>
    <p className="caption">Messages pass through that service. A linked chat is not proof that the service can answer now. Your token stays in a private file on this computer. For iMessage, use the private phone page to reach the leader; reviewed team messages are a separate connection.</p>
  </div>
  return <div className="chats">
    <button type="button" className="link chatBack" onClick={back}><ArrowLeft size={14}/>All chat apps</button>
    <div className="chatHead"><ServiceMark id={pick} size={24}/><h3>{info.name}</h3></div>
    {(error||statusError)&&<div className="errorBox" role="alert">{error||statusError}</div>}
    {!found&&!link?<form onSubmit={connect}>
      <ol className="chatSteps">{info.steps.map(s=><li key={s}>{s}</li>)}</ol>
      {info.open&&<div className="phoneLink"><code>{info.open[1].split('?')[0]!.replace('https://','')}</code>
        <button type="button" className="btn small" onClick={()=>app.copy(info.open![1])}><Copy size={13}/>Copy link</button></div>}
      <div className="chatFields">
        {info.person&&<label className="field"><span>{info.person[0]}</span><input className="input" type={info.person[2]} required value={person} placeholder={info.person[1]} autoComplete="off" spellCheck={false} onChange={e=>setPerson(e.target.value)}/></label>}
        <label className="field"><span>{info.secret[0]}</span><input className="input" type="password" required value={secret} placeholder={info.secret[1]} autoComplete="off" onChange={e=>setSecret(e.target.value)}/></label>
      </div>
      <button className="btn primary" disabled={busy||!secret.trim()||(!!info.person&&!person.trim())}>{busy?<Spin text={'Checking with '+info.name}/>:'Connect '+info.name}</button>
    </form>:link&&!joined&&app.now>=link.expires_at?<div className="phoneStep"><Clock3 size={19}/><div><h3>That code has expired</h3>
      <p>Each code works once, for ten minutes.</p>
      <button type="button" className="btn primary" disabled={busy} onClick={()=>act(()=>call<ChatLink>({op:'chatLink',service:pick}),setLink)}>Make a new code</button></div>
    </div>:link&&!joined?<div className="phonePair">
      <div className="phoneFrame"><QrCode rows={link.qr} label={'QR code that opens your chat in '+info.name}/></div>
      <div><h3>{pick==='telegram'?'Scan, then press Start':pick==='email'?'Scan, then send the email':'Send this code to '+(link.name||'the bot')}</h3>
        {link.invite&&!link.name&&<><p>First add the bot to a server you are in. It asks for no permissions.</p>
          <div className="phoneLink"><code>{link.invite.split('?')[0]}</code><IconButton icon={ExternalLink} text="Copy invitation link" run={()=>app.copy(link.invite!)}/></div></>}
        <p>{pick==='telegram'||pick==='email'?'The code is already filled in. You can also send it yourself:':'Open the chat on any device and send:'}</p>
        <div className="phoneTyped" aria-label="Linking code">{link.code}</div>
        <p className="caption">Works once, until {time(link.expires_at)}.{!on&&' Turn access on below so Spool can hear it.'}</p>
        <button type="button" className="btn" onClick={()=>app.copy(link.link)}><Copy size={14}/>Copy link</button></div>
    </div>:<>
      {found?.linked.length?<div className={'phoneStep'+(foundReady?' good':'')} role="status">{!statusUnavailable&&found.problem?<CircleAlert className="warn" size={19}/>:<Check size={19}/>}
        <div><h3>{!statusUnavailable&&found.problem?info.name+' does not work now':'Your chat is linked'}</h3>
          <p>{statusUnavailable?channelStatus(found,on,apps?.serving,true):found.problem?found.problem+'.'+(lasting.includes(found.state)?' Disconnect it, then connect it again.':''):!on?'Turn access on below to use it.':apps?.serving!==true||found.state!=='ready'?channelStatus(found,on,apps?.serving,statusUnavailable):
            'The service last reported ready. '+(leader?'Ask the leader anything in your own words, or send':'Send')+' “status”, “usage”, “run”, “pause” or “help”.'}</p></div></div>
        :<div className="phoneStep"><MessageCircle size={19}/><div><h3>{found?.name||info.name} is configured</h3>
          <p>{statusUnavailable?channelStatus(found,on,apps?.serving,true):found?.problem??'Link your own chat so Spool knows it is you.'}</p>
          <button type="button" className="btn primary" disabled={busy} onClick={()=>act(()=>call<ChatLink>({op:'chatLink',service:pick}),setLink)}>Link my chat</button></div></div>}
      <button type="button" className="btn dangerous" disabled={busy} onClick={()=>act(()=>call<ChatApps>({op:'chatRemove',service:pick}),v=>{setApps(v);back()})}><Trash2 size={14}/>Disconnect {info.name}</button>
    </>}
  </div>
}
