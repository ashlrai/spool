# Why Spool is built this way

Agents are quick and often wrong, and they run out of allowance at bad moments. Each one
is also a thread of its own: it wants a sign-in, an answer, a look at what it did. With
five of them, keeping them going becomes your work. Spool turns that around. It gives small
jobs to whoever has capacity, believes a check, never an agent, and comes to you with what
only you can decide.

## What was decided, and why

- **Allowance is scarce, agents are not.** What is left of a plan when it starts over is
  lost. So a job goes first to [the plan that would lose something first](all-in.md#who-gets-the-next-job),
  whoever sold it. Credits with an end date count like plans, your other computers join over
  SSH, and a model of your own takes what no plan can. ([engine.rs](../src/engine.rs),
  [pace.rs](../src/pace.rs))
- **Results choose the model, not its name.** With `--learn`, Spool compares what each model
  at each effort needed for a good result of one kind of job. [One job in
  20](queue.md#learn-from-results) tries something new, so a model of today gets its chance.
  ([outcomes.rs](../src/outcomes.rs))
- **No maker goes first.** An agent is [a row in a table](../adapters/agents.json) or a program
  that reads a job and answers. A new one joins [by its
  name](providers.md#use-any-other-agent), and results decide what it gets.
- **A check decides.** What an agent says about its own work does not count. When Spool
  repairs something by itself, the new test has to fail without the repair.
  ([checks.rs](../src/checks.rs), [prove.rs](../src/prove.rs))
- **You are asked in one place.** What only you can decide lies in [one list](inbox.md), and an
  answer does at once what has to be done. The [leader](lead.md) is one of your own agents.
  It looks up [in the map](lead.md#it-looks-things-up) how everything stands, answers and
  suggests, and can take [limited steps](lead.md#it-acts) within your permissions.
  Decisions about paid calls or irreversible steps still wait for you.
  ([inbox.rs](../src/inbox.rs), [lead.rs](../src/lead.rs))
- **You can see everything and have to watch nothing.** [One map](map.md) knows what there is
  and how it goes. You can follow [each step of a call](live.md), see [what it
  costs](analytics.md#see-what-it-costs), and [leave a note](queue.md#steer-a-job-with-a-note)
  for the next agent on a job. ([map.rs](../src/map.rs), [trace.rs](../src/trace.rs))
- **What is left should not be lost.** Every week, allowance that somebody paid for runs out
  unused. It goes into your own projects and, if you say so, into [an open
  one](contribute.md), Spool first of all. ([contribute.rs](../src/contribute.rs))
- **It has to work on itself.** Agents [write, land, read and repair](improve.md) most of Spool,
  and the traces of that work say what to improve next. A tool that cannot keep its own
  project going would not keep yours. ([improve.rs](../src/queue/improve.rs))
- **Everything is open.** You can read each line, [each
  change](https://github.com/ashlrai/spool/commits/main) and who wrote it before you trust it,
  and [count yourself](numbers.md) how many of them a check has proven.
  Spool comes out of two years of daily work with agents and several
  [earlier open tools](https://github.com/ashlrai?tab=repositories).

## What happens to a job

1. **Look.** Spool copies the files and runs the check on them. If it passes
   already, there is nothing to pay for. If the check itself breaks, the job stops.
2. **Choose.** Who may not do the job is out: wrong files, wrong account, no capacity,
   too little room. Only then does it compare the rest, so a good offer never
   overrules a rule.
3. **Reserve.** The units are written down before anything is sent. Two jobs cannot
   take the same last call.
4. **Work.** The agent gets the files the job names and returns new text for them.
   Several may read at once. One writes.
5. **Check.** Spool puts the text into a fresh copy and runs the check there. What the
   agent says about its work does not count.
6. **Hand over.** You get a patch. Your own files were never touched.

If an agent stops on the way, the next one goes on [with what is
known](all-in.md#what-a-handoff-preserves).

## Rules it does not bend

- **An unknown end stays reserved.** When a connection breaks, the agent may still
  work and the account may still pay. Doing it again could cost twice, so the job waits
  until that agent has ended or its time is up.
- **An account counts once**, however many workers or computers use it.
- **A missing reading is no capacity.** Spool does not guess what is left.
- **Text from outside is data.** An answer, a web page or a message cannot name a
  command, add a file or raise a budget.
- **Only `ship` merges by itself**, and only what you
  [set up](improve.md#give-it-full-authority).

## What it is not

- **No model and no agent.** It runs those you have, and buys nothing.
- **Self-hosted by default.** The engine runs on your computers, needs no Spool
  account and [sends us nothing](about.md#what-leaves-your-computer).
  [Spool Cloud](cloud.md) is a separate optional hosted-factory contract;
  public signup is not open yet.
- **No sandbox.** Checks and agents run with your rights. For code you do not trust, use
  [a sandbox](sandbox.md) or another computer.
- **No proof of more than the check proves.**
- **No view of your bill.** It counts calls and cannot stop a provider from charging.
- **No wall between people.** Whoever may add jobs can run programs on this computer and send
  files to your providers. People who may not see the same things need separate user accounts
  and pools. `.spool` holds source code and answers, so keep it out of version control.

## What is being built

- **Continuity across computers.** Spool has [hosted workers](hosted.md) for
  supported providers and can coordinate approved [persistent-agent
  handoffs](persistent-agents.md). A provider-hosted job is not an always-on
  Spool factory. The hosted factory and its continuity targets are described
  in the separate [cloud contract](cloud.md).
- **Help that lands by itself.** `spool contribute` opens a pull request. Somebody of the
  project still has to merge it.

## Is it getting better?

The measure is work that passed its check for the same units. Not nicer text, and not
a check that passes on unchanged files. [`spool
experiment`](protocol.md#compare-ways-of-working) compares ways of working like
this:

- All get the same jobs, files, budget and check. Every call counts, also the failed
  ones.
- Some jobs are there to choose with. The comparison runs on others, which nobody should
  have seen. Variants of one job belong in the same part.
- The new way has to solve more, or as much for fewer units, and lose nothing that was
  solved before. A tie changes nothing.

A win on examples that everyone can read shows that the machinery works. It says
nothing about new problems. For a claim about a model, say beforehand how many jobs
you will run and which difference would matter, mix the order and repeat it.

A small model can [learn to choose](../training/README.md) from such results. It can
only name an action you allowed, and the rules above still hold.
