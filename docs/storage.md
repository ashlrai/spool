# Keep disks free

Agents build a lot, and a disk can fill within hours. A shift removes what
nobody needs any more, and what can be made again when space gets short. Where
that does not help, it starts no new job until there is room.

```sh
spool storage
spool storage --free
```

The first command removes nothing. It tells how much room there is, how fast the
disk fills, what takes the space and what grew since an earlier look. It reads
every folder it counts, so it can take minutes. `--free` removes at once what may
go. Add `--host NAME` for one of your computers or `--fleet` for all. In the app,
open **Resources → Compute** and choose **Measure storage**.

## What goes, and when

| In the report | What it is | When it goes |
| --- | --- | --- |
| **Work folders of programs** | A folder that Spool made for one program and could not remove, because Spool was stopped | When nothing changed in it for 10 minutes |
| **Builds kept by spool check** | What `spool check` keeps | The whole cache when its repository is deleted and nobody used it for 10 minutes. Else single builds: one that was only needed while several checks ran at once, after 2 hours, and any other when space is short and no check uses it |
| **Builds kept by spool check** | What `spool check` stored of files that no commit has | When no check needed it for a day and none is at work. The next check does that too, and then takes all of it once it is more than 1 GiB |
| **Builds kept by spool check** | Builds left by checks run on this computer for another, in `~/spool-home/checks` | When older than 14 days and not in use. The neighboring `bin` and `home` stay |
| **Folders tagged as a cache** | A folder with a [`CACHEDIR.TAG`](https://bford.info/cachedir/) below a root you listed, such as Cargo's `target`, or in Spool's own `build-cache` on a Mac | When space is short, 3 hours after the last use that was noted. Most disks note only once a day that a file was read, so what is read and never built again can go sooner |
| **Jobs and runs of this factory** | [What Spool keeps of its work](#what-spool-keeps) | Never |
| **What others left in the temp folder** | A file or folder of 100 MB or more in your temp folder that is not Spool's | Only if you allow it, when space is short and nothing changed in it for 12 hours |

What was used longest ago goes first, until there is enough room. Space is short
when less than 20 GiB is available, or a tenth of a small disk.

These always stay:

- Everything else that is neither Spool's own nor tagged as a cache. That includes
  your code, your logs and your results.
- What a program has open or has loaded, what is locked, and what changed since it was read.
- A tagged folder with a Git checkout or a model of Hugging Face in it, wherever it is.
- A folder with a Git checkout in the temp folder. Its commits may be nowhere else.
- A Python environment, and a tagged folder right around one, such as `.tox`. Those
  that a tool keeps deeper in its own cache, as uv does, go with that cache.
- What a link points to, what belongs to another user, and the roots themselves.

Spool first moves a folder aside, then looks at it again and puts it back if
anybody used it in between.

## What Spool keeps

Each job stays in `.spool` with its files as they were, and each run with what its agents
said and what the checks found. The history, what a job cost and `spool queue patch` come
from there. So Spool keeps them on purpose, and neither a shift nor `--free` removes any.
Ten thousand jobs with small files take a little over a gigabyte, and the report says how
much it is for you. It measures each once, and again only after it changed.

Do not delete `.spool`, or jobs and runs in it, to make room. A change that has not landed
would be gone, and Spool would forget [a call that is not
settled](protocol.md#settle-an-uncertain-call).

## Let more go

Add `storage` to the pool file. `local` is the computer that runs the shift, and
every other name is one of its SSH peers.

```json
"storage": {
  "local": {"caches": ["~/Projects"], "leftovers": true},
  "studio": {"caches": ["~/src"]}
}
```

Every tagged folder below a root may go, so list no folder with a cache that you
want to keep. A root starts with `~/` or `/`, or with a drive such as `C:\`. It
has to be a real folder and cannot hold a whole home folder. The report names
every root that was not searched, and why. It does so too for a folder of yours that
could not be measured, because something of another user lies in it.

No job depends on this setting. It is not part of the pool's fingerprint, so jobs
that wait stay valid. `spool storage` reads it at once, and a shift when it starts.

## See what local models take

`spool storage` also lists the models that Ollama, LM Studio, oMLX and Hugging Face keep
on the computer. For each it tells how much it takes on the disk, how much memory it held
when it last ran, when it last worked and which name a server gives it. Below you read
how many of them the pool uses, how much the others take and how to remove one. Spool
never removes a model itself. In the app the list stands under what takes the space. In the
resource pool, the row of this computer has the name of the model that it would use, and
pointing at it shows what that takes.

Only Ollama tells how much memory a model holds, and only Ollama and oMLX when one worked.
A second folder of Ollama is found if `OLLAMA_MODELS` names it or a worker of the pool
does, with `--port` or `--models`. To let a model take no memory between jobs, let the
worker [start Ollama itself](providers.md#local-models).

## When a disk stays full

A shift looks at each of its computers every minute. It cleans when it starts,
then every five minutes, or less often where that takes more than half a minute,
and at once when less than 5 GiB is available. If that does not help, jobs wait
for this computer with the reason `disk_full`. Running jobs finish, and other
computers and cloud agents carry on. Work goes on by itself when 10 GiB is
available.

The folder of the factory and the temp folder of the computer that runs the shift can lie on
disks of their own, or in memory. The fullest of these disks decides, and Spool names it.
Those two count as full when less than a hundredth is left, or 512 MiB on a large one, and
let go at twice that. Spool frees nothing there but its own work folders.

On Linux a disk is also full once it holds nearly as many files as it can, whatever room it
has. `df -i` shows that number.

`spool queue status` names the computer under **Storage**, with `cleaning` while
Spool makes room and `full` when that did not help enough. There, in the app, on
your phone and in your linked chats you read what takes the space.

A Mac keeps deleted files in its snapshots until it needs the room. Spool counts
that room as available. It takes a moment to come back, so Spool also waits when
less than 2 GiB is free right now.

If nothing more can be written at all, a shift and a loop keep what they have in hand, try
again every two seconds and go on where they were. `spool status` says so first. A shift that
was told to end waits like that until its agents have answered, and five minutes more. A
second `spool queue stop` ends it sooner. A check that fails while the disk is full says
nothing about the answer of the agent. Spool keeps that answer, asks nobody else, and checks
it again once there is room.

An idle factory cleans too after `spool upkeep configure --cleanup`, every six hours
while the app is open. A factory inside the temp folder is a trial, and its shifts
never clean.

## What no longer piles up

Every worker, check and verifier that Spool starts gets a temp folder of its own,
which goes when it ends. On a Mac, `mktemp` ignores `TMPDIR`. So Spool puts one
first in `PATH` that does not. On another Mac, what an agent makes with `mktemp`
stays as a leftover.
