# How Spool works, and why

Agents are quick and often wrong, and they run out of allowance at bad moments. Spool
takes small jobs, gives each to whoever has capacity, and believes a check, never an
agent.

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

## What it cannot do for you

- A temporary folder is **no sandbox**. Checks and agents run with your rights. For
  code you do not trust, use [a sandbox](sandbox.md) or another computer.
- It counts calls. It cannot see your bill or stop a provider from charging.
- A check proves what it checks, and nothing else.
- Whoever may add jobs can run programs on this computer and send files to your
  providers. People who may not see the same things need separate user accounts and
  separate pools.
- `.spool` holds source code, questions and answers. Keep it private and out of
  version control.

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
