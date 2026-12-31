import type { Page } from '@playwright/test'
import type { ComputeSample } from '../src/Compute'
import type { Account, ActivityCall, Inbox, Issue, Job, Limit, Model, Operation, Reading, Snapshot, Still, TalkLine, Trace, TraceCall, Uses, Worker } from '../src/types'
import type { Did } from '../src/types'
import { kinds, now as today, several } from './waiting'

// A made-up factory that has something to show on every page, always at the same moment. No engine, account or provider is contacted.
const now=1_790_000_000, minute=60, hour=3600, day=86400, gb=2**30
const hash='b'.repeat(64), sha=(n:number)=>String(n%10).repeat(64), head={version:1,pool_sha256:hash,as_of:now}
const pick=<T,>(list:T[],i:number)=>list[i%list.length]

const reading=(bps:number,seconds:number,reset:number)=>({kind:'observed',limit:10000,remaining:bps,used:10000-bps,seconds,observed_at:now-40,observed_remaining_bps:bps,
  reset_at:now+reset,expires_at:null,valid_until:now+800,expired:false,error:null}) as Reading
const funding={free_slots:1,funded:9,paused:false,spend_by:null,next_hour:null,limiting_groups:[],limiting_windows:[]}
const agent=(group:string,windows:string[],more:Partial<Worker>={}):Worker=>({group,billing:'subscription',kind:'cli',peer:null,remote:false,windows,probe:true,state:'ready',blocked:null,model:null,
  capabilities:['code'],slot_limit:4,units:1,context_bytes:200_000,observation:{state:'available',evidence:'worker_ready',checked_at:now-20},funding,...more})
const workers:Record<string,Worker>={
  opus:agent('claude',['claude-week','claude-short']),sonnet:agent('claude',['claude-week','claude-short']),codex:agent('openai',['codex-primary'],{state:'blocked',blocked:'quota exhausted in window codex-primary'}),
  grok:agent('xai',['grok-week']),agy:agent('google',['google-week','google-short']),devin:agent('cognition',['devin-pro-week'],{target:{kind:'vm',provider:'devin'}}),
  glm:agent('zai',['glm-week'],{signed_out:true}),qwen:agent('studio',[],{billing:'local',kind:'local_api',peer:'studio',model:'qwen-coder-30b'}),local:agent('cedar',[],{billing:'local',kind:'local_api',peer:'cedar',model:'gemma-12b'}),
  'claude-cloud':agent('claude-cloud',['claude-week'],{target:{kind:'hosted_session',provider:'claude'}}),
}
const writers=['opus','grok','devin','agy','qwen','sonnet']
const uses:Record<string,[name:string,more:string,mark:string]>={opus:['Opus 5.6','high','claude'],sonnet:['Sonnet 5.6','medium','claude'],codex:['GPT-6.3-Astra','medium','openai'],grok:['Grok 4.7','','grok'],agy:['Gemini 4 Neon','low','gemini'],
  devin:['SWE 2.1','max','devin'],glm:['GLM 5.4','','zai'],qwen:['Qwen Coder 30B','','qwen'],local:['Gemma 12B','','gemma']}
for(const [id,[name,more,mark]] of Object.entries(uses))workers[id].uses={name,more:more||null,words:(name+' '+more).trim(),title:(name+' '+more).trim(),exact:true,mark,model:'id-of-'+id,effort:more||null,fast:false,from:{model:'tool'}} satisfies Uses

const windows={'claude-week':reading(5400,7*day,2*day+4000),'claude-short':reading(8100,5*hour,2*hour),'codex-primary':reading(0,7*day,3*day),'grok-week':reading(3100,7*day,4*day),
  'google-week':reading(7700,7*day,6*day),'google-short':reading(600,5*hour,hour),'devin-pro-week':reading(9200,7*day,5*day),'glm-week':reading(10000,7*day,6*day)}
// The longest limit of a plan keeps what it had left at each reset. A week nobody read stays unknown.
windows['claude-week']={...windows['claude-week'],at_resets:{last_bps:300,average_bps:800,under_goal:false,read:3,unread:1}}
windows['codex-primary']={...windows['codex-primary'],at_resets:{last_bps:0,average_bps:400,under_goal:true,read:4,unread:0}}
windows['google-week']={...windows['google-week'],at_resets:{last_bps:null,average_bps:null,under_goal:null,read:0,unread:0}}
const limit=(id:keyof typeof windows,name:string,more:Partial<Limit>={}):Limit=>{const left=windows[id].observed_remaining_bps!;return {id,name,state:left?'current':'used_up',percent_left:left/100,resets_at:windows[id].reset_at!,read_at:now-40,...more}}
const accounts:Account[]=([['claude','Claude subscription','Anthropic','claude-code',['opus','sonnet','claude-cloud'],[limit('claude-short','5 hours',{lasts_until_reset:true}),limit('claude-week','Weekly',{lasts_until_reset:true,tightest:true})]],
  ['openai','Codex subscription','OpenAI','codex',['codex'],[limit('codex-primary','Weekly',{tightest:true})]],['xai','Grok subscription','xAI','grok',['grok'],[limit('grok-week','Weekly',{tightest:true,runs_out_at:now+32*hour})]],
  ['google','Antigravity','Google','antigravity',['agy'],[limit('google-short','5 hours',{tightest:true,runs_out_at:now+14*minute}),limit('google-week','Weekly')]],['cognition','Devin','Cognition','devin',['devin'],[limit('devin-pro-week','Weekly',{lasts_until_reset:true,tightest:true})]],
  ['zai','GLM Lite subscription','Z.ai','zai',['glm'],[limit('glm-week','Weekly',{tightest:true})]],['studio','studio',undefined,'qwen',['qwen'],[]],['cedar','cedar',undefined,'gemma',['local'],[]]] as [string,string,string|undefined,string,string[],Limit[]][])
  .map(([id,name,maker,mark,workers,limits])=>({id,name,maker,mark,workers,limits,kind:maker?'Subscription':'Local model',state:id==='zai'?'signed_out':id==='openai'?'used_up':'ready',groups:[id]}))
for(const a of accounts)if(a.maker)for(const id of a.workers)Object.assign(workers[id],{account:a.name,provider:{'claude-code':'claude',antigravity:'agy',zai:'glm'}[a.mark!]??a.mark})
// One keeps a part for the person, and one gives only what would be lost.
for(const a of accounts)if(a.maker)a.may_use={...a.id==='claude'?{how:'share',percent:80,own:true,says:'Up to 80%'}:a.id==='google'?{how:'leftover',own:true,says:'Only what would be lost, nothing now'}:{how:'all',own:false,says:'Everything'}}
// Three that no worker belongs to: an old reading, one that was never read, and one without a limit.
accounts.push({id:'claude-duet',name:'Claude Duet',kind:'Persistent agent',maker:'Anthropic',mark:'claude-duet',state:'old',groups:[],workers:[],limits:[{id:'duet-week',name:'Weekly credit',state:'old',percent_left:74,resets_at:now+2*day,read_at:now-21*hour,tightest:true}]},
  {id:'openai',name:'OpenAI organization',kind:'Organization',maker:'OpenAI',mark:'openai',state:'unread',fix:'page',groups:[],workers:[],limits:[{id:'openai-grant',name:'Credit',state:'unread',tightest:true}]},
  {id:'chatgpt-dot',name:'OpenAI Dot',kind:'Persistent agent',maker:'OpenAI',mark:'chatgpt-dot',state:'no_limit',groups:[],workers:[],limits:[]})

const areas=['csv-import','date-parser','search','invoices','login','export','tax-rules','printer','undo','shortcuts','backup','calendar','attachments-of-old-messages','themes','units']
const job=(i:number,status:string,ago:number,more:Partial<Job>={}):Job=>{
  const id=(i%4===3?'judge':'improve')+'-main-'+pick(areas,i)+'-'+(480-i)
  return {id,run:'q-'+id,pool_sha256:hash,status,action:null,writer:null,units:0,handoffs:0,priority:0,submitted_ns:(now-ago-900)*1e9,updated_at:now-ago,
    pending:false,binding:sha(i),candidate_sha256:null,evidence_recorded:false,learned:false,reason:null,...more}
}
const running=Array.from({length:7},(_,i)=>job(i,'running',30+i*50,{writer:pick(writers,i),units:1,calling:i===5?undefined:{workers:[pick(writers,i)],role:i%4===3?'reader':'writer',step:1+i%2,at:now-40-i*70}}))
const waiting=Array.from({length:9},(_,i)=>job(7+i,'queued',20+i*8,{why:i%3?'Waits for opus, which is busy but should deliver in about '+(1+i)+' min, sooner than qwen, which has room (4 min).':'Everyone who may do it is busy.'}))
const over=Array.from({length:70},(_,i)=>job(20+i,i%11===4?'failed':'verified',90+i*i*22,{writer:pick(writers,i*5+2),uses:workers[pick(writers,i*5+2)].uses,units:1+i%3,candidate_sha256:i%11===4?null:sha(i),evidence_recorded:true}))
const jobs=[...running,...waiting,job(16,'held',400,{writer:'agy',units:2,reason:'execution_error'}),{...job(17,'verified',700,{writer:'opus',units:2,notes:2}),id:'fix-the-rounding-of-totals'},...over]
const pull='https://github.com/example/workshop/pull/', session='https://claude.ai/code/session_'
const issues:Issue[]=[{id:52,title:'search: Compare the code with its own comments, help text and documentation',status:'A session works on it.',by:'claude-cloud',session:session+1},
  {id:49,title:'invoices: Find one failure this code handles badly',status:'The checks on GitHub have not finished.',by:'claude-cloud',session:session+2,pull:pull+53},
  {id:31,title:'printer: Say what a page costs',status:'It comes from a copy of the project. A worker would merge it: It says what each page costs, and its test fails without the change.',by:'@newcomer',pull:pull+50},
  {id:27,title:'units: Find one real defect',status:'It is taken.',by:'@workshop dot'},{id:12,title:'The export forgets the last row',status:'Open for others.'}]
/** What two sessions of the same agent do on its maker's computers. */
const away=issues.slice(0,2).map((issue,i)=>({...job(92+i,'running',i*400+130,{writer:'claude-cloud',units:1,calling:i?undefined:{workers:['claude-cloud'],role:'writer',step:1,at:now-1100}}),pool_sha256:undefined,away:issue}) as unknown as Job)
const solo=Object.fromEntries(Object.keys(workers).map(writer=>[writer,{readers:[],writer}]))
const slots=(billing:string,used:number,limit:number,windows:string[]=[])=>({active:1,slots:4,used,limit,billing,windows,expires_at:null,paused_until:null})
const inbox:Inbox={done:[],always:kinds.map((k,i)=>({...k,on:!i})),entries:several.map(e=>({...e,since:e.since&&e.since+now-today}))}
export const snapshot:Snapshot={...head,inbox,all_in:true,live:true,status:'ok',message:'',next:'',pending_reservations:0,updates:2,collectors:{},
  accounts,windows,may_use:{how:'all'},
  leftovers:{yes:{projects:['ashlrai/spool'],most:50,open:3,accounts:['claude','google']},runs:true,landed:2,open:1,tried:4,took:{claude:6.4,google:2.1},
    welcome:'Your first change is in ashlrai/spool: Say which file is missing. You are the 12th person whose change landed there. Thank you! Come and meet the others: https://discord.gg/rtBcPuDJxG',
    latest:[['Name the account in the note about a reset','open','Opus 5.6'],['Say which file is missing','landed','Opus 5.6'],['Sort computers by name','landed','Gemini 4 Neon'],['Keep the filter after a restart','check_failed','Gemini 4 Neon']].map(([title,state,model],i)=>
      ({at:now-hour*(i+1)*9,repo:'ashlrai/spool',issue:300+i,title,account:'claude',agent:'claude',model,state,...i<3&&{url:'https://github.com/ashlrai/spool/pull/'+(320+i)}}))},
  groups:{claude:slots('subscription',420,9000,['claude-week','claude-short']),openai:slots('subscription',610,9000,['codex-primary']),xai:slots('subscription',120,9000,['grok-week']),
    google:slots('subscription',75,9000,['google-week','google-short']),'claude-cloud':slots('subscription',9,100,['claude-week']),cognition:slots('subscription',40,9000,['devin-pro-week']),zai:slots('subscription',0,9000,['glm-week']),studio:slots('local',900,0),cedar:slots('local',300,0)},
  workers,disabled_workers:{haiku:{billing:'subscription',group:'claude',remote:false,windows:['claude-week']}},
  actions:{...solo,team:{writer:'opus',readers:['grok','agy']}},eligible_actions:{opus:funding,grok:funding,qwen:funding,team:funding},mix:{calls:{opus:310,grok:120,devin:64,agy:90,qwen:210}},
  queue:{counts:{running:7,queued:9,held:1,verified:64,failed:7},all_counts:{},units:140,consumer_active:true,stopping:false,paused:false,kept:{error:null},other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:now-90,jobs,away}}

/** A model with every effort that its tool has, and each of them again in fast mode where it has that. */
const model=(worker:string,name:string,mark:string,usual?:string,quick=false):Model=>({name,mark,ways:(quick?[undefined,true]:[undefined]).flatMap(fast=>
  (usual?['low','medium','high','extra high','max']:[undefined]).map(effort=>({worker,pick:{model:name.toLowerCase(),effort,fast},effort,fast,usual:!fast&&effort===usual})))})
const account=(name:string,mark:string,worker:string,percent_left:number,days:number,models:Model[]):Account=>({id:worker,name,mark,kind:'Subscription',state:percent_left?'ready':'used_up',groups:[],workers:[worker],models,
  limits:[{id:worker,name:'Weekly',state:percent_left?'current':'used_up',percent_left,resets_at:now+days*day,tightest:true}]})
/** The same factory with what each account has left and which models it offers. */
export const offered:Snapshot={...snapshot,workers:{...workers,codex:agent('openai',[]),agy:agent('google',['google-short'],{state:'blocked',blocked:'quota exhausted in window google-short'})},accounts:[
  account('Claude subscription','claude-code','opus',54,2,[model('opus','Opus 5.6','claude','high'),model('opus','Sonnet 5.6','claude','high'),model('opus','Haiku 5.5','claude')]),
  account('Codex subscription','codex','codex',31,3,['GPT-6.3-Astra','GPT-6.2-Astra','GPT-6.2-Sol','GPT-6.1 Terra','GPT-6-Astra','GPT-6-Luna'].map(name=>model('codex',name,'openai','medium',true))),
  account('Grok','grok','grok',69,4,[model('grok','Grok 4.7','grok'),model('grok','Grok 4.6','grok')]),account('Antigravity','antigravity','agy',0,.1,[model('agy','Gemini 4 Neon','gemini','low')]),
]}

const call=(worker:string,at:number,took:number|null,more:Partial<ActivityCall>={}):ActivityCall=>({worker,role:'writer',step:1,start:now-at,end:took===null?null:now-at+took,elapsed_ms:took&&took*1000,notes:0,outcome:took===null?'working':'replied',...took!==null&&{uses:workers[worker].uses?.words},...more})
const activity={as_of:now,since:now-hour,unreadable:0,truncated:false,hands_stopped:false,runs:[
  ...running.map((j,i)=>({run:j.run,job:j.id,status:'running',units:1,marks:[],calls:j.calling?[call(j.writer!,now-j.calling.at,null,{role:j.calling.role,step:j.calling.step,...i%3!==2&&{tokens:90_000+i*31_000,billing:'subscription',...i%3===0&&{micro_usd:120_000+i*70_000}}})]:[call(j.writer!,400,320)],
    ...i===2&&{hands:{app:'Safari',at:now-12,actions:14}}})),
  ...over.slice(0,22).map((j,i)=>({run:j.run,job:j.id,status:j.status,units:j.units,calls:[call(j.writer!,220+i*140,110+i*9,{tokens:120_000,micro_usd:210_000,billing:'subscription',outcome:i%7===3?'quota':'replied'})],marks:[{at:now-100-i*131,kind:j.status==='failed'?'failed' as const:'passed' as const,step:1}]}))]}
const steps=[['thinking',0,21_000],['reading',21_000,22_000,'src/dates.py'],['searching',22_000,24_000,'def parse'],['reading',24_000,25_000,'tests/test_dates.py'],['editing',25_000,71_000,'src/dates.py'],
  ['testing',71_000,96_000,'python -m pytest tests/test_dates.py'],['editing',96_000,120_000,'src/dates.py'],['testing',120_000,141_000,'python -m pytest'],['replying',141_000,150_000]] as const
const trace=(run:string):Trace[]=>{
  const calls=[{...call('opus',400,150),tokens:182_400,micro_usd:314_000,billing:'subscription',truncated:false,steps:steps.map(([kind,at,end,target],n)=>({n,kind,at,end,target,failed:n===5}))} as TraceCall,
    {...call('grok',240,60,{role:'reader',step:1}),tokens:41_000,micro_usd:38_000,billing:'subscription',truncated:false,steps:[{n:0,kind:'reading',at:0,end:20_000,target:'the patch'},{n:1,kind:'replying',at:20_000,end:60_000}]} as TraceCall]
  return [{event:'run_started',at:now-420,seq:1,run,detail:{},calls},...['worker_started','worker_finished','verification_finished'].map((event,i)=>({event,at:now-400+i*150,seq:2+i,run,detail:{worker:'opus',step:1,...i===2&&{passed:true}}}))]
}

const sample=(host:number,ago:number):ComputeSample=>({version:1,platform:host===2?'linux':host===1?'windows':'macos',observed_at:now-ago,sample_ms:250,cpu_threads:[18,12,32][host],cpu_busy_bps:[6100,2400,8800][host]-ago%7*300,load_1m:[11,2.5,29][host],
  model:['MacBook Pro, M5 Max','Studio Box, Ryzen 9','ThinkPad T14, Ryzen 7'][host],processor:['M5 Max','Ryzen 9','Ryzen 7'][host],spool:'0.4.0',
  ram_available_bytes:(21-ago%5)*gb,ram_total_bytes:64*gb,compressed_bytes:gb,swap_total_bytes:2*gb,swap_used_bytes:0,swap_in_bytes_per_sec:0,swap_out_bytes_per_sec:0,commit_limit_bytes:null,commit_used_bytes:null,
  disk_free_bytes:40*gb,disk_available_bytes:[29,310,120][host]*gb,disk_total_bytes:512*gb,disk_pressure:host?'normal':'elevated',memory_pressure:'normal',pressure:host===2?'elevated':'normal'})
const hosts=['local','studio','cedar'], each=<T,>(make:(host:number)=>T)=>Object.fromEntries(hosts.map((id,host)=>[id,make(host)]))
const compute={...head,machines:each(host=>({sample:sample(host,20),workers:[['opus','grok','agy'],['qwen'],['local']][host],fresh:true,scan_failed:false,trend:Array.from({length:30},(_,i)=>sample(host,(30-i)*60)),
  disk_forecast:host?null:{bytes_per_hour:3*gb,full_at:now+9*hour},
  does:['checks and builds on 6 cores','2 runs from here','nothing from here'][host],
  could_take:['8 cores','3 cores','nothing, it is busy'][host],
  last_hour:host?['','2 checks and 1 proof in 18m','nothing'][host]:undefined,
  idle_models:host?[]:['oMLX holds 19.3 GB of memory and has not worked for 3h 12m. With an Idle Timeout in its settings it gives that back by itself.']})),
  spool:{cores_in_use:6,cores_allowed:14,cores_left:4,work_waits:false}}
const tool=(current:string|null,available:string|null=current,manager='npm')=>({manager,current,available,state:!current?'missing':current===available?'current':'available',detail:current===available?'':'newer_release',observed_at:now-900})
const software=(host:number)=>({version:1,observed_at:now-900,platform:host===2?'linux':'macos',tools:{codex:tool('1.2.3',host?'1.2.3':'1.2.4'),claude:tool('2.1.350','2.1.354','native'),grok:tool('0.9.1'),gemini:tool(null),ollama:tool('0.21.0','0.21.0','homebrew-formula')}})
const item=(id:string,auth:string,tools:number|null=null)=>({id,enabled:true,callable:null,reachable:null,auth,tools})
const integrations={...head,machines:each(host=>({scan_failed:false,software:software(host),connectors:{version:1,observed_at:now-900,refresh:false,sources:{
  codex_apps:{state:'ok',other:0,items:[item('gmail','signed_in'),item('linear','signed_out')]},codex_mcp:{state:'ok',other:1,items:[item('playwright','unknown',21),item('context7','unknown',2)]},
  codex_plugins:{state:'missing',other:0,items:[]},claude_plugins:{state:'ok',other:0,items:[item('github','unknown')]},node_sdks:{state:'ok',other:0,items:[item('openai','unknown')]},python_sdks:{state:host?'offline':'ok',other:0,items:[]}}}}))}
const signedIn=(state:string,...workers:string[])=>({state,evidence:'status',workers})
const accessReport={...head,machines:each(host=>({scan_failed:false,fresh:true,observed_at:now-600,platform:host===2?'linux':'macos',providers:{claude:signedIn('signed_in','opus','sonnet'),codex:signedIn(host?'signed_out':'signed_in','codex'),
  grok:signedIn('signed_in','grok'),agy:signedIn('signed_in','agy'),devin:signedIn(host?'missing':'signed_in','devin'),gemini:signedIn('missing')}}))}
const topology={...head,nodes:[...hosts.map(id=>({id:'host:'+id,kind:'host',label:id,state:'fresh',observed_at:now-60,evidence:['observed']})),
  ...['codex','claude','grok','ollama'].map(id=>({id:'tool:local:'+id,kind:'tool',label:id,provider:id,surface:'cli',state:id==='codex'?'signed_out':'signed_in',evidence:['found'],observed_at:now-900})),
  {id:'channel:dot',kind:'channel',label:'dot',state:'configured',evidence:[]},{id:'agent:planner',kind:'agent',label:'Planner',provider:'openai',surface:'agent',state:'observed',observed_at:now-300,evidence:[]}],
  edges:[...['codex','claude','grok','ollama'].map(id=>({from:'tool:local:'+id,to:'host:local',relation:'runs_on'})),{from:'agent:planner',to:'channel:dot',relation:'uses'}]}

const did=(kind:string,worker:string,model:string,jobs:number,succeeded:number,usual_ms:number,state:Did['state']='used'):Did=>({kind,worker,model,state,jobs,succeeded,usual_ms})
const models={...head,offered:[],work:[did('improve-rs','opus','Opus 5.6 high',200,177,36_000),did('improve-rs','opus','Opus 5.6 extra high',7,6,58_000,'tried'),did('improve-rs','opus','Opus 5.5 high',90,61,71_000,'left'),
  did('review','opus','Opus 5.6 high',200,199,11_000),did('improve-py','grok','Grok 4.7',58,41,540_000)]}
const providers={...head,settings:{grok_build:{configured:true}},machines:each(host=>host?null:{version:1,observed_at:now-600,cloud:null,grok:{version:1,observed_at:now-600,cli:'ok',cli_version:'0.9.1',usage:'missing',used_percent:null,reset_at:null,cloud_key:false,billing:'unknown'},
    devin:{version:1,observed_at:now-600,plan:'Pro',other:0,families:[{id:'made-up',tiers:{low:['made-up-small'],high:['made-up-large','made-up-larger']}}]}}),
  accounts:Object.fromEntries(Object.entries(snapshot.groups).map(([id,g])=>[id,{billing:g.billing,slots:g.slots,active:g.active,spent:g.used,limit:g.limit,windows:Object.fromEntries(g.windows.map(w=>[w,snapshot.windows[w]])),
    workers:Object.fromEntries(Object.entries(workers).filter(([,w])=>w.group===id).map(([name,w])=>[name,{enabled:true,host:w.peer??'local',model:w.model,windows:w.windows,included_only:true}]))}]))}

const stats=(n:number)=>({runs:n,reader_runs:n>>2,writer_runs:n,calls:n*2,writer_calls:n+(n>>1),reader_calls:n>>1,replies:n*2,checks:n,verified:Math.floor(n*.9),units:n*2,previous_calls:n,handoffs:n>>4,handoffs_in:n>>5,handoffs_out:n>>5,
  quota_pauses:n>>5,rejected:n>>4,uncertain:0,tokens:n*21_000,token_samples:n,latency_samples:n,p50_ms:74_000+n*40,p95_ms:310_000})
// What work cost: tokens, millionths of a dollar and jobs that passed, of which each took what failed too.
const costs=(tokens:number,micro:number,finished:number,lost=micro*.12,kind='included_micro_usd')=>({calls:finished+(finished>>2)+1,tokens,[kind]:Math.round(micro),...finished&&{finished,per_finished_micro_usd:Math.round(micro/finished),
  per_finished_added_lines:18+finished%23,per_finished_removed_lines:finished%7},lost_micro_usd:Math.round(lost),from_cache_bps:9140})
const spend=(days:number)=>({summary:'',total:{...costs(212e6,184.2e6,601,21.4e6),paid_micro_usd:3.1e6,unpriced_calls:41},outcomes:{},per_finished_change:{},
  accounts:{claude:costs(98e6,96.1e6,262),openai:costs(41e6,52.3e6,131),xai:costs(22e6,19.7e6,98),google:costs(48e6,16.1e6,92),mistral:costs(3e6,3.1e6,18,2e5,'paid_micro_usd'),cognition:{calls:41,finished:29,unpriced_calls:41}},
  models:([['Opus 5.6 high','claude','claude-opus-5-6','high',costs(82e6,88.4e6,214)],['GPT-6.3-Astra extra high, fast','openai','gpt-6.3-astra','xhigh',costs(41e6,52.3e6,131)],['Grok 4.7','grok','grok-4.7',null,costs(22e6,19.7e6,98)],
    ['Gemini 4 Neon low','gemini','gemini-4-neon-low','low',costs(48e6,16.1e6,92)],['Sonnet 5.6 high','claude','claude-sonnet-5-6','high',costs(14e6,7.5e6,48)],['Devstral Medium','mistral','devstral-medium-latest',null,costs(3e6,3.1e6,18,2e5,'paid_micro_usd')],
    ['Haiku 5.5','claude','claude-haiku-5-5',null,costs(2e6,2e5,0)],['SWE-2.1 high','devin','swe-2-1-high','high',{calls:41,finished:29,unpriced_calls:41}]] as const).map(([name,mark,model,effort,row])=>({name,mark,model,effort,...row})),
  jobs:{improve:costs(121e6,117e6,298),review:costs(71e6,52.6e6,281,3e6),leader:costs(20e6,14.6e6,0,1e6)},per_landed_change:{landed:148,included_micro_usd:1.12e6,added_lines:24,removed_lines:3},
  unpriced:{'The tool told nothing.':{unpriced_calls:41}},days:Array.from({length:days},(_,i)=>({...costs(3e7,(14+(i*37)%23)*1e6,60,(1+(i*5)%7)*7e5),day_start:(Math.floor(now/day)-days+1+i)*day}))})
const analytics=(days:number)=>({...head,spend:spend(days),days,since:now-days*day,workload:stats(900),current:stats(900),previous:stats(640),lead:stats(4),trend:Array.from({length:days},(_,i)=>({...stats(60+(i*37)%90),day_start:(Math.floor(now/day)-days+1+i)*day})),
  workers:Object.fromEntries(writers.map((id,i)=>[id,stats(300>>i)])),groups:Object.fromEntries(['claude','xai','google','cognition','studio'].map((id,i)=>[id,stats(320>>i)])),models:Object.fromEntries(['claude-made-up-5','qwen-coder-30b'].map((id,i)=>[id,stats(300>>i)])),
  coverage:{records:900,unreadable:0,truncated:false,ungrouped_calls:0,unmodeled_calls:0,unattributed_units:0},
  way:{says:'A change takes 65 min from the idea to main. The longest part is waiting for the pull request before it, 20 min.',
    does:'The loop is shortening waiting for the pull request before it.',
    from:'The average of 18 changes in the last day',longest:'sending',
    parts:[
      {part:'idea',what:'waiting for its turn',share_bps:308,mean_ms:120_000,slowest:[{job:job(0,'',0).id,ms:240_000},{job:job(1,'',0).id,ms:180_000}]},
      {part:'place',what:'waiting for an agent with room',share_bps:1231,mean_ms:480_000,slowest:[{job:job(2,'',0).id,ms:900_000},{job:job(4,'',0).id,ms:720_000}]},
      {part:'agent',what:'the work of its agent',share_bps:2308,mean_ms:900_000,slowest:[{job:'fix-the-rounding-of-totals',ms:1_500_000},{job:job(5,'',0).id,ms:1_200_000}]},
      {part:'proof',what:'its own test',share_bps:615,mean_ms:240_000,slowest:[{job:job(6,'',0).id,ms:360_000}]},
      {part:'again',what:'another try after that test failed',share_bps:462,mean_ms:180_000,slowest:[{job:job(8,'',0).id,ms:420_000}]},
      {part:'judge',what:'waiting for a judge and the verdict',share_bps:308,mean_ms:120_000,slowest:[{job:job(3,'',0).id,ms:300_000}]},
      {part:'landing',what:'waiting to land here',share_bps:462,mean_ms:180_000,slowest:[{job:job(9,'',0).id,ms:240_000}]},
      {part:'sending',what:'waiting for the pull request before it',share_bps:3077,mean_ms:1_200_000,slowest:[{job:job(10,'',0).id,ms:2_400_000},{job:job(11,'',0).id,ms:1_800_000},{job:job(12,'',0).id,ms:1_500_000}]},
      {part:'repair',what:'sending it again after a failed check or a conflict',share_bps:308,mean_ms:120_000,slowest:[{job:job(13,'',0).id,ms:300_000}]},
      {part:'computer',what:'waiting for a computer at GitHub',share_bps:462,mean_ms:180_000,slowest:[{job:job(14,'',0).id,ms:360_000}]},
      {part:'github',what:'the checks at GitHub',share_bps:462,mean_ms:180_000,slowest:[{job:job(15,'',0).id,ms:300_000}]},
    ]},
  places:{says:'The places of the agents were at work for 37% of the 9h 12m that the queue ran in the last day. Most of the rest, 31%: no job was waiting.'}})
const traceSummary={...head,since:now-7*day,runs:420,unreadable:0,truncated:false,
  workers:Object.fromEntries(writers.map((id,i)=>[id,{calls:300>>i,traced:280>>i,ms:(9-i)*hour*1000,time:{thinking:(4-i%3)*hour*900,editing:hour*700,testing:hour*1200,reading:hour*300,waiting:i*hour*150},untold_ms:hour*90}])),
  waste:[['retry','python -m pytest'],['reread','src/dates.py'],['idle',null],['failed_check',null]].map(([kind,target],i)=>({kind,worker:pick(writers,i),target,count:40-i*7,ms:(30-i*6)*minute*1000,runs:over.slice(i,i+3).map(j=>j.run)}))}

const change=(i:number,state:string,more={})=>({job:job(i,'',0).id,area:pick(areas,i),angle:'tests',at:now-i*900,asked_at:now-i*900-2700-i%5*600,state,title:pick(['Read dates with two digits for the year','Keep the order of equal results','Say which row has no price','Close the file when an export fails'],i),by:pick(writers,i),judged_by:pick(writers,i+1),...more})
const improve={...head,paused:false,running:true,waiting:9,branch:'spool/improve',landed:148,refused:21,nothing:12,broke:4,overtaken:3,granted_units:410,lines:5200,unread:{changes:7},faults:{found:9,repaired:8,open:1},
  open:running.map((_,i)=>change(i,i%4===3?'landing':'writing',{title:undefined,by:undefined,judged_by:undefined})),landings:Array.from({length:24},(_,i)=>change(20+i,'landed',{commit:'a1b2c3d4e5f6',...i<7?{judged_by:undefined}:i===8&&{fault:'A date without a year: It reads the day as the year.'}})),
  refusals:Array.from({length:6},(_,i)=>change(50+i,'refused',{why:'The test passes with the old code too, so it proves nothing.'})),
  workers:writers.map((id,i)=>({id,landed:60>>i,closed:70>>i})),areas:areas.map((id,i)=>({id,landed:20-i,closed:24-i,resting:i%6===5,missing:i===9?'src/keys.py':null})),
  delivery:{stage:'merged',commit:'a1b2c3d4e5f6',number:41,merged:40,released:'0.4.1',waits:['Keep the order of equal results','Say which row has no price'],last:{at:now-4*hour,titles:['Read dates with two digits for the year']}},
  issues:{open:issues}}

const agents=[['operator','human','spool','desktop'],['leader','leader','spool','leader'],['claude','worker','claude','cli'],['devin','worker','devin','cli'],['grok','agent','grok','grok-bot']].map(([id,role,provider,channel],i)=>({id,role,provider,channel,...role==='worker'&&{worker:id==='claude'?'opus':id,parent:'leader'},pending:i%2}))
const team={...head,enabled:true,share_all:true,revision:7,agents,memories:['handoff','style-of-tests','release-steps'].map((id,i)=>({id,author:'leader',source:'agent',revision:6-i,updated_at:now-50-i*day,bytes:130+i*400,sha256:sha(i+1)})),
  messages:[{id:'agent-update',from:'leader',to:'devin',at:now-60},{id:'incoming',from:'leader',to:'operator',at:now-620},{id:'done',from:'claude',to:'operator',at:now-9000,acknowledged_at:now-8000}]}
const bus={...head,enabled:true,share_all:true,head:9,oldest:1,agents,events:['joined','memory_saved','device_reported','queued','submitted','delivered','acknowledged','reply_verified'].map((kind,i)=>({kind,from:pick(['devin','leader','claude'],i),to:'operator',id:'m'+i,seq:i+1,at:now-900+i*100})),
  routes:[{agent:'devin',transport:'slack',state:'verified',checked_at:now-120},{agent:'claude',transport:'duet',state:'stale',checked_at:now-90_000},{agent:'grok',transport:'grok-bot',state:'configured'}],
  devices:[{agent:'devin',kind:'hosted',state:'observed',observed_at:now-8,platform:'linux',cpu_threads:12,ram_total_bytes:32*gb,disk_free_bytes:47*gb},{agent:'claude',kind:'connected',state:'reported',host:'Studio',observed_at:now-42}],
  deliveries:[{id:'one',agent:'claude',transport:'duet',state:'acknowledged',at:now-320},{id:'two',agent:'devin',transport:'slack',state:'delivered',at:now-80}]}

const news={checked_at:now-3*hour,unread:1,read:{entries:3,found:2,by:'codex',units:1},sources:['codex','claude-code','ollama'].map((id,i)=>({id,name:['Codex','Claude Code','Ollama'][i],used:true,url:'https://example.com/'+id,read_at:now-3*hour,failing:i===2,unread:i&1,latest:{title:'Release 1.'+i,at:now-4*day,url:'https://example.com/'+id}})),
  findings:[['breaking','The example flag is retired next month.','Use `--new-flag` before then.'],['feature','A call can say when its limit starts again.','Read it, so work ends before the limit does.']].map(([kind,summary,advice],i)=>({id:'finding-'+i,source:'codex',name:'Codex',title:'Release 1.'+i,at:now-4*day,url:'https://example.com/',kind,summary,advice,spool:!i,by:'codex',found_at:now}))}
const spool={answer:'0.4.1 is ready for the app. It starts once nobody uses the old one. One more computer waits.',on:true,version:'0.4.0',latest:'0.4.1',ready:'0.4.1',works:false,failed:null,registered:false,
  notes:['Jobs start twice as fast','A disk that fills up says when it is full'],computers:[{id:'local',has:'App 0.4.0, command line 0.4.0',waits:'0.4.1 is ready for the app. It starts once nobody uses the old one'},
    {id:'studio',has:'Worker 0.4.0',waits:'An agent works there'},{id:'cedar',has:'Worker 0.4.0, command line 0.4.0',waits:null}]}
const upkeep={...head,tools:['codex','claude','grok','gemini','ollama'],machines:each(software),current:'0.4.0',source_supported:true,maintaining:false,authorized:true,policy_sha256:sha(2),next_at:now+2*hour,
  policy:{version:1,pool_sha256:hash,hosts:hosts,tools:['codex','claude'],integrations:true,cleanup:true,news:true,news_readers:['codex'],spool_cli:false,spool_desktop:false,source:false,interval_hours:6},
  last:{at:now-4*hour,retry:false,releases:null,storage:{local:{freed_bytes:12*gb}},updates:{local:{status:'complete',actions:[{tool:'codex',status:'updated'}]}}},spool}
const storage={...head,machines:each(host=>({leftovers:false,since:now-2*hour,grew:{checks:3*gb},look:{version:1,observed_at:now-600,complete:true,busy:false,refused:{},kinds:{checks:{items:9,bytes:(23-host*4)*gb,removable:20*gb,freed:0},caches:{items:2,bytes:4*gb,removable:0,freed:0},work:{items:2,bytes:gb,removable:gb,freed:0},leftovers:{items:80,bytes:21*gb,removable:6*gb,freed:0}}}}))}

const keys={keys:[['OPENAI_API_KEY','api.openai.com',9],['LINEAR_API_KEY','api.linear.app',null],['MAIL_TOKEN','mail.example.com',400]].map(([name,host,used])=>({name,hosts:[host],kept:'keychain',since:now-40*day,used_at:used===null?null:now-Number(used)*minute,given:'stand_in'})),
  accounts:[{account:'mailbox',owners:['opus','grok'],email:'agents@example.com',ssh_key:null,signed_in:['mail.example.com'],problem:null}]}
const offers={...head,native:true,supported:true,state:'none',offer:null,more:([['You have a plan','Anthropic',''],['You have a plan','OpenAI','old'],['You maintain an open project','xAI','gone'],['You maintain an open project','Google','ends']] as const).map(([part,from,state],i)=>({
  part,from,name:(i<2?'Credits with a plan of ':'A plan for maintainers from ')+from,for:'Everybody whose plan is seven days old',get:'$'+(i+1)*10+' of made-up credit each month, which expires with the billing cycle',
  give:i%2?'What you send and what comes back, for training':'No data',read_at:now-(state==='old'?90:9)*24*hour,old:state==='old',until:state==='ends'?now+16*24*hour:null,gone:state==='gone'?['$30']:[]}))}
const phone={policy:{start:true,leaders:['opus']},running:true,error:null,address:'https://workshop.example.net',pairing_expires_at:null,devices:[{id:'d1',name:'Phone',login:null,chat:false,paired_at:now-9*day,seen_at:now-300},{id:'d2',name:'Tablet',login:null,chat:false,paired_at:now-2*day,seen_at:now-day}]}
const chatApps={serving:true,services:[['telegram','Telegram'],['discord','Discord'],['slack','Slack'],['email','Email']].map(([service,name],i)=>({service,name,link:i?'':'https://example.com/bot',state:i?'off':'on',problem:null,linked:i?[]:[{id:'c1',paired_at:now-day,seen_at:now-600,muted:false}]}))}
const patch='diff --git a/src/dates.py b/src/dates.py\n--- a/src/dates.py\n+++ b/src/dates.py\n@@ -4,5 +4,7 @@ def parse(text):\n     day, month, year = text.split(".")\n-    return date(int(year), int(month), int(day))\n+    year = int(year)\n+    if year < 100:\n+        year += 2000\n+    return date(year, int(month), int(day))\n'
const row=(id:string,name:string,open:boolean)=>({id,name,pool:'/work/'+name+'/pool.json',open,state:open?'working':'resting',running:open?7:0,waiting:open?9:0,finished_at:now-90})

function answer(r:Operation):unknown{
  switch(r.op){
    case 'bootstrap':return {name:'Workshop',file:'/work/workshop/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:true,autoRefresh:false,monitorCompute:true},maintenance:sha(2)}
    case 'catalog':return {open:2,covered:1,challenges:['open','open','covered'].map((status,i)=>({id:'case-'+i,title:['An empty list','A very long line','Two equal names'][i],description:'What a reader of tables does with it.',goal:'Say what is wrong instead of failing.',status}))}
    case 'history':return {unreadable:0,turns:[{id:'t1',message:'What should run next?',answer:'Nine jobs wait, most of them for Claude Opus. **Grok** and **Qwen** have room, so let them take the small ones.',at:now-900,action:'status',writer:'opus',units:1,handoffs:0,status:'verified',resume:null}]}
    case 'snapshot':return snapshot
    case 'activity':return activity
    case 'trace':return trace(r.run)
    case 'analytics':return analytics(r.days)
    case 'describe':return {family:'repair',goal:'Read dates whose year has two digits.',files:['src/dates.py','tests/test_dates.py'],writable:['src/dates.py'],resources:null,attempts:3,budget:3,guards:1}
    case 'notes':return {job:r.id,open:true,remaining:4,max_bytes:2000,notes:[{id:1,at:now-300,text:'Leave dates before 1970 as they are.',state:'sent',recipients:[{worker:'opus',role:'writer',step:1,at:now-280,replied:true}]}]}
    case 'patch':return {patch}
    case 'factories':return [row('f1','workshop',true),row('f2','website',false)]
    case 'teamRead':return {id:r.id,pool_sha256:team.pool_sha256,sha256:sha(7),text:'The export writes four digits now. Its test passes, and the **old files** stay as they are.'}
    case 'chooseMission':return {id:'round-the-totals',token:sha(8),file:'/work/workshop/mission.json',poolHash:sha(3),inputHash:sha(9),root:'/work/workshop',family:'repair',goal:'Round each total once, after it is added up.',
      files:['src/totals.py','tests/test_totals.py'],writable:['src/totals.py'],resources:null,attempts:3,budget:3,guards:1,verify:['python3','-m','unittest','tests.test_totals'],verifyFiles:['tests/test_totals.py'],guardCommands:[['python3','-m','compileall','src']]}
    case 'proposalList':return {proposals:[]}
    default:return ({traceSummary,topology,integrations,accessReport,compute,models,providers,improve,team,bus,news,upkeep,storage,keys,phone,chatApps,offers} as Record<string,unknown>)[r.op]??null
  }
}

/** What the person works on outside Spool, of which the first is where they typed last. */
export const beside={version:1,as_of:now,on:true,sessions:[
  {id:'chat-1',tool:'Claude Code',mark:'claude-code',app:'desktop',folder:'website',title:'New prices on the website and in the shop',since:now-3*hour,seen:now-20,asked:now-130,agents:3,working:true,steered:true},
  {id:'chat-2',tool:'Codex',mark:'codex',app:'terminal',folder:'shop',since:now-hour,seen:now-1500,asked:now-1600,agents:0,working:false}]}
/** The same factory while nothing in it needs a person. */
export const calm={snapshot:{...snapshot,inbox:{...inbox,entries:[],decided:[
  {id:'asks-quiet.1',n:1,says:'Answered quiet-option',text:'quiet',why:'The job asked which name the option should get.',undo:true,at:now-120},
]}}}
/** The same factory with an address of one persistent agent, and what was said with it: what went out, an answer, what is only a note, what did not go out and what nobody knows. */
export const talked={snapshot:{...snapshot,accounts:accounts.map(a=>a.id==='chatgpt-dot'?{...a,teammate:{kind:'chatgpt-dot',state:'idle' as const,open:[],checked_at:now-minute,talk:'dot',
  seen:'Pushed to #12',seen_at:now-5*hour,url:'https://github.com/example/workshop/pull/12'}}:a)},talk:{with:'dot',lines:[
  {at:now-26*hour,by:'spool',text:'This is Spool. The next one for you is issue #12 of example/workshop\nhttps://github.com/example/workshop/issues/12\n\nIt goes like the one before: write "Taking this. dot" there first, prove the change with a check that fails without it, begin the text of the pull request with "Closes #12", and watch it until it is merged.',
    issue:12,project:'example/workshop',step:'hand',sent:true},
  {at:now-25*hour,by:'dot',text:'On it. Is the short name of the option fine?',step:'hand',sent:null},
  {at:now-5*hour,by:'spool',text:'Issue #12 is closed.',issue:12,project:'example/workshop',step:'done',sent:null,note:true},
  {at:now-2*hour,by:'spool',text:'This is Spool. Issue #12 is closed, thank you. Nothing else is ready for you now. I write when there is.',issue:12,project:'example/workshop',step:'done',sent:null},
  {at:now-9*minute,by:'you',text:'Take the short name.',step:'done',sent:false,why:'macOS did not let Spool write in Messages. Allow it in System Settings, under Privacy & Security, Automation.'},
] satisfies (TalkLine&{step:string})[]}}
/** The same factory before its person gave leftovers to anybody. */
export const keeps={snapshot:{...snapshot,leftovers:null}}
/** Two things stand still in it, and one of them holds up most agents. */
export const stuck:Still[]=[
  {id:'landing-main-1',kind:'landing',key:'main',since:now-40*minute,places:6,what:'Nothing landed for 40 minutes',
    says:'Nothing landed for 40 minutes: these checks failed with it: style. Spool set that change aside and goes on with the others.'},
  {id:'worker-qwen-1',kind:'worker',key:'qwen',since:now-22*minute,places:1,what:'qwen gave no answer for 22 minutes',
    says:'qwen gave no answer for 22 minutes: its last 4 calls broke off. Others get its jobs, and now and then one job tries it again.'}]
/** Opens the app in this factory. Some answers can be others, and so can the time. */
export async function demo(page:Page,others:Record<string,unknown>={},at=now){
  await page.clock.setFixedTime(at*1000)
  await page.exposeFunction('demoFactory',({request:r}:{request:Operation})=>r.op in others?others[r.op]:answer(r))
  await page.addInitScript(()=>{
    const shell=window as unknown as {demoFactory:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(_:string,frame:unknown)=>shell.demoFactory(frame)}})
  })
  await page.goto('/')
}
