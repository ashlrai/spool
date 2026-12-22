# Give out jobs

Write down what you want and how to tell that it is done. Spool finds someone to
do it, checks the result and keeps it as a patch. You can add jobs at any time, and
your files stay as they are until you take a patch.

## Your first job

This uses `my-project` and `spool-home` from [Start](start.md). A job is a
[mission](protocol.md#the-mission), a file next to the code:

```sh
cat > ../my-project/mission.json <<'JSON'
{
  "version": 1,
  "family": "math",
  "root": ".",
  "goal": "mean([]) should return 0. Keep every other result.",
  "files": ["mean.py"],
  "writable": ["mean.py"],
  "verify": ["python3", "-c", "from mean import mean; assert mean([]) == 0 and mean([1, 3]) == 2"],
  "timeout_ms": 600000,
  "budget": 2,
  "attempts": 2
}
JSON
spool queue add ../my-project/mission.json --id empty-mean
spool queue work --all-in --live
spool queue status empty-mean
spool queue patch empty-mean > empty-mean.patch
```

`verify` has the last word. It has to fail before anyone starts and pass at the
end. A `status` of `verified` means exactly that. Read the patch before you apply
it with `git apply`.

The queue keeps a copy of the files as they were when you added the job. Adding
the same job again changes nothing.

## Keep going for hours

```sh
spool queue work --all-in --live --learn --jobs 3 --for-seconds 28800
```

This takes new jobs for eight hours and up to three at a time. When all plans are
used up, it waits for the next one to start over. It asks for usage only while
there is work. After the time is up, it finishes what it began.

Whoever can write to the queue decides which programs run as checks and which files
leave this computer. Keep the pool to yourself. Read [what all-in may
spend](all-in.md) first.

| To | Use |
| --- | --- |
| See everything | `spool queue status` |
| Read what a job is | `spool queue describe ID` |
| Follow a job | `spool trace q-ID` |
| Put one first | `--priority 10` with `spool queue add`, up to 255 |
| Take no new jobs for now | `spool queue pause`, then `spool queue resume` |
| Finish what runs, then end | `spool queue stop` |
| End sooner and go on later | `spool queue stop --checkpoint` |
| Drop a job that has not begun | `spool queue cancel ID` |
| Try a held job again | `spool queue retry ID` |

After `stop --checkpoint`, calls that run are finished and nothing new is asked.
Start `spool queue work` with the same options and each job goes on where it was.

## Steer a job with a note

```sh
spool queue note ID "Keep the function to three lines."
```

The next agent that works on the job gets your note, and so does every one after
it. The call that is running now does not. If that call finishes the job, the note
is reported as `unread`.

A note adds to the goal. It cannot change the files, the check, the budget or who
may work on it. A job takes 8 notes of 2,000 bytes. If they do not all fit, the
newest go first. `spool queue notes ID` shows who has read them.

To keep a note out of the list of running programs, leave out the text and give
`{"text": "..."}` on standard input.

## When a job does not get done

| Status | What it means | What to do |
| --- | --- | --- |
| `already_passing` | The check passed before anyone started | Write a check that fails without the change |
| `blocked` | Nobody may or can take it. `no_eligible_route` is the reason | Ask for each worker's: `spool plan .spool/queue/jobs/ID/mission.json --all-in --live` |
| `paused` | It waits for capacity | With `--for-seconds` it goes on by itself. Otherwise start `queue work` again later |
| `failed` | No attempt passed the check, or the budget is used up | Read `spool trace q-ID`, then write a better goal or a larger budget |
| `held` | The check itself broke, or a file changed | Repair that, then `spool queue retry ID` |
| `uncertain` | An agent may still be running | Look, then [settle it](protocol.md#settle-an-uncertain-call) |
| `interrupted` | `queue work` ended in the middle | Start it again |
| `skipped` with `pool_changed` | You edited the pool after adding the job | Add it again with a new ID. `spool queue cancel ID` drops the old one |

## Keep computers awake

While agents work, Spool keeps this computer awake, and with `queue work --live`
every other one it may use. They may sleep again when it ends, even after a crash.
One that loses the connection waits ten minutes first, so a short gap does not put it
to sleep in the middle of a job. The screen can still go dark. **Awake** in `spool
queue status` says how it went.

| State | What it means |
| --- | --- |
| `held` | It stays awake |
| `starting` | Spool is asking |
| `unreachable` | The connection failed. Spool tries again every 30 seconds |
| `refused`, `unsupported` | This computer cannot be kept awake that way |
| `allowed` | You said it may sleep |

Linux ignores a closed lid where it lets Spool ask for that. Elsewhere a closed lid, an
empty battery or a rule of your company still wins. With `--allow-sleep` Spool leaves
all of this alone.

## Learn from results

With `--learn`, Spool looks at what happened before:

- If several workers are equally good for a job, it takes the one whose changes
  passed more often on this `family`. It needs two different jobs from each, and
  asks nobody extra to find out.
- If A failed twice in the same way and B then fixed it, on two different jobs, B
  gets the next such job right after A's first failure. To see that failures are the
  same, Spool needs [hints](protocol.md#tell-the-next-attempt-what-failed) in the
  missions.

**Learned** on a job says that the first rule decided it. Only results that a check
has judged count, and never a job with a note. The history stays on this computer.

With or without `--learn`, an agent is told about the last job on the same files, if
that was within a month: how it ended, what took long and what was done again or for
nothing. This is marked as data, not as an instruction.

## See what would happen first

```sh
spool plan ../my-project/mission.json --all-in --live --forecast
```

**Actions** under **Forecast** has the time that nine of ten earlier jobs of this kind
took, and whether that fits before the limit starts over. Both are missing until
`queue work --learn` had three successes. The time a job waits in the queue is not in
it.

## A fixed list of jobs

For jobs you know beforehand, a batch shows its plan first:

```sh
cat > jobs.json <<'JSON'
{"version": 1, "jobs": [{"id": "slots", "mission": "mission.json"}]}
JSON
spool batch jobs.json --id night --all-in --live --plan
spool batch jobs.json --id night --all-in --live --jobs 3 --wait-seconds 3600
spool patch mission.json --id night-slots
```

It takes up to 128 jobs. `--wait-seconds` is how long it may wait for capacity.
With `--resume` it goes on after an interruption. The report is in
`.spool/batches/night/report.json`.

## Where jobs can come from

- [Failing checks](discovery.md) of your project, once or all night, and [files that
  change](discovery.md#whenever-a-file-changes).
- [A plan](advance.md) of several changes that build on each other.
- [Spool's own search](improve.md) for what to improve next.
- [A change in a tool](news.md) that you use.
- [A teammate's request](team.md#turn-a-request-into-a-change) that you approve.
