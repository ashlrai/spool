# Use your coding agents on several computers

One computer gives out the work. It can use models and agents on any other Mac
or Linux computer that you reach over SSH. Those need Python 3.9 and two files.
Spool itself, your pool and your project stay on the first computer.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/map-dark.svg">
  <img src="images/map.svg" alt="A map of the factory that builds Spool. Threads lead from Spool to each computer, from there to accounts and tools such as Antigravity, Devin and Ollama, and on to the models they call. A light runs along each thread that works. A dashed one leads to an account whose limit is used up.">
</picture>

## Add them

Use names from `~/.ssh/config`. Each must connect without a question, and its
host key must be known: try `ssh spool-mini true`. What a shell there prints at
login does no harm if it ends with a new line. This example has a model on
this computer, one in Ollama on a second and one in another server on a third:

```sh
spool init my-pool --model qwen3:4b --peer spool-mini=qwen3:4b --peer spool-studio@8000=MODEL_ID
cd my-pool
```

A number after `@` is the port of the model server there, not of SSH. Up to 16
computers fit. Nothing has been contacted yet.

## Put the worker on each

```sh
spool peer --host spool-mini --check
```

When the status is `missing` or `update`, the answer has a **Review sha256**. It
stands for exactly this change on this computer:

```sh
spool peer --host spool-mini --install --expect REVIEW_SHA256
```

This writes `worker.py` and `fence.py` into `~/spool-home`, and keeps the old worker
beside them. A worker that Spool did not publish is `unmanaged` and stays as it is. No
pool, key or sign-in is sent. Installing is refused while `queue work` runs or an agent
may still be at work. Check again until the status is `current`. After `changed` or
`unconfirmed`, always check before you install once more. A worker from a Spool that
you built between two releases is `unmanaged` for the next one. Delete it there, and check
again.

Nothing is written while a path there is `unsafe`. **Why** says in one word what is wrong,
and **Help** which command to run there:

| Why | What it means |
| --- | --- |
| `others_can_write` | Other accounts may write to the home folder, `~/spool-home` or a file of Spool in it. Many Linux systems make folders like that |
| `not_yours` | It belongs to another account |
| `link` | The home folder or `~/spool-home` is a link or behind one. The account there needs the real path as its home folder |
| `no_access` | This account may not read or write there |
| `other` | Anything else, such as a folder where a file should be |

## Keep them up to date

They follow by themselves. Once this computer has the
[newest version](releases.md#keep-spool-up-to-date), it looks at each computer in your
pool and renews what Spool put there: the worker with its fence, and Spool itself, if you
installed it there in one of [these ways](releases.md). This computer gets the files,
checks them and sends them over SSH. So the others need only Python, and no sign-in.

```sh
spool upkeep status
```

This has a line for each computer, and so does the page **Updates**. Only a release does
this, also one that Homebrew brought, and not a build of your own. In the app it takes a factory that you trust, with all-in
access.

- A file that you changed stays, and no computer gets a worker that had none.
- Nothing changes there while an agent works. Such a computer, and one that does not
  answer, has its turn later.
- If all workers on a computer are `disabled`, Spool does not contact it.
- If Spool is installed there, `spool upkeep self off` on that computer keeps all of this
  away from it.

## Let them work together

The starter has an action named `team`: both other computers read the code at the
same time, and the model here writes the fix with what they found.

```sh
spool plan mission.json --action team --allow ssh --live
spool run mission.json --id trio --action team --allow ssh --live
spool patch mission.json --id trio
```

The plan only asks the three servers whether they have the model. The run sends
them the files the mission names. `--allow ssh` is your permission to use other
computers. `--all-in` includes it, but then Spool chooses and `--action` is refused.

## Use a coding agent there

Sign in to the agent on that computer. Every pool from `spool init` holds
switched-off examples, such as `mini-codex` and `studio-claude`. In `pool.json`, set
`host` to your name for the computer and `disabled` to `false`, and check the worker
as above. `spool access --fleet --refresh` shows who is signed in. The worker
gets jobs with `--all-in`, or with `--allow subscription,ssh`. If Spool does not read
the limits of its account, it stops after five calls.

### One plan on several computers

Sign in to the same account on each of your computers, and keep one pool on the one that gives
out the work. Workers that use the same account belong in the same `group`, wherever they
run. `codex` and `mini-codex` already do, so the plan counts once. `slots` of the group says how
many calls the plan may have at once, on all computers together. Give a different account a
group of its own.

A worker that needs a key reads it from the environment of its own computer, as a
command over SSH finds it there. Spool sends no key with a job.

## Let them run your checks

Builds and tests can keep one computer busy while the others rest. With the names of these
in `checks`, they [run some of them](checks.md#use-another-computer).

## See how busy each one is

```sh
spool compute --fleet --refresh
```

There is one line for each computer, with its load and what goes on there:

- **Does** is what Spool does there. On this computer that is every check and build of Spool,
  on another one the runs that were sent from here.
- **Could take** is what still fits, in cores, or why nothing does. It leaves a quarter of
  another computer free, although you may have [said something else](queue.md#keep-room-for-yourself)
  there. Without a sample from the last two minutes it is missing.
- **Last hour** is what counted there and so did not have to run here, and how long it took.

`spool trace RUN` names the computer that proved a change, if it was another one.

Each sample has the use of processors, memory, swap and disk. **Memory pressure**,
**Disk pressure** and, for all together, **Pressure** are `normal`, `elevated`,
`critical` or `unknown`. What a system does not tell is missing.

| Verdict | When |
| --- | --- |
| `elevated` memory | The system says so. Outside macOS also with less than 15 percent and less than 8 GiB free |
| `critical` memory | The system says so. Outside macOS also with less than 5 percent and less than 2 GiB free |
| `elevated` disk | Less than 10 percent and less than 20 GiB is available |
| `critical` disk | Less than 5 percent and less than 5 GiB is available, or less than 1 percent and less than 2 GiB is free |
| overall | The worse of the two. Also `elevated` with processors 95 percent busy, or 90 percent with more waiting |

On a Mac, **Disk available** can be much more than **Disk free**, because of its
[snapshots](storage.md#when-a-disk-stays-full). Once two samples are at least four minutes
apart, **Disk forecast** says how fast the disk fills up, and when it is full if that is
within a week.

A computer has no room for more work when its processors are 90 percent busy, more programs
want to run than it has cores, its memory is short or it is on its battery. Then agents on
other computers go first, also before those here whose plan starts over sooner. What a plan
here would lose within the hour still goes first, and no work moves from a plan to a paid
API for this. Spool uses the samples of the last two minutes and takes none itself while
planning.

The sampler says whether the computer runs on its battery, and names the model servers it
knows, such as Ollama, if they hold at least 1 GiB. It sends nothing else about programs,
and nothing about files or accounts. Clocks have to agree within 15 seconds.

## Go on while the laptop is away

Another computer can go on with the queue of a laptop. The first command writes what it
needs to a file: the jobs with the files they work on, their results so far, and what the
accounts spent. No key or sign-in is in it, but your code is. The second one is for a
factory on the other computer that has no jobs yet:

```sh
spool peer --checkpoint > checkpoint.json
spool peer --checkpoint --restore checkpoint.json
spool queue work --all-in --live
```

- What was done stays done, and a job that waited is next.
- A shift that already waits there begins with it at once.
- A call that was under way keeps its place until its time is over. Then its job is asked
  for again.
- A [plan](advance.md) and what a [check of yours](discovery.md) found go on only with the
  same `pool.json`. A plan also needs its files in the same place.
- A job whose check needs a file or a program that is only on the laptop waits for the laptop.
  `spool queue status ID` on the other computer says what is missing there. After a move for good,
  say `spool cloud standby --off` there. Then such a job is held, and
  [asks you](inbox.md) like any other. A file that is there but not as it was holds the job at once.
- What the laptop did after the file was written is not in it.

Back at the laptop, do the same the other way round: end the shift on the other computer, write
a checkpoint there, and restore it on the laptop. Of each job it takes what changed on the
other side, and what came to the laptop meanwhile stays. If both did the same job, the one that
passed stays, and `changed_on_both` names it. The steps of a plan stay together, so all of them
come from the side that the plan is taken from. So do the smaller jobs of one that was too large
for every worker. Every call counts, wherever it was made, also
in the [limits](usage.md#limits-of-your-own) of an account. If you pause the queue on one of
them, or turn an agent off, that travels too, and so does the end of it. You can go on like
this, back and forth, and also bring a standby up to date again while the laptop still works.
A file that is older than the last one is refused, going by the clock of the computer that made it.
If a clock was set since and you know that the file is newer, the refusal says what to add.

Start only one of the two, or both do the same jobs.

### Let that happen by itself

Two computers can also take turns. Which one works is kept in a lease, in one of two places. Both
need the same `pool.json`, each with its own sign-ins.

**On the second computer.** For a laptop and a Mac or Linux computer that is always on, and that
the laptop [reaches over SSH](#add-them) without a question. Install [Spool](releases.md) there
too. Then on the laptop, with your name for that computer:

```sh
spool cloud standby ssh:spool-studio
```

It says what to type on the other one, such as `spool cloud standby --for NAME`. There is no
account and no token, and nothing listens on a port. Wherever the laptop is to work, it has to
reach that computer, over a VPN for example. The service starts with the system, so the
key for SSH has to work there without your terminal. `spool service status` on the laptop says so
if it does not.

**In the cloud.** The lease is a small [program](cloud.md#always-on-runtime) that you run in your
own Cloudflare account. The two computers do not have to reach each other. Put its token into
`SPOOL_LEASE_TOKEN` for one command on the laptop:

```sh
spool cloud standby https://spool-cloud-lease.YOU.workers.dev
```

It says what to type on the other computer.

Then keep the queue going on both:

```sh
spool service start queue work --all-in --live
```

- The laptop works as long as it is there. Close it, and 25 seconds later the other computer
  takes over its queue and goes on. What the laptop had under way is asked for again a minute
  after that. Only a call on a third computer keeps its place until its
  [time is over](protocol.md#settle-an-uncertain-call), as that one can go on without the laptop.
- Open it again, and after half a minute the other computer finishes what it began and gives the
  queue back. Until then the laptop starts no job.
- `spool service status` and the app say who works now, and why this computer waits.
- End the work on the laptop with `spool service stop`, and the other computer leaves it alone too.
  If that one works at the moment, it finishes what it began. Whichever you end, the lease still
  gets what was done last.
- A computer that cannot reach the lease starts nothing new after 20 seconds, because the other
  one may work by then. A job that is at work there waits after the call that runs. That holds from
  the day on which both were there once.
- A call of the laptop that still runs after 80 seconds ends there, right before the other computer
  makes it again. Its job keeps what it had before, and only this call begins anew. It counts like
  any other. After a sleep the laptop asks the lease first.
- The call goes on if the laptop is back before that, because then the other computer waits for it.
  It also does if that computer was not there either, and with a lease in the cloud as long as that
  does not answer.
- One computer is the laptop and one is the standby. A third one that joins, or a new Mac with a
  copy of your home folder, hears that its place is taken, and does nothing until the one that has
  it is quiet for 25 seconds. Then it takes over what that one did. A copy of a second computer
  that keeps the lease does nothing until the laptop speaks to it. If it takes that one's place,
  end the work on the old one first.
- Jobs, results and the code they work on go to the lease, in parts as they change, and a hash
  that tells your computers apart. Keys and sign-ins do not. Whoever has the token, or can sign in
  there over SSH, can read them.
- This is about commands that `spool service` keeps going. A shift that you start by hand asks
  nobody.

`spool cloud standby --off` on both computers ends it. While the standby has the queue it changes
nothing and says so, because the laptop does not have the results yet.

#### If the second computer is off

With the lease there, a laptop cannot tell whether that computer is off or only out of reach and
at work. So it starts nothing new, and `spool service status` says so. If you know that it is off,
let the laptop go on alone:

```sh
spool cloud standby --off
```

Once is enough. While `spool service` runs on the laptop, the other computer hears of it within
seconds once it is back, before it takes over. So start that one only while the laptop is awake, or
both do the same jobs.

If the laptop is awake and only the way between the two is broken, both can do the same job: one
that the laptop had under way or began in its last 20 seconds. When they meet again the one that
passed stays, and every call counts, also one that the laptop ended.

If the second computer goes off just then, the laptop ends its long calls for nothing, because it
cannot tell the two apart. Their jobs go on once that computer is back or the laptop goes on alone.

## When a connection breaks

The other computer may still be working on the call. The job is `uncertain`, and a
running `queue work` goes on with it when the time of the call is over. If you know that
nothing works there any more, you can [free the account
sooner](protocol.md#settle-an-uncertain-call).
