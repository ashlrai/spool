export type TopologyNode = {
  id:string; kind:string; label:string; provider?:string; state:string; evidence:string[]
  /** What a tool, key or agent is. Other nodes have none. */
  surface?:'cli'|'app'|'local'|'sdk'|'mcp'|'plugin'|'api'|'agent'
  observed_at?:number; remaining_bps?:number; reset_at?:number; active?:number
}
export type TopologyEdge = {from:string; to:string; relation:string}
export type TopologyReport = {version:1; as_of:number; pool_sha256:string; nodes:TopologyNode[]; edges:TopologyEdge[]}

export type Page = 'overview'|'live'|'queue'|'changes'|'agents'|'usage'|'compute'|'integrations'|'routes'|'memory'|'network'|'analytics'|'spend'|'improve'|'updates'|'community'
export type Access = {trusted:boolean; allIn:boolean; autoRefresh:boolean; monitorCompute?:boolean; monitorOffers?:boolean; redeemFree?:boolean}
export type GrantSource = 'anthropic'|'openai'
export type Workspace = {name:string; file:string; token:string; access: Access; maintenance?:string|null;
  grokBinding?:string|null; grantBindings?:Partial<Record<GrantSource,string>>;
  /** The pool that each grant was reviewed for. */
  grantPools?:Partial<Record<GrantSource,string>>; changed?:Changed}
/** What is different in a pool file since this person allowed it: agents, accounts and plans by their ID. */
export type Changed = Partial<Record<'added'|'removed'|'commands'|'higher'|'other',string[]>>
/** The numbers are null if this Spool cannot read the pool, also while a newer one works with it. */
/** A pool that Spool cannot read: not yet, or because it was denied. `folder` is one that macOS asks about. */
export type Barred = {id:string; name:string; folder:string|null; denied:boolean}
/** What comes of opening a factory. */
export type Opened = Workspace|{barred:Barred}|null
export type FactoryRow = {id:string; name:string; pool:string; open:boolean; state:'working'|'resting'|'unreadable'|'unread'; running:number|null; waiting:number|null; finished_at:number|null; says?:string}
export type NativeUsage<S extends 'grok'|GrantSource> = {
  version:1; source:S; pool_sha256:string; binding_sha256:string; window:string; native:boolean
  status:'ready'|'observed'|'unavailable'|'not_due'|(S extends GrantSource?'inactive':never)
  interval_seconds:number; as_of:number; next_at:number; observed_at:number|null
  available:boolean; remaining_bps:number|null; reset_at:number|null
}
export type Maintenance = {fleet:boolean; tools:string[]; integrations:boolean; cleanup?:boolean; news?:boolean; newsReaders?:string[]; keepImprove?:boolean; spoolCli:boolean; spoolDesktop:boolean; source:boolean; intervalHours:number}
export type Grant = {free_slots:number; funded:number; paused:boolean; spend_by:number|null; next_hour:number|null;limiting_windows:string[]; limiting_groups:string[]}
export type GrantCheck = {binding_sha256:string; checked_at:number; status:'observed'|'inactive'|'unavailable'; interval_seconds:number}
/** What a plan had left at its last reset, and on average over four weeks. An unread reset is `null`, not zero.
 * What was read long before it is the most that can have been left. */
export type AtResets = {last_bps:number|null; last_at_most?:boolean; average_bps:number|null; average_at_most?:boolean; under_goal?:boolean|null; read?:number; unread?:number; says?:string}
export type Reading = {kind:string; limit:number; seconds?:number; used:number|null; remaining:number; observed_at:number|null; observed_remaining_bps:number|null; reset_at:number|null; expires_at:number|null; expired:boolean; error:string|null; valid_until:number|null;
  /** Whether its time begins with the first request, and there was none yet. The end it names only stands in. */
  unbegun?:boolean
  unavailable_at?:number|null; grant_check?:GrantCheck|null; reads?:boolean; doubt?:boolean; forecast?:unknown; at_resets?:AtResets|null}
export type WorkerInfo = {billing:string; group:string; remote:boolean; windows:string[]; peer?:string|null
  kind?:'cli'|'local_api'|'api'|'worker'|'external'; provider?:string|null; tool?:string|null; model?:string|null
  uses?:Uses|null; account?:string|null}
/** What an agent works with, in the engine's words: "Opus 5.6 high" is the name "Opus 5.6" and more, "high". */
export type Uses = {words:string; name:string; more?:string|null; exact:boolean; mark?:string|null; model?:string|null; effort?:string|null; fast:boolean
  /** One line that names this agent and no other one, if its model is known at all. */
  title?:string|null; from:Partial<Record<'model'|'effort'|'fast','tool'|'command'|'settings'|'list'|'default'|null>>}
/** What runs out on an account and starts over, or ends. */
export type Limit = {id:string; name:string; state:'current'|'used_up'|'old'|'started_over'|'ended'|'unread'|'blocked'; percent_left?:number; units_left?:number; units?:number;
  resets_at?:number; ends_at?:number; read_at?:number; tried_at?:number; lasts_until_reset?:boolean; runs_out_at?:number; counted_by_spool?:boolean; note?:string; help?:string
  /** Of a credit in dollars, and whether Spool counted on from what a person read. */
  dollars_left?:number; dollars?:number; estimated?:boolean; monthly?:boolean; next_dollars?:number; next_at?:number
  /** The workers it holds for, where that is not all of them. */
  only_for?:string[]; tightest?:boolean}
/** What somebody pays for, was given or owns. The engine names it and its limits. */
/** How much Spool may use. `own` is a choice for this account alone, and `lost_until` when what is given now would be lost. */
export type MayUse = {how:'all'|'share'|'leftover'; percent?:number; until?:number; own?:boolean; lost_until?:number; says?:string}
/** One job that an agent did for another project. */
export type Contribution = {at:number; repo:string; issue:number; title:string; account:string; agent:string; model:string; url?:string; state:string
  /** Who waits there for whom, while it is open. */
  waits?:{on:'you'|'spool'; why:string}}
export type Yes = {projects:string[]; most:number; open:number; accounts:string[]; answers?:boolean}
export type Leftovers = {yes:Yes|null; runs:boolean; welcome:string|null;
  landed:number; open:number; tried:number; took:Record<string,number>; latest:Contribution[]}
export type Account = {id:string; name:string; kind:string; maker?:string; mark?:string; tool?:string; about?:string; state:string; note?:string; paused_until?:number
  /** What helps, where it is signed out or nobody ever read a number of it. */
  needs_key?:string; fix?:'key'|'credit'|'turn_on'|'sign_in'|'refresh'|'offers'|'page'|'program'|'agent'
  /** How a persistent agent is, and the account it draws from. */
  teammate?:Teammate; uses?:string
  /** What a job takes of it, in a sentence, and from how many jobs somebody knows that. */
  cost?:{says:string;jobs?:number;seconds_per_job?:number}
  /** What the model of each worker on a computer of one's own takes there, as far as somebody saw it. */
  sizes?:Record<string,{disk_bytes?:number;memory_bytes?:number}>
  may_use?:MayUse; free_reset?:{use_by:number;read_at:number}; groups:string[]; workers:string[]; limits:Limit[]; models?:Model[]}
/** A session that the person has with an agent outside Spool. The one they typed in last is steered. */
export type Outside = {id?:string; tool:string; mark:string; app?:'desktop'|'terminal'|'editor'; folder:string; workbench?:string; title?:string
  since:number; seen:number; asked?:number; agents:number; working:boolean; steered?:boolean}
/** A short-lived owner-local assertion about externally started cloud activity. */
export type ReportedCloud = {id:string;tool:'Devin'|'Codex';mark:'devin'|'codex';source:'owner_local';observed_at:number;until:number;working:boolean
  requested_model?:string;requested_mode?:string;observed_model?:string;observed_mode?:string}
/** What the leader was told of such a session, in the words of a copy of it. */
export type Carried = {tool:string; text:string; at:number}
/** Whom a message is for: a worker, and what it is told where another model is asked for than its own. */
export type Asked = {worker:string; pick?:{model:string;effort?:string;fast?:boolean}}
/** A model of an account, with every way to ask for it. The engine takes only these. */
export type Model = {name:string; mark?:string; window?:string; ways:Way[]}
export type Way = Asked & {effort?:string; fast?:boolean; usual?:boolean}
/** How often one agent did one kind of job with one model lately. It goes on with it, tries it, or left it. */
export type Did = {kind:string; worker:string; model?:string|null; state:'used'|'tried'|'left'; jobs:number; succeeded:number; usual_ms:number}
export type ExecutionTarget = {kind:'hosted_session'|'vm'|'serverless'|'computer'; provider:string; accelerator?:string}
export type Worker = WorkerInfo & {
  target?:ExecutionTarget|null
  /** `sign_in` is the worker that stands for its account, where that is not the first one of its tool. */
  state: 'eligible'|'ready'|'blocked'; peer: string|null; blocked:string|null; leader_blocked?:string|null; probe:boolean; off?:boolean; signed_out?:boolean; sign_in?:string|null; model:string|null; capabilities:string[]; context_bytes:number; slot_limit:number; units:number;
  observation: null | {state:string; evidence:string; checked_at:number}; funding:Grant
}
/** A job that is open for others on GitHub, and who is at it: an agent, or a name there after an @. */
export type Issue = {id:number;title:string;status:string;by?:string|null;session?:string|null;pull?:string|null}
export type Job = {
  id:string; run:string; priority:number; status:string; action:string|null; writer:string|null; handoffs:number; units:number; submitted_ns:number; updated_at:number; pending:boolean;
  binding:string|null; candidate_sha256:string|null; evidence_recorded:boolean; learned:boolean; reason:string|null; why?:string|null; pool_sha256:string; plan?:string; grant_sha256?:string; team_sha256?:string; notes?:number; revises?:string
  /** When the agent of a call that broke off has ended at the latest. */
  until?:number|null
  /** Somebody cancelled it while its agent worked. */
  cancels?:boolean
  /** Model named by this job's writer, not the worker's current configuration. */
  uses?:Omit<Uses,'from'>|null
  // Agents on a call this moment. Only a live consumer reports it.
  calling?:{workers:string[];role:string;step:number;at:number;uses?:Record<string,Omit<Uses,'from'>>}
  /** The job that it is a smaller piece of. What counts is the result of that one. */
  piece?:{of:string;last?:boolean}
  /** Only what a session does on its maker's computers has this, and then few of the fields above. */
  away?:Issue
}
export type Counts = Record<string,number|undefined>
/** What a person can answer. `open` is a page here or a link, where they do it themselves. */
export type Answer = {id:string;label:string;then?:string;run?:string[];says?:string;doing?:string;done?:string;open?:string;away:boolean}
/** Something that waits for a person. `src/inbox.rs` says what each part means. */
export type Entry = {id:string;kind:string;ask:string;why:string;from?:string;job?:string;account?:string;key?:string;provider?:string;host?:string
  waiting:number;since?:number;due?:number;doing?:{says:string;since:number};failed?:string;answers:Answer[];text?:{label:string;then?:string;run?:string[]}
  // Why the first answer is the first, what happens without one, and the same about all that are like it.
  best?:string;nothing?:string;all?:{ask:string;why:string;answers:{label:string;then:string}[]}}
/** What the leader decided, from `acts::rows()`. Home reads this list alone. */
export type Decided = {id:string;n:number;says:string;text?:string;why:string;undo?:boolean;at:number}
export type Inbox = {entries:Entry[];done:{id:string;says:string;at:number;undo?:boolean}[];always:{kind:string;says:string;on:boolean}[];decided?:Decided[]}
/** What a person is told while they look elsewhere. `mac` is what macOS says about it. */
export type Told = {about:'everything'|'stops';quiet:string|null;app:boolean;mac:'none'|'unsigned'|'ask'|'denied'|'allowed'}
/** One thing that stands still. `src/still.rs` says what each part means, and `says` is all of it in one sentence. */
export type Still = {id:string;kind:string;key:string;since:number;places:number;what:string;says:string}
export type Snapshot = {
  as_of:number; all_in:boolean; pool_sha256:string; live:boolean; status:string; message:string; next:string; pending_reservations:number; updates?:number;
  may_use?:MayUse; leftovers?:Leftovers|null; accounts?:Account[]; windows:Record<string,Reading>; collectors:Record<string,boolean>; groups:Record<string,{active:number;slots:number;used:number;limit:number;billing:string;windows:string[];expires_at:number|null;paused_until:number|null}>;
  workers:Record<string,Worker>; disabled_workers:Record<string,WorkerInfo>;
  /** Why each idle place stands idle, by the key in `src/flow/places.rs`. Working places are left out. */
  idle_why?:Record<string,string>
  actions:Record<string,{readers:string[];writer:string}>; eligible_actions:Record<string,Grant>;
  mix:{calls:Record<string,number>};
  queue:{counts:Counts; all_counts:Counts; units:number; consumer_active:boolean; stopping:boolean; paused:boolean; other_pool_pending:number; unreadable:number; ready_plans:number; last_verified_at:number|null; jobs:Job[]; away?:Job[]; awake?:Awake
    // New jobs wait while a program is updated. until is when that wait ends.
    hold?:{reason:'update'; until:number}
    /** Jobs that ended longer ago than the ten thousand that are listed. */
    older?:number
    /** Smaller pieces of a job that are over. `jobs` has them, and no count does. */
    pieces?:number
    // Starts again after each shift, until somebody stops it. The last one can have failed, or
    // another computer that shares the queue works on it now.
    kept?:{error:string|null;waits?:string}|null}
  inbox?:Inbox
  /** What stands still, the most expensive first. Nothing while all goes on. */
  still?:Still[]
  // Another factory that works while this one rests.
  elsewhere?:FactoryRow|null
  teammates?:Record<string,Teammate>
}
/** An agent with a computer of its own. Its state comes only from what it left, and `seen` says what that was. */
export type Teammate = {kind:string;state:'working'|'waits'|'idle'|'unseen';seen_at?:number;seen?:string;url?:string
  asks?:string;open:{number:number;title:string;url:string}[];checked_at?:number;failed?:string
  /** Last reported shared Messages read was blocked; absent is not proof of access. */
  closed?:boolean|null
  /** Its name for a talk, where the pool has an address of it. The address itself never comes here. */
  talk?:string
  /** Owner-local, display-only status; never evidence of a provider session or a queue job. */
  activity?:{source:'owner_local';at:number;until:number}}
/** One line of a talk with it. Who wrote it is "you", "spool" or its own name. */
export type TalkLine = {at:number;by:string;text:string;issue?:number;project?:string
  /** Nothing means that nobody knows, unless it wrote the line itself. */
  sent?:boolean|null;why?:string
  /** Written down for whoever reads the talk, and never meant to go out. */
  note?:boolean}
export type PhonePolicy = {start:boolean;leaders:string[]}
export type PhoneStatus = {policy:PhonePolicy|null;running:boolean;error:string|null;address:string|null;pairing_expires_at:number|null
  devices:{id:string;name:string;login:string|null;chat:boolean;paired_at:number;seen_at:number}[]}
export type PhonePairing = {link:string;address:string;code:string;expires_at:number;qr:string[];reachable:boolean|null;connect:string|null}
export type PhoneLink = {address:string;connected:boolean;approve:string|null}
export type Finding = {id:string;source:string;name:string|null;title:string;at:number|null;url:string
  kind:'breaking'|'security'|'limits'|'model'|'feature'|'fix';summary:string;advice:string;spool:boolean;by:string;found_at:number;job?:string}
export type News = {status?:string;checked_at:number;unread:number;findings:Finding[]
  read?:{entries:number;found:number;by:string;units:number}
  sources:{id:string;name:string;used:boolean;url:string|null;read_at:number|null;failing:boolean;unread:number;latest:{title:string;at:number|null;url:string}|null}[]}
export type ChatService = 'telegram'|'discord'|'slack'|'email'
export type ChatApps = {serving:boolean;services:{service:ChatService;name:string;link:string;state:string;problem:string|null
  linked:{id:string;paired_at:number;seen_at:number;muted:boolean}[]}[]}
export type ChatLink = {service:ChatService;name:string;link:string;code:string;expires_at:number;qr:string[];invite?:string|null}
export type VaultKey = {name:string;hosts:string[];kept:'keychain'|'file';since:number;used_at:number|null;given:'itself'|'stand_in'}
export type VaultAccount = {account:string;owners:string[];email:string|null;ssh_key:string|null;signed_in:string[];problem:string|null}
export type Vault = {keys:VaultKey[];accounts:VaultAccount[]}
export type Awake = {here:string;hosts:Record<string,string>}
export type ActivityCall = {worker:string;role:string;step:number;start:number;end:number|null;elapsed_ms:number|null;notes:number
  outcome:'working'|'replied'|'quota'|'declined'|'rejected'|'stopped'|'lost';why?:string
  /** What it worked with: from its start where somebody picked that for it, else once it ended. */
  uses?:string
  /** What its tool told until now, in millionths of a dollar at API prices, and who pays: a plan, a credit or a key. */
  tokens?:number|null;micro_usd?:number;billing?:string}
/** What a call or a job says of its model: in words, or with all its parts. An open one has `end:null`. */
export type Work = {uses?:string|Omit<Uses,'from'>|null; end?:number|null}
export type ActivityMark = {at:number;kind:'passed'|'failed'|'handoff'|'paused';step:number;worker?:string;from?:string}
export type ActivityRun = {run:string;job:string|null;status:string;units:number;calls:ActivityCall[];marks:ActivityMark[]
  hands?:{app:string;at:number;actions:number}}
export type Activity = {as_of:number;since:number;runs:ActivityRun[];unreadable:number;truncated:boolean;hands_stopped:boolean}
export type Note = {id:number;at:number;text:string;state:'waiting'|'sent'|'too_large'|'unread';
  recipients:{worker:string;role:string;step:number;at:number;replied:boolean}[]}
/** The line is of a change that goes back to an agent. */
export type LineNote = {file:string;side:'old'|'new';first:number;last:number;text:string}
export type Notes = {job:string;open:boolean;notes:Note[];remaining:number;max_bytes:number;duplicate?:boolean}
export type StepKind = 'thinking'|'replying'|'reading'|'searching'|'editing'|'command'|'testing'|'waiting'
// Times are milliseconds from the start of the call.
export type Step = {n:number;kind:StepKind;at:number;end:number|null;target?:string;failed?:boolean;undone?:boolean;tokens?:number}
export type TraceCall = ActivityCall & {steps:Step[]|null;truncated:boolean;inferred_ends?:number[]
  /** What its model thinks, and its answer as far as it goes. Only for the leader. */
  thought?:string;text?:string}
export type Trace = {event:string; at:number; seq:number; run:string; detail:Record<string,unknown>; calls?:TraceCall[]}
export type TimeSplit = Partial<Record<StepKind,number>>
export type TraceSummary = {pool_sha256:string;as_of:number;since:number;runs:number;unreadable:number;truncated:boolean
  workers:Record<string,{calls:number;traced:number;ms:number;time:TimeSplit;untold_ms:number}>
  waste:{kind:'reread'|'retry'|'idle'|'undone'|'no_answer'|'bad_answer'|'failed_check';worker:string;target:string|null;count:number;ms:number;runs:string[]}[]}
export type Details = {goal:string;family:string; files:string[]; writable:string[]; guards:number; resources:string[]|null; attempts:number;budget:number}
export type Draft = Details & {id:string;token:string;file:string;poolHash:string;verify:string[];root:string;verifyFiles:string[];guardCommands:string[][];inputHash:string
  handoff?:{id:string;agent:string;worker:string;revision:number}}
export type Challenge = {id:string;title:string;description:string;goal:string;status:'open'|'covered';prompt?:string}
export type Catalog = {open:number;covered:number;challenges:Challenge[]}
export type Case = {challenge:string; values:number[]; case_sha256:string;evidence:{before:[number,number];after:[number,number];change:string;counts?:[string,string];shared_units?:[number,number]}}
export type Control = 'pause'|'resume'|'again'|'drain'|'checkpoint'|'retry'|'cancel'|'handsStop'|'handsResume'
export type Action = 'status'|'queue'|'agents'|'usage'|'changes'|'refresh'|'none'|'pause'|'resume'|'checkpoint'|'drain'
export type LeadFocus = {id:string;revision:number;sha256:string;poolSha256:string}
export type Turn = {id:string;uses?:Omit<Uses,'from'>;focus?:{id:string;from:string};message:string;answer:string|null;at:number;action:Action|null;writer:string|null;units:number;elapsed_ms?:number|null;bills?:Pick<ActivityCall,'tokens'|'micro_usd'|'billing'>[]|null;looked?:string[]|null;why?:string|null;steps?:Deed[];quoted?:boolean;handoffs:number;status:string;resume:{allIn:boolean;live:boolean}|null}
/** Something the leader wants to do or did, and why. */
export type Deed = {id:string;n:number;says:string;why:string;text?:string;asks?:string;failed?:string;state:'offered'|'began'|'done'|'failed'|'undone';undo?:boolean}
export type History = {turns:Turn[];unreadable:number}
export type StarterProvider = 'codex'|'claude'|'devin'|'agy'
export type Setup = {workspace:Workspace;enabled:string[];tracking:boolean;steps:{id:string;why:string;command:string;contacts:string[]}[]}
export type Factory = {name:string;model:string;port:number|null;peers:string[];track:string[];connect:string[];glmModel:string;devinModel?:string;openaiModel?:string;anthropicModel?:string;allIn:boolean}
export type Sheet =
  | {type:'access'|'work'|'add'|'command'|'route'|'phone'|'switch'|'alone'|'leftovers'}
  | {type:'factory';starter?:StarterProvider}
  | {type:'agent'; id:string; report?:TopologyReport|null}
  | {type:'talk'; id:string}
  | {type:'node'; id:string; report:TopologyReport}
  | {type:'job'; id:string; diff?:boolean; call?:string}
  | {type:'trace'; run:string; call?:string}
  | {type:'draft'; draft:Draft}
  | {type:'challenge'; challenge:Challenge}
  | {type:'case'; item:Case; job?:string}
  | {type:'setup'; setup:Setup}
  | {type:'credit'; account:Account}
  | {type:'connect'; account:Account; replacement?:string}
  | {type:'offer'; offer:MoreOffer}
  | {type:'keys'; vault:Vault; item?:VaultKey|VaultAccount; forget?:boolean; start?:string}
export type DeviceLink =
  | {kind:'connected';host:string;agents:string[]}
  | {kind:'hosted';owner:string;platform:'linux'|'macos'|'windows'|'unknown'}
  | {kind:'share';owner:string;agents:string[]}
/** Only local identifiers travel from a delivery receipt to its inbox view. */
export type InboxThread = {root:string; agent:string; pool:string; session:string; draftId?:string}

/** A page of a provider that Spool may show. */
/** What a maker gives on top of a plan or an API, and what it wants for it. */
export type MoreOffer = {part:string;name:string;from:string;for:string;get:string;give:string;read_at:number;old:boolean;until:number|null;gone:string[]}
export type ProviderPage = 'glm'|'openai'|'anthropic'|'openaiCredit'|'anthropicCredit'

export type Operation =
  | {op:'bootstrap'|'catalog'|'choose'|'history'|'chooseMission'|'firstMission'|'checkCase'|'allow'|'factories'|'privacySettings'}
  | {op:'openFactory'|'dismissFactory';id:string}
  | {op:'nameFactory';id:string;name:string}
  | {op:'snapshot';refresh:boolean;since?:number}
  | {op:'textSize';percent:number}
  | {op:'menuBar';on?:boolean}
  | {op:'companion';on?:boolean}
  | {op:'tell';about?:Told['about'];quiet?:string;app?:boolean}
  | {op:'restart';page:{kept:Record<string,unknown>;scroll?:number};seen:boolean}
  | {op:'resumed'}
  | {op:'updateItself';on?:boolean}
  | {op:'outside';on?:boolean}
  | {op:'outsideBrief';id:string}
  | {op:'switch';worker:string;on:boolean}
  | {op:'mayUse';accounts:string[];how:string}
  | {op:'leftovers';yes?:Yes}
  | {op:'analytics';days:number}
  | {op:'activity';minutes:number}
  | {op:'traceSummary';days:number}
  | {op:'phone'|'phonePair'}
  | {op:'phoneAccess';policy:PhonePolicy|null}
  | {op:'phoneRevoke';id:string}
  | {op:'phoneConnect';on:boolean}
  | {op:'news'}
  | {op:'newsCheck';all:boolean}
  | {op:'newsRead';resources:string[]}
  | {op:'newsDismiss';id:string}
  | {op:'chatApps'}
  | {op:'chatAdd';service:ChatService;secret:string;person:string|null;servers:[string,string]|null}
  | {op:'chatLink'|'chatRemove';service:ChatService}
  | {op:'keys'}
  | {op:'keyAdd';name:string;hosts:string[];open:boolean;replace?:boolean;secret:string}
  | {op:'keyImport';clean:boolean}
  | {op:'accountAdd';name:string;owners:string[];email:string;sshKey:boolean|null}
  | {op:'keyForget'|'accountForget';name:string}
  | {op:'compute';refresh:boolean;cores?:number}
  | {op:'integrations'|'upkeep'|'topology'|'accessReport';refresh:boolean}
  | {op:'prepareConsole';model:string}
  | {op:'signInConsole'}
  | {op:'peerSetup';poolSha256:string;host:string;expect?:string}
  | {op:'team'|'teamSync'|'bus'}
  | {op:'teamWait';poolSha256:string;after:number}
  | {op:'busDevice';poolSha256:string;head:number;link:DeviceLink}
  | {op:'slackReplies';poolSha256:string;id:string}
  | {op:'slackReview';poolSha256:string;id:string}
  | {op:'slackConfirm';poolSha256:string;id:string;expect:string;sender:string;timestamp?:string}
  | {op:'busRelay';poolSha256:string;source:string;agent:string;expect?:string}
  | {op:'addClient';poolSha256:string;revision:number;agent:string;provider:string}
  | {op:'clientConfig';poolSha256:string;agent:string;contribute:boolean}
  | {op:'proposalList';poolSha256:string}
  | {op:'chooseProposal'|'proposalRequest';poolSha256:string;id:string;agent:string}
  | {op:'shareProposal';poolSha256:string;id:string;agent:string;offerSha256:string}
  | {op:'importProposal'|'saveProposalPacket';poolSha256:string;id:string;agent:string;requestSha256:string}
  | {op:'reviewProposal';poolSha256:string;id:string}
  | {op:'verifyProposal'|'proposalPatch'|'saveProposalPatch';poolSha256:string;id:string;reviewSha256:string}
  | {op:'closeProposal';poolSha256:string;id:string;closeSha256:string}
  | {op:'teamInit';shareAll:boolean}
  | {op:'teamSharing';shareAll:boolean;revision:number}
  | {op:'teamRemember';id:string;text:string;expect?:string;shareAll:boolean}
  | {op:'teamForget';id:string;expect:string}
  | {op:'teamSend';id:string;to:string;text:string;replyTo?:string}
  | {op:'teamRead';id:string;kind:'message'|'memory'}
  | {op:'teamAck';id:string;leader?:true}
  | {op:'teamRespond';id:string}
  | {op:'teamWork';poolSha256:string;revision:number;agents:string[];messages:string[]}
  | {op:'providers';refresh:boolean;cloud?:boolean}
  | {op:'offers';refresh:boolean;openUsage?:boolean}
  | {op:'usageAccess';poolSha256:string;request?:'accessibility'|'automation'}
  | {op:'grokUsage';poolSha256:string;bindingSha256?:string;openUsage?:boolean}
  | {op:'grokMonitor';poolSha256:string;bindingSha256:string|null}
  | {op:'grantUsage';source:GrantSource;poolSha256:string;bindingSha256?:string;openUsage?:boolean}
  | {op:'grantMonitor';source:GrantSource;poolSha256:string;bindingSha256:string|null}
  | {op:'storage';host?:string;free?:boolean}
  | {op:'models'}
  | {op:'maintenance';policy:Maintenance|null}
  | {op:'maintain';ifDue:boolean}
  | {op:'create';factory:Factory}
  | {op:'settings';access:Access}
  | {op:'practice'|'demo';challenge:string}
  | {op:'prepare';challenge:string;resources:string[];budget:number}
  | {op:'submit';draft:string;id:string;priority:number}
  | {op:'chooseTeamMission';poolSha256:string;messageId:string;revision:number}
  | {op:'control';action:Control;id?:string}
  | {op:'improve'}
  | {op:'improveIdea';area:string;text:string}
  | {op:'improveHold';paused:boolean}
  | {op:'improveDraft';aim:string}
  | {op:'improveStart';seconds:number;keep?:boolean}
  | {op:'work';jobs?:number;seconds:number;keep?:boolean}
  | {op:'note';id:string;text:string}
  | {op:'talk';name:string}
  | {op:'talkWrite';name:string;text:string}
  | {op:'revise';id:string;newId:string;text:string;notes?:LineNote[]}
  | {op:'trace';run:string}
  | {op:'describe'|'notes'|'export'|'patch'|'resumeLead';id:string}
  | {op:'answer';ids:string;answer?:string;text?:string}
  | {op:'always';kind:string;on:boolean}
  | {op:'openPage';page:ProviderPage}
  | {op:'openOffer';name:string}
  | {op:'credit';window:string;left:number;of:number;ends?:string;monthly:boolean;next?:number;blockedUntil?:string;because?:string}
  | {op:'save';kind:'patch'|'contribution'|'contributionPatch';id:string}
  | {op:'saveCheckedCase';caseSha256:string;format:'json'|'patch'}
  | {op:'lead';id:string;focus?:LeadFocus;map?:string;message:string;resources:string[];pick?:Asked['pick'];history:{role:string;text:string;quoted?:true}[]}
  | {op:'leadStep';id:string;n:number;undo:boolean}
