# Programs beside Spool

In the [source](https://github.com/ashlrai/spool), `adapters/` holds small programs beside
Spool. They need only Python. Some turn requests from GitHub, Linear, Jira, Slack, mail or a
calendar into jobs, some repair a pull request, and some answer one question about a plan.
None of those on this page starts an agent, answers anybody or merges anything.

The examples run in `spool-home` from [Start](start.md):

```sh
git clone https://github.com/ashlrai/spool ../spool-source
A=../spool-source/adapters
```

Each program says in its first lines what it reads and what it writes. This lists all of
them, also those that are newer than this page:

```sh
grep -m1 '^"""' $A/*.py
```

## Requests become drafts

For GitHub, Linear, Jira and Slack, [`spool requests`](requests.md) runs these programs for
you and asks in your inbox about each draft. By hand it goes like this.

You write one [mission](protocol.md#the-mission) as the template, like
[this one](discovery.md#many-checks-again-and-again). Its files, check, workers and budget
stay as you wrote them. A request only adds its text to the goal, quoted and marked as
the words of somebody else. The result is a draft, a file you can read. It becomes a job
when you hand it in:

```sh
spool queue add drafts/linear-eng-7.json --id linear-eng-7
```

The same request gives the same draft again, never a second one.

**Linear and Jira.** Open tasks with the label that you name. Without the last line it only
lists the tasks:

```sh
python3 $A/tracker_tasks.py --fetch linear --team ENG --token-env LINEAR_API_KEY \
  --label spool --template ../my-project/mission.json --out drafts
```

For Jira, use `--fetch jira --site example.atlassian.net --project ENG --email you@example.com`.
`--token-env` names the variable that holds the key, so the key is in no command.

**GitHub.** Comments that name Spool and opened pull requests, from people who may write in
the repository. It reads with the `gh` you are signed in to:

```sh
cat > requests.json <<'JSON'
{"repository": "owner/repo", "name": "spool", "limit": 4,
 "templates": {"mention": "../my-project/mission.json"},
 "drafts": "drafts", "cursor": "requests.cursor"}
JSON
python3 $A/github_requests.py requests.json --fetch
```

The first run only remembers where it began. `--since 2026-12-30T00:00:00Z` takes older ones,
too. With `"pull_request"` beside `"mention"`, a pull request gets a template of its own.

**Slack.** Messages in one channel from the people you name. Each begins with a mention of the
Slack member that Spool uses, then the name of a template, then the request. `templates` is a
folder of missions, and the token needs only the right to read the channel:

```sh
SPOOL_SLACK_TOKEN=... python3 $A/slack_requests.py --fetch --workspace T0123 --channel C0123 \
  --person U0123 --templates templates --drafts slack-drafts
```

**Mail.** From people you name, if your mail server says that it really comes from them. The
subject is the name of one of your `templates`. `server` is the first word of the header
`Authentication-Results` in mail that you received:

```sh
mkdir -p mail-drafts
cat > mail.json <<'JSON'
{"version": 1, "senders": ["you@example.com"], "server": "mx.example.com",
 "templates": {"docs": "../my-project/mission.json"},
 "imap": {"host": "imap.example.com", "user": "you@example.com",
          "folder": "Spool", "password_env": "SPOOL_MAIL_PASSWORD"}}
JSON
python3 $A/mail_requests.py mail.json --drafts mail-drafts --fetch
```

It reads what is unread in that folder and leaves it unread. Without `--fetch` it takes mail
that you saved as `.eml` files.

**The calendar.** A schedule hands in its mission by itself, since you approved exactly this
file, and any change to it stops the schedule. `precheck` ends with 0 if there is something
to do. A time that the computer slept through is made up for within `grace_seconds`, once:

```sh
cat > schedules.json <<JSON
{"version": 1, "schedules": [{
  "name": "tidy", "enabled": true, "mission": "../my-project/mission.json",
  "mission_sha256": "$(shasum -a 256 ../my-project/mission.json | cut -d' ' -f1)",
  "schedule": {"kind": "daily", "at": "02:30", "offset": "+01:00"},
  "daily_limit": 1, "grace_seconds": 3600,
  "precheck": ["sh", "-c", "cd ../my-project && ! python3 check_mean.py"]}]}
JSON
python3 $A/recurring_missions.py --spool "$(command -v spool)" --pool pool.json \
  --schedules schedules.json --watch
```

## Go on with a finished change

Each of these makes a [revision](queue.md) of the job that made the change, with its files,
its check and its workers. Without `--submit` you only see it.

| When | Command |
| --- | --- |
| You have notes on lines of the diff | `python3 $A/diff_notes.py JOB notes.json` |
| Reviewers left comments on the pull request | `python3 $A/pr_review_repairs.py JOB --fetch --repo owner/repo --pr 12` |
| A check of the pull request failed | `python3 $A/pr_check_repairs.py --fetch --repo owner/repo --pr 12 --job JOB --mission mission.json --hints hints.json` |

The comments and the names of failed checks also go along with
[`spool queue revise JOB --id NEW --pull 12`](queue.md#send-a-patch-back).

`hints.json` says which checks count and what an agent hears when one fails. The output of a
check never gets there, since anybody could have written it. After two repairs of one pull
request the program stops and says so.

## Projects and computers

| You want to | Command |
| --- | --- |
| Get a working copy with the project's own setup | `spool queue add mission.json --id try --workspace ../try` |
| See what a pack of missions from somebody else would run and write | `spool init factory --pack ../pack` |
| Know whether one change over several repositories can land, and in which order | `spool queue add --group change.json` |
| See the factories of all your computers in one list | `python3 $A/remote_factories.py --config remote-factories.json` |

The first two change nothing until you name the hash that they printed. The pack is
copied into `factory/pack` only with `--expect` and that hash:

```sh
spool init factory --pack ../pack
spool init other --pack ../pack --expect HASH
```

The working copy is made only with `--expect-workspace` and that hash:

```sh
spool queue add ../my-project/mission.json --id try --workspace ../try
spool queue add ../my-project/mission.json --id copy --workspace ../copy --expect-workspace HASH
```

It reads `.spool-workspace.json` from that commit, for example
`{"setup": ["npm", "ci"], "copy": ["fixtures"]}`.

A change over several repositories is only planned. `--results` says whether
every mission was verified on the base commit the change named. Nothing is
added and nothing is merged:

```sh
spool queue add --group change.json
spool queue add --group change.json --results results.json
```

## Answers for a plan

These read one JSON object and print one. They ask nobody and change nothing, so a program
of yours can use them before it decides. The first lines of each show such an object:

| Question | Program |
| --- | --- |
| Which waiting jobs can run now without touching the same files? | `disjoint_job_batches.py` |
| Which cloud sessions should start, stop or take the next job? | `cloud_scale_plan.py` |
| Which jobs should use up a plan before it starts again? | `expiring_plan_allocation.py` |
| How long did workers wait although there was work? | `idle_capacity.py` |
| Which way of working brings the most proven results in an hour? | `routing_outcome_review.py` |
| Which of several attempts at one job should stay? | `parallel_attempts.py` |
| Which checks does a change need, and on which computer should each run? | `check_shards.py` |
| Which change of a failed merge batch is to blame? | `failed_batch_bisect.py` |
| Which failure came back within a day and deserves an issue? | `repeated_failure_issues.py` |
| Which proven results were taken back, and what is owed for them? | `outcome_credit.py` |
| Which computer should stand by for the first one? | `standby_choice.py` |
| Does the other computer have to take over? | `standby_heartbeat.py` |
| What happens to each job when the first computer is back? | `standby_handback.py` |
| How many seconds did the change take, there and back? | `failover_timeline.py` |
| Was a job lost, begun twice or done twice in between? | `failover_ledger.py`, `duplicate_dispatch.py` |

```sh
echo '{"start": 0, "end": 60, "workers": [{"id": "a", "intervals": [
  {"start": 0, "end": 45, "state": "busy"},
  {"start": 45, "end": 60, "state": "idle", "reason": "waiting_work"}]}]}' |
  python3 $A/idle_capacity.py
```
