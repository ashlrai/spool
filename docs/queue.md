# Give jobs to your coding agents

Write down what you want and how to tell that it is done. Spool finds someone to
do it, checks the result and keeps it as a patch. You can add jobs at any time, and
your files stay as they are until you take a patch.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/queue-dark.webp">
  <img src="images/queue.webp" alt="The Queue page of the app with a made-up factory. Seven jobs are at work and nine wait. One needs a review. Each has a row with what is done now, by whom and for how long.">
</picture>

## Your first job

This uses `my-project` and `spool-home` from [Start](start.md). If you merged the
change made there, the job has nothing to do. A job is a
[mission](protocol.md#the-mission), a file next to the code. In `spool-home`, run:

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
end. A `status` of `verified` means exactly that. Read the patch, then apply it with
`git -C ../my-project apply ../spool-home/empty-mean.patch`. If the project is a folder of a
larger repository, the names in the patch begin at the top of that one, as Git wants it.

If the project keeps `.spool-workspace.json`, `--workspace DIR` only shows the working
copy it describes. The same command with the hash that it printed makes that copy, on a
branch `spool/ID`, in a folder outside the checkout, and adds the job:

```sh
spool queue add ../my-project/mission.json --id empty-copy --workspace ../copy
spool queue add ../my-project/mission.json --id empty-copy --workspace ../copy --expect-workspace HASH
```

A [change that spans several repositories](scripts.md#projects-and-computers) is planned
with `--group`. The answer names the landing order. `--results` checks that every mission was
verified on the recorded base. Nothing is added and nothing is merged:

```sh
spool queue add --group change.json
spool queue add --group change.json --results results.json
```

In the app a press on a job shows the same:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/changes-dark.webp">
  <img src="images/changes.webp" alt="A verified job in the app. The lines that its patch removes are red, those it adds are green. Below them one can say what should change, or save the patch.">
</picture>

If the program of a check crashes, the check runs once more. A second crash counts as
not passed. So does a check that does not end in time twice, or prints more than 2 MiB
twice, if it works without the answer. The trace says so with `crashed`, also when the second
run was fine.

The queue keeps a copy of the files as they were when you added the job. Adding
the same job again changes nothing. A changed job needs a new ID.

You can edit `pool.json` at any time. The jobs that wait stay and get an agent from the
new pool. One that is under way keeps what its agents wrote and goes on. If its agent is
no longer there, somebody else goes on who may do the job. A running `queue work` takes
the edit up by itself, and a call that runs ends as it began. While the file cannot be
read, nothing new starts. If you started the queue in the app, it waits until you allow
the new version there. One that also [looks for work](discovery.md#many-checks-again-and-again) ends if
the edit takes a worker from its campaign or allows it more than before.

## Keep going for hours

```sh
spool queue work --all-in --live --learn --for-seconds 28800
```

This takes new jobs for eight hours and up to three at a time. When all plans are
used up, it waits for the next one to start over. Meanwhile it [keeps computers
awake](#keep-computers-awake) and [frees disk space](storage.md). After the time is
up, it finishes what it began. To have a next shift each time, [keep it
running](#keep-it-running).

A shift ends with the terminal that you started it in, and so does a check that it runs. The
next shift checks that answer again. With `--background` it does not end then. The
command returns once the shift works, and `spool queue stop` ends it. `spool improve run`
can do that too. The app and your phone always start a shift this way, so it goes on when
you quit the app.

While the answer of an agent is checked, that agent already works on the next job. So
agents have work as long as jobs wait. By default they work on as many jobs at once as
your pool has places, the `slots` of all accounts together and [some
more](usage.md#more-at-once-before-it-is-lost) while a plan would lose something.
`--jobs 3` allows fewer. As many jobs again can be checked meanwhile, or wait until their
agent has done another one. If there are more of them, nothing new begins, because another
answer would only wait too. With `--jobs 1` there is one job at a time, and the next begins
when its check is over.

Whoever can write to the queue decides which programs run as checks and which files
leave this computer. Keep the pool to yourself. Read [what all-in may
spend](all-in.md) first.

| To | Use |
| --- | --- |
| See every open job and the last 20 that ended | `spool queue status` |
| See all of them with every field | `spool queue status --all` |
| Read what a job is | `spool queue describe ID` |
| See who got a job and why, or what it waits for | `spool queue status ID` |
| See what happened in a job so far | `spool trace q-ID` |
| Add one that starts once others have passed | [`--after FIRST,SECOND`](#let-a-job-wait-for-others) with `spool queue add` |
| Put a new one before others | `--priority 10` with `spool queue add`, up to 255 |
| Put one that waits before all others | `spool queue first ID`, and `--back` puts it where it was |
| Take no new jobs for now | `spool queue pause`, then `spool queue resume` |
| Finish what runs, then end | `spool queue stop` |
| End sooner and go on later | `spool queue stop --checkpoint` |
| Start a new shift without waiting for the old one | `spool queue stop --hand-over` |
| Drop a job, also while its agent works | `spool queue cancel ID`. If it had not begun, `spool queue retry ID` puts it back |
| Try a held job again | `spool queue retry ID` |
| Ask for a finished change to be made differently | [`spool queue revise`](#send-a-patch-back) |
| Put finished changes together on one branch | [`spool queue land`](#land-finished-changes-together) |

After `stop --checkpoint`, calls that run are finished and nothing new is asked.
Start `spool queue work` with the same options and each job goes on where it was.

After `stop --hand-over`, the old shift takes nothing new and finishes only the jobs that it
runs. You can start `spool queue work` right away, also with a newer Spool. It leaves those
jobs alone and takes the others for every place that is free. `status` says as `finishing`
how many are left. No account gets more calls than it has places. If the old shift is
killed, its jobs go on as after a crash.

`cancel` ends an agent that works, with all it started. Here that takes a few seconds. On
another computer the agent ends as soon, but its account stays taken for one more minute.
If the worker there is older than this version of Spool, nobody can tell whether it
ended, so the account stays taken as long as the call may last. Tests that run just then
finish first, and if they pass, the job is done after all.

A job that was too large for every worker can have been split into smaller ones, such as
`ID-s1`. They are cancelled and put back together with it, and a note for it and
`spool queue first` reach them too. If an agent had begun one of them, a new one such as
`ID-s1-again` gets what is left of its share of the budget. If that pays for no call, the whole
job fails before anybody is asked, and `spool queue revise` begins it anew.
`spool queue status ID` lists them as `parts`, with what each has used. In the list of all
jobs that stands with them alone, so that nothing counts twice. Your check runs before the
split, and if it passes, the job ends as `already_passing` and nobody is asked. Each agent hears
that it does one part, and which files others change. A part
that needs no change is no failure. If your check fails with all parts done, or breaks on what
they made and not on the files as they came, they go on one after the other. Each starts from
what is there by then and hears
[your hint](protocol.md#tell-the-next-attempt-what-failed) and what the others said they did.
That ends when the check passes, the budget is used or nobody finds more to change.
Together they stay within the budget of the job: each may spend an equal share at first, and then
what they leave. A job whose budget does not pay for one call each is not split, and says so. The
check of a smaller one only says that it changed something, so `spool queue land` takes the whole
job, never one of these.

### Take over a local queue

Start one `spool queue work --coordinator primary` and one
`spool queue work --coordinator standby` against the same local queue, each with the
permissions it may use. Add `--for-seconds` as for any shift that should wait for more work.
The standby waits for the queue lock, which the operating system releases if the primary
process dies. When the primary returns with the same permissions and `--learn` setting,
the standby checkpoints and keeps the
queue lock until its active calls have drained. The primary only then starts work;
`stop --hand-over` does not release the lock early for either of these shifts.

The roles apply to one shift per invocation. Use a local service to start new shifts
after they end. This requires both processes to see the same local state and locks;
it does not transfer work across hosts or treat a network failure as a dead process.

## Keep it running

A shift ends with its time and when the computer restarts. To go on until you say stop, run these next to your `pool.json`:

```sh
spool service start queue work --all-in --live --learn
spool service start improve run improve.json
spool service status
```

Spool starts each of them again when it ends, after a crash and when you sign in. That
works for every command that can run for long, `remote serve` too. A command goes by its
first word, and `queue schedule` by `schedule`. To keep two of a kind, name one: `spool
service start --name nights` and then the command. The same name again replaces what it
stood for. A queue takes its new options at once, and jobs that run already finish beside it.

They run in rounds of four hours, or as long as the longest `--for-seconds` says. At the end
of a round each agent finishes the call it is at, and a job that needs another one gets it in
the next round. Nobody waits for these calls: the old shift only ends them, and Spool
[updates itself](releases.md#keep-spool-up-to-date), begins the next round and gives out other
jobs meanwhile. If you [allowed](integrations.md#let-it-happen-by-itself) a pass over the
agents' programs or your folders and it is due, or if there is no room to put the old version
aside, the next round waits until nothing runs. On Windows it always does. If the program is
replaced during a round, each kept command finishes the step it began and starts again on the
new version. A job that already runs stays with its worker, and a shift that you started
yourself goes on. `status` names an older
process that a command still waits on. A command that fails at once is tried again after 10
seconds, and then waits twice as long each time, up to ten minutes. `status` says why it
failed, when, how often in a row, and when it is tried again. In JSON those are `error`,
`failed_at`, `failed_in_a_row` and `next_at`.

```sh
spool service stop improve
spool service stop
```

The first line ends one command, the second all of them. What runs is finished first.
Nothing starts again after that, also not after a restart. `spool queue stop`, your phone
and the app stop for good too. They end every kept `queue` and `improve`.

- **Your terminal.** What the system starts does not know what you set there. Of all that,
  Spool keeps `PATH`, where your settings are, as in `XDG_CONFIG_HOME`, and [how this computer
  reaches the internet](providers.md#behind-a-web-proxy). If a version manager puts your agents
  into another folder later, `spool service status` in a terminal that finds them names the
  command that tells it. It does the same when the proxy gives no answer any more, as on a
  laptop that left the office, and your inbox says so once calls to agents broke off. Put keys for workers in [the vault](vault.md#one-vault-for-everything).
- **Sleep.** A queue that never ends [keeps computers awake](#keep-computers-awake) day and
  night. If they may sleep, begin with `spool service start --allow-sleep queue work`.
- **Mac.** If your files are on the Desktop, in Documents or in Downloads, macOS asks whether
  `spool` may read them. Until you agree, nothing runs. If it would ask again after an
  update, the update [waits for you](releases.md#keep-spool-up-to-date).
  Files in other folders need no answer. In System Settings, Login Items also has a switch
  for `spool`. While that is off, it does not start when you sign in.
- **Linux.** This needs systemd. It begins when you sign in. With `loginctl enable-linger`
  it also runs while you are signed out.
- **Windows.** It begins when you sign in. If the part of Spool that starts the others
  crashes, it is back only after the next sign-in.

`.spool/service.log` tells when each command started and how it ended.

## Add missions at set times

Some work comes back: tidy up every night, look at the oldest issue every Monday. Write down
the mission once, and Spool adds it each time it is due and there is something to do.
Put this in `schedules.json` next to your `pool.json`:

```json
{
  "version": 1,
  "schedules": [
    {
      "name": "tidy",
      "enabled": true,
      "mission": "missions/tidy.json",
      "mission_sha256": "0000000000000000000000000000000000000000000000000000000000000000",
      "schedule": {"kind": "daily", "at": "02:30", "offset": "+02:00"},
      "precheck": ["./something-to-tidy"],
      "daily_limit": 1
    }
  ]
}
```

```sh
spool queue schedule schedules.json
spool service start queue schedule schedules.json
```

The first line looks once. It says for each schedule what it did, or why it added nothing. The
second [keeps it running](#keep-it-running) beside your shift and looks every minute.
If a schedule that is kept running can add no job, for example since its mission changed, [your
inbox](inbox.md) and `spool service status` say why until it can again.

- **You approve each mission.** `mission_sha256` is the SHA-256 of its file. With another one
  nothing is added, and the answer names the right one. Read the mission, then put that in.
  After every change of the file you approve it again. A schedule is off until `enabled` is
  `true`.
- **When.** `kind` is `hourly` with a `minute`, `daily` or `weekdays` with `at`, or `weekly`
  with a `weekday` and `at`. `offset` is how far your clock is from UTC, also for the
  `minute` of an hour. It does not follow summer time.
- **The precheck** is a program of yours that starts in the folder of `schedules.json`. Of
  your terminal it sees only `PATH`, `HOME`, where settings are (`XDG_CONFIG_HOME`) and how it
  reaches the internet, such as `HTTPS_PROXY`. Only if it ends with exit code 0 is there
  something to do. It may take 60 seconds, or up to an hour with `precheck_timeout_seconds`.
  Ctrl-C and `spool queue stop` end it, and then nothing is added.
- **Never too many.** A schedule has at most one job at a time and adds up to `daily_limit` a
  day. If the computer slept at that time or the queue did not answer, the job is added
  late, but no later than an hour, or as long as `grace_seconds` says. After midnight it
  still counts for the day before.
- **Nothing twice.** If the last job passed and its files are still the ones that it began with,
  its change is not in the project yet. Then nothing is added, and the answer names that job. Land
  its change, or change the mission.
- **The name of a job** is that of the schedule with the day and the time at which it was due there,
  as in `tidy-2027-01-02-0230`. If two files have a schedule of one name, a few letters follow.

`spool queue stop` ends this for good too, like every kept `queue`.

## Steer a job with a note

```sh
spool queue note ID "Keep the function to three lines."
```

The next agent that works on the job gets your note, and so does every one after
it. The call that is running now does not. If that call finishes the job, the note
is reported as `unread`.

A note adds to the goal. It cannot change the files, the check, the budget or who
may work on it. A job takes 8 notes of 2,000 bytes. If they do not all fit, the
oldest are left out. `spool queue notes ID` shows who has read them.

To keep a note out of the list of running programs, leave out the text and give
`{"text": "..."}` on standard input.

## Let a job wait for others

Some work needs other work first. Say so when you add it:

```sh
spool queue add new.json --id new
spool queue add stock.json --id stock --after new
spool queue add orders.json --id orders --after new
spool queue add old.json --id old --after stock,orders
```

Here two agents work on `stock` and `orders` at once as soon as `new` has passed, and `old` comes
last. A job can wait for up to 32 others, which are in the queue already or have ended. It starts
from the files as they were when you added it, with the changes of all jobs before it, also of
those that they waited for. Its folder has to be theirs, or one inside or around it. Nothing is
written into your project. If its check is `spool prove`, what it began with is no part of its
change, so it has to bring a test of its own. In a [sandbox](sandbox.md) that cannot be told apart,
and such a job is refused.

If two of the changes meet in one file, both stay as long as they change other lines, or only add
[what can stand together](#land-finished-changes-together) at the same place. If they do not go
together, no agent is asked, and `spool queue status old` names the two. Send one of them back.

If one of the jobs before it deletes a file that `old` only reads, `old` goes on without that file.
If it may change that file, no agent is asked either, and its status says what to do.

If a job fails, those behind it wait. Once [another try](#send-a-patch-back) of it has passed, they
start from that, without a word from you. If you send back one that passed, all that have not begun
wait for the new one too. One that was cancelled goes on after `spool queue retry`.
[Your inbox](inbox.md) says how many wait behind a job that failed. `spool queue cancel` names those
that still wait for the job, as `behind`, and leaves them in the queue. `spool queue first old`
brings all that it waits for along.

`spool queue land old` takes the jobs before it along, each as a commit of its own, since its
patch alone would not fit. If one of those is left out, `old` lands only if its own check passes
without it. A shift of an older Spool leaves a job that waits alone, so let the queue run with this
one.

To add many such jobs at once, or let an agent write them, put them into one file. Read [a big
task as jobs that depend on each other](advance.md#a-big-task-as-jobs-that-depend-on-each-other).

## Send a patch back

If a finished change is almost right, say what to do differently:

```sh
spool queue revise empty-mean --id empty-mean-2 "Return 0.0 instead of 0."
```

A new job makes the whole change again. It has the same goal, files, check, budget and
allowed workers and starts from the original files, so its patch replaces the first one.
Each agent also gets the earlier change and your comment. The first job and its patch stay
as they are, and **Revises** on the new job names it. In the app, [write below the
patch](../desktop/README.md#send-a-patch-back).

A job that failed takes a comment, too. It left no change, so the agents of the new job
get its goal and what you wrote.

Is the change on GitHub already? Then give the number of its pull request, with or
without words of your own:

```sh
spool queue revise empty-mean --id empty-mean-3 --pull 12
```

The agent hears which checks failed on its newest commit, what a reviewer who still asks for
changes says about the whole change, and each review comment that is still open, with the file
and line. Only comments on files of the job count, and only owners, members and collaborators
of the project are heard. A comment on a line that a later commit changed is left out, since it
may be answered already. `pull` in the answer says how many went along and how many did not.
Spool reads this with GitHub's `gh`. It answers nobody there.

A comment takes 2,000 bytes. It is private, and you can give it on standard input like a
note. There, it can also have notes on lines of the change, on the `new` side or the `old`:

```sh
echo '{"text": "Almost.", "notes": [{"file": "mean.py", "side": "new", "first": 2, "last": 3, "text": "One line is enough."}]}' |
  spool queue revise empty-mean --id empty-mean-4
```

In the app, press a line of the patch. When the new job has ended, it can have one of these reasons:

| Reason | What it means |
| --- | --- |
| `earlier_patch_did_not_fit` | The last agent had no room for the earlier change and got only your comment |
| `no_new_change` | The last answer was the earlier change again, or none |

## Land finished changes together

Each finished change passed its check alone. This finds out which of them also work
together, here with the IDs of three jobs, and puts those on one branch. The name of a
[plan](advance.md) or a [campaign](discovery.md) stands for all of its jobs:

```sh
spool queue land empty-mean none-mean empty-total --plan
spool queue land empty-mean none-mean empty-total
```

`--plan` names the files that several of these jobs change, and changes nothing. Without it,
each job becomes one commit on the branch `spool/ready`, in the order you give. **Next** in
the answer is the command that shows them. Your checkout and your own branch stay as they
are. You can stop it at any time, and the branch has what landed until then. While you have
the branch checked out yourself, nothing lands on it.

The branch starts at your newest commit, so first commit what the jobs started from. Before
the branch takes the changes, Spool runs the [checks](checks.md) they can affect, once on all
of them together. If one fails, Spool finds the job that breaks it, and the others go on
without it. While a check fails already without any of them, each job is tried by itself, after
all that landed before. These checks have [all your rights](sandbox.md#what-stays-outside).
Without a `checks.json`, the job's own check has to pass there.

Where two jobs only add at the same place of a file, such as a line to a list of changes or a
function each, both stay, one after the other, and **Put together** names the file. If one of
them changes a line that was there, it is a conflict. So it is where both would not stand right:

- The file was empty, or both add something with the same name or the same words.
- They add steps inside a function, or one of them goes on with what stands above.
- The own check of the later job passes without it, since the other one did the same work.

At the end, the own check of a job runs once more if another one changed or deleted a file that
it needs.
If the two do not go together, the later one is left out, as long as all else passes without
it. If you want that one, merge the branch and land it after that.

| In the answer | What it means | What to do |
| --- | --- | --- |
| **Landed** | It is a commit on the branch. **Put together** names the files where its lines stand right after those of another change that came at the same place | Read it, those files above all, then merge the branch |
| **Already there** | It landed before, or the same change came another way | Nothing |
| **Left out by checks** | These checks fail with it and did not before. **With** names the job whose own check it was, or that its own check does not go with or needs | See why with `spool check --commit TRIED` in your project |
| **Left out by conflict** | It does not fit after the job under **With**, or after your own commits if there is none | Try another order on another `--branch`, or merge first and add it again with a new ID |
| **Left out** | It could not be tried, or your newest commits pushed it or a job that it needs out | Read the reason |
| **Failing** | These checks failed before and still do | Land a job that repairs them |
| **No longer passes** | The own check of this job fails since the job under **With**, and leaving that out does not help. If there is none, it fails since your newest commits | [Send one of them back](#send-a-patch-back) |
| **List of checks** | A job on the branch changed `checks.json`. All jobs were checked with the list as it is now. It names the checks that no longer run and those that run in another way | Read that change before you merge |

A change that you [sent back](#send-a-patch-back) needs no other branch. The new job takes
the place of the first one there, and what only the first one changed goes back to how it was.

When more jobs are done, run it again. It takes in your newest commits first and
skips what is there. If those commits change a file that a job on the branch needs, or push a job
out, the own check of each job that this concerns runs once more. One that began with a job that
is gone goes too if its check fails now. `--onto` names another branch or commit to start from. A job
that an older Spool added does not know its folder, so run the command there and
name the pool with `--pool`.

A change in a submodule cannot land, but `spool queue patch` gives it to you. If you have a
branch named `spool`, choose another one than `spool/ready` with `--branch`. Git has no room
for both.

## When a job does not get done

What only you can change is also in [your inbox](inbox.md), with a button for each answer.

| Status | What it means | What to do |
| --- | --- | --- |
| `already_passing` | The check passed before anyone started | Write a check that fails without the change |
| `blocked` with `no_agent_allowed` | Who could take it is off, not in the pool, or not allowed in this shift | Turn one on with `spool pool --on WORKER`, or start `queue work` with more permissions |
| `blocked` with `no_eligible_route` | Nobody can take it | `spool queue status ID` gives the reason of each worker. Repair that. If an account has used up its [`limit`](protocol.md#the-pool), raise that in the pool, since it does not start over. Then do the same as for `paused` |
| `blocked` with `waiting_for_capacity` | Every plan that could take it is used up, or has nothing for it now: [the share that Spool may use](all-in.md#how-much-it-may-use) is reached, or [its last tenth](usage.md#more-at-once-before-it-is-lost) is kept | `spool queue status ID` says when one starts over, if a clock can tell. Then it is the same as for `paused` |
| `blocked` with `disk_full` | The computers that could take it have no space left | [See what takes the space](storage.md). It goes on by itself once there is room |
| `blocked` with `signed_out` | An agent that could take it is signed out | Sign in to it there, then run `spool access --refresh`. A running queue also finds out by itself, after about ten minutes |
| `blocked` with `other_computer` | What its check needs is only on [the computer that it came from](three-macs.md#go-on-while-the-laptop-is-away) | Nothing. It goes on there. Or put what is missing here in its place, and the next shift tries it again. If that computer is gone for good, say `spool cloud standby --off` |
| `blocked` with `waits_for_jobs` | It [waits for other jobs](#let-a-job-wait-for-others) | `spool queue status ID` names them. If one of them failed or was cancelled, it says what helps |
| `blocked` with `changes_do_not_fit` | Two of the changes it needs do not go together, or one does not fit its files | `spool queue status ID` names them. [Send one back](#send-a-patch-back), and it goes on once that has passed |
| `blocked` with `plan_unreadable` | A file of [its plan](advance.md) is gone or damaged | `spool queue status ID` names it. Put it back as it was, and the next shift goes on. One that runs does so by itself |
| `paused` with `signed_out` | It found out that its agent is signed out. The refused call takes nothing from its budget | The same |
| `paused` | It waits for capacity. `waiting_for` names whose, and `until` when that should be back, if a clock can tell | With `--for-seconds` it goes on by itself. Otherwise start `queue work` again later |
| `paused` with `requires_original_mode` | It began in a shift that had other permissions | Start `queue work` with those. `spool queue status ID` names them. `--learn` makes no difference |
| `failed` | No attempt passed the check, or the budget is used up | Read `spool trace q-ID`. [Say what should change](#send-a-patch-back), or add it again with a larger budget |
| `paused` with `disk_full` | The disk was full when its check failed, so nobody knows yet whether the answer is right | [See what takes the space](storage.md#when-a-disk-stays-full). The answer is kept, and is checked again once there is room |
| `unanswered` | No agent gave an answer that could be used to a job of the family `review`, `changelog` or `news`, which Spool adds for itself | Nothing. It asks you nothing and changed no file. `spool trace q-ID` says what came |
| `held` | The check itself broke, or a file changed | `spool queue status ID` says what broke, and `spool queue describe ID` which file changed. Repair that, then `spool queue retry ID`. An answer with which the check breaks again, and without which it works, has not passed |
| `held` with `asked` | Its agent has a question | [Answer it](inbox.md) |
| `held` with `lost_calls` | The calls to its agents broke off, and nobody is left to ask. `spool queue status ID` says so if there was no connection at all. Such a call takes nothing from its budget | It goes on when an agent answers again, or at `until`. If you have repaired its agent, `spool queue retry ID` tries it at once |
| `uncertain` | A call broke off, and its agent may still work | The same as for `paused`. It goes on once [that agent has ended](protocol.md#settle-an-uncertain-call) |
| `interrupted` | `queue work` ended in the middle | Start it again |
| `queued`, but `queue work` answers `pool_changed` under **Skipped** | It is a step of a plan, a find or a message of a team. Those are approved for the pool as it was. A find still goes on if the edit [allows it no more](discovery.md#many-checks-again-and-again) | Undo the edit, or cancel it with `spool queue cancel ID` and approve it again |

## When an agent hangs or only fails

Once an agent did five jobs of a kind well, Spool knows how long it takes. A call that
takes about five times as long ends, but not before nine minutes, and somebody else goes
on with the job. The `timeout_ms` of the job stays the limit for every call.

If three calls of an agent in a row break off, while others do the same kind of job, it
rests for about ten minutes. Then one short readiness probe checks it before it gets another
job. A successful probe ends the rest, and a failed probe doubles the base wait, up to
two hours. The probe times are spread across a minute so workers do not all retry together.
If the calls of all those others break off too, it is not this agent, and it gets work again
at once.
If the third call ends within five seconds, nobody
else has to show that the job can be done, because the agent has not even read it. Such a
rest stays at about ten minutes until somebody else answers, as this computer may be offline.
`spool status` says until when an agent rests. For a worker without probe support, the next
job after that time tries it, and `spool pool --on ID` ends the rest at once.

## When everything stands still

Every ten seconds, a shift or a loop of [`spool improve`](improve.md) looks at itself. If
something stands still, `spool status` and `spool queue status` begin with it:

```text
Nothing landed for 40 minutes: these checks failed with it: style. Spool set that change
aside and goes on with the others.
```

| What stands still | It counts after | Spool's own repair has failed after |
| --- | --- | --- |
| Changes wait and none lands | 15 minutes | 1 hour |
| The loop | 10 minutes | 30 minutes |
| Places are free and issues with the label of the loop are open, but it begins none | 10 minutes | 30 minutes |
| A pull request of the loop | 90 minutes | 4 hours |
| The command that follows a merge | 30 minutes | 30 minutes |
| An agent whose calls only break off | 20 minutes | 4 hours |
| The disk of this computer is full | at once | never |
| The shift | 3 minutes | 15 minutes |
| A shift or a loop that ended without being told to | at once | 10 minutes |
| One that goes on without a key of its former terminal | at once | never |
| Jobs wait, nobody is at work, and what is left of an account that could do them cannot be read | 20 minutes | never |

A shift is told to end by its time, by `spool queue stop`, by `spool service stop` if that
kept it, and by whoever works in its terminal. Ctrl-C there ends it for good, also when
`tee` or a file gets what it says. When one without a terminal ends in another way, for
example with an error, a loop that still runs starts it again within ten seconds. A shift
does the same for a loop. It gets the options and the time it had. If it fails again, the
next tries come after one minute, then later, up to ten minutes apart. When neither runs,
nobody can do that. Then `spool queue again` starts what ended. A linked chat hears of it
after one minute.

What starts it again may not know the keys that were set in your terminal. Spool remembers
only their names and says which of them are missing. Keep them in
[the vault](vault.md#one-vault-for-everything), and the next call has them again.

A crash of Spool, or of a program that Spool started, counts at once, for an hour. macOS
writes down where it happened, and Linux too if it has `coredumpctl`. Spool reads only
reports from after the shift began, and keeps the program, the signal and the names of the
functions. On Linux it finds only its own crashes.

On a Mac, each new program is looked at by a part of macOS called `syspolicyd`. If that
crashes again and again, macOS waits longer each time before it starts it again. Until then
new programs hang, and after some minutes macOS can sign you out. So Spool reads its latest
crash report and starts no job, check or build until macOS says that it is back, and one
minute more. What runs already goes on.

Home in the app and the first page on your phone begin with it too. If it lasts longer
than 30 minutes, a [linked chat](chat.md) gets one message. The phone and the chat get
only Spool's own words, because those of a check can name private files.

A loop that tests [dependency repairs](improve.md#propose-tested-npm-repairs) counts only
after 75 minutes, and what Spool did about it has failed after 150. The same goes for changes
and issues that wait for a loop whose last pass of repairs took more than ten minutes.

A loop that usually lands less often gets three times as long as usual. Nothing counts
while this computer sleeps, or from before the shift began. When all goes on, you see
nothing.

If Spool's own repair has failed, the leader [takes over](lead.md#it-speaks-first) in an
all-in shift. A loop that improves Spool itself gets the cause as its
next idea, at most once a day for each kind. With `--json`, each entry of `still` has an
`id` that stays while this one lasts, how many agents wait (`places`), the cause (`why`),
what a check or GitHub said (`said`), what Spool does about it (`does`), what else can
help (`helps`) and whether that is needed now (`turn`). When it has ended, it goes into
`stills.jsonl` in the state folder. `stills` in `spool analytics --json` counts those of one
kind in one day together: how many, how long they lasted and what Spool did about the last.

## Keep computers awake

While `queue work` runs, even if it only waits, Spool keeps this computer awake, and
with `--live` every other one it may use. They may sleep again when it ends, even
after a crash. One that loses the connection waits ten minutes first, so a short gap
does not put it to sleep. The screen can still go dark. **Awake** in `spool queue
status` says how it went.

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

## Keep room for yourself

A shift, the [loop](improve.md) and checks that nobody watches in a terminal have a low
priority on this computer, so what you do yourself goes first. All checks and builds that
they start here share three quarters of the cores. The others wait for their turn, and
also while memory is short. What an agent starts by itself only has the low priority. With
`--all-in`, a job that waits for its first check leaves its agent to others.

```sh
spool compute --cores 8
```

This lets them use eight cores from now on, and `auto` goes back to the usual share.
**Spool** in the answer says how many are in use, how many always stay free and whether
work waits. In the app this is the first line of the page Compute, with the number to choose
beside it. `spool check --jobs 4` uses its own four cores and waits for nobody.

A model server can hold much memory long after its last answer. If one that Spool knows,
such as Ollama, did not work for two hours, `spool compute` names it and says how to get
the memory back. The samples of a shift tell. Spool stops no server but
[one that it started itself](providers.md#local-models).

## Learn from results

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/map-dark.svg">
  <img src="images/map.svg" alt="A map of the factory that builds Spool. Threads lead from Spool to each computer, from there to accounts and tools such as Antigravity, Devin and Ollama, and on to the models they call. A light runs along each thread that works. A dashed one leads to an account whose limit is used up.">
</picture>

Each job goes to an agent, and that calls a model. Spool keeps how each went, one line for
each agent it asked. With `--learn`, this decides who gets the next one:

- **Who delivers sooner goes first.** Spool adds up the time of each agent's last 40
  jobs of this `family` within two weeks and divides it by those that went well. A
  failure costs extra, because somebody has to do the job again. Whoever needs more than
  twice as long as the best goes after the others. An agent without such a job counts
  like the best, to get a chance. So does one with a failure among fewer than five jobs.
  Until somebody did such a job well, whoever failed least goes first.
- **Who got better comes back.** If most of the last 40 went wrong and then five in a row
  went well, only the newest count, as long as five of six are good.
- **A job can wait for a busy agent** that should still deliver before one that has room. If
  that agent takes much longer than usual, the other one gets the job after all. What a
  [loop of improvements](improve.md) writes does not wait for a quicker one, because
  nobody waits for it. A plan or credit with room takes it at once, if at least half of its
  lately finished jobs of this kind went well.
- **A place that gets free takes the job that suits it.** Of the first job in line and the
  twelve behind it, that is the one its agent does best compared with the others, if it is
  at least a fifth better at it than at the first. The one that starts says whom it passed.
  No more than twelve go before a job that waited longer, and none before one that is a day
  old. A job with a `--priority`, one put first, one that an agent has worked on or that you
  sent back keeps its place. So do the jobs of one plan among each other, and those of the
  loops.
- **What failed its check goes to the best.** In all-in mode, whoever does best at such
  jobs alone gets the next attempt, if a call costs no more than one of the first agent. If
  that was who failed, the next best gets it. An account whose last reading is too old by
  then is read again first.
  While nobody is known to be good at them, somebody who had no attempt at this job gets it.
- **An agent goes on with the model that did best.** This holds for one whose command names
  no exact model: none at all, or a family such as `opus` or `gemini-neon`. It keeps to the
  models and efforts that its tool lists. One in `pool.json` such as `gpt-6.2-sol` stays.
- **A plan that runs out early does with less.** If its last day leads to nothing left
  before the reset, an agent takes the cheapest model or effort that does such jobs well as
  often as its best, once each has five of them with a price. Judges, jobs you sent back
  and those with a `--priority` still get the best.
- **One such job in 20 tries something new**, such as a model that came out today. It
  changes one thing at a time: the model, or the effort by one step. Judging and other
  urgent jobs are left out. After 5 tries Spool compares, and what takes more than twice
  as long as the best gets no more. After 20 tries it counts like everything else.
  Half of these jobs go to an agent that goes last because most of its jobs went wrong, or
  all of them if there is nothing new. Only so it can show that it got better.

A job went well when its check passed. In a [loop of improvements](improve.md) its change
must not have broken the project either, nor had a fault that somebody had to repair, and
each language is a `family` of its own.

None of this moves a job past a limit, to a paid API you did not allow or from a plan to a
[model of your own](all-in.md#models-of-your-own). Spool leaves out what says nothing about
an agent: a used-up plan, a refusal, an unknown end, a job with a note or one you sent
back, and an attempt that already had help from a failed check. An agent counts by its name
and model, and a model that Spool picked for a job counts as picked, whatever its tool says
it used. A new model begins anew, another limit in the pool changes nothing. An agent
that got the longer jobs of a `family` still looks slower than it is.

**Why** in `spool queue status ID` says what decided, with the model and its effort: what
gets a try, or what took over and how it did before and after. **Learned** there
means that somebody went after the others for being slow. The history stays on this
computer.

With or without `--learn`, an agent is told about the last job on the same files, if
that was within a month: how it ended, what took long and what was done again or for
nothing.

## See what would happen first

```sh
spool plan ../my-project/mission.json --all-in --live --forecast
```

**Actions** under **Forecast** has the time that nine of ten earlier jobs of this
kind took, and whether that fits before the limit starts over. Both are missing
until the same worker had three successes with `queue work --learn`. Waiting in the
queue is not counted.

## A fixed list of jobs

For jobs you know beforehand, a batch shows its plan first, here with the example
`mission.json` in `spool-home`:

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
- [Missions at set times](#add-missions-at-set-times) that you approved once.
- [Spool's own search](improve.md) for what to improve next.
- [A change in a tool](news.md) that you use.
- [What people ask for](requests.md) on GitHub, or in Linear, Jira or Slack.
- [A teammate's request](team.md#turn-a-request-into-a-change) that you approve.
