# Programs beside Spool

In the [source](https://github.com/ashlrai/spool), `adapters/` holds small programs beside
Spool. They need only Python. Some turn requests from GitHub, Linear, Jira, Slack or mail
into jobs, some repair a pull request, and some answer one question about a plan.
None of those on this page starts an agent, answers anybody or merges anything.

The examples run in `spool-home` from [Start](start.md):

```sh
git clone https://github.com/ashlrai/spool ../spool-source
A=../spool-source/adapters
```

Each program says in its first lines what it reads and what it writes. This lists all of
them, also those that are newer than this page:

```sh
grep -m1 '^"""' $A/*.py | grep -v /test_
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

The same request gives the same draft again, never a second one. A draft from Linear or Jira
changes with its task, and goes when that is closed, unless you changed the draft by hand.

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
too, in the first run or a later one. With `"pull_request"` beside `"mention"`, a pull request
gets a template of its own.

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

**The calendar.** Spool does this itself. `spool queue schedule` adds
[missions at set times](queue.md#add-missions-at-set-times).

## Go on with a finished change

Each of these makes a [revision](queue.md) of the job that made the change, with its files,
its check and its workers. As they stand here you only see it, and below it the whole command
that hands it in.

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
| Preview a working copy with the project's own setup | `spool queue add ../my-project/mission.json --id try --workspace ../try` |
| See what a pack of missions from somebody else would run and write | `spool init factory --pack ../pack` |
| Know whether one change over several repositories can land, and in which order | `spool queue add --group change.json` |
| Bring the notes of an Orca project over, and see its worktrees | `python3 $A/orca_import.py --repository ../my-project --note ../my-project/MEMORY.md` |
| See the factories of all your computers in one list | `python3 $A/remote_factories.py --config remote-factories.json` |

For a working copy or a pack, the preview shows the commands and files and makes
nothing. To go ahead, repeat the command with the hash it printed.

A pack is a folder with a `pack.json`. It names each mission file of the pack, and the files
of its check, if the pack brings some:

```json
{"name": "math", "version": "1.0.0", "author": "Ada", "license": "MIT",
 "missions": [{"mission": "mean.json", "checks": ["check.py"]}]}
```

The pack goes into `factory/pack`.

```sh
spool init factory --pack ../pack
spool init factory --pack ../pack --expect HASH
```

And the working copy is made, and the job added:

```sh
spool queue add ../my-project/mission.json --id try --workspace ../try
spool queue add ../my-project/mission.json --id try --workspace ../try --expect-workspace HASH
```

It reads `.spool-workspace.json` from that commit, for example
`{"setup": ["npm", "ci"], "copy": ["fixtures"]}`.

A change over several repositories is only planned. `base` is the commit or the branch that a
repository starts from, `after` names those that have to land before it, and the paths of a
[mission](protocol.md#the-mission) begin in its repository. `--results` says whether
every mission was verified on the base commit the change named. That file names each mission
by its repository and its place there, as in
`{"library/1": {"state": "verified", "base": "4f1c2d9"}}`. Nothing is added and nothing is
merged:

```sh
cat > change.json <<'JSON'
{"version": 1, "repositories": [
  {"name": "library", "path": "../library", "base": "main", "missions": [
    {"goal": "Return the name, too.", "files": ["user.py"], "writable": ["user.py"],
     "verify": ["python3", "test_user.py"]}]},
  {"name": "site", "path": "../site", "base": "main", "after": ["library"], "missions": [
    {"goal": "Show the name.", "files": ["page.py"], "writable": ["page.py"],
     "verify": ["python3", "test_page.py"]}]}]}
JSON
spool queue add --group change.json
spool queue add --group change.json --results results.json
```

For the list of all your computers, `host` is a name with which `ssh` gets there without a
question, and `pool` is the folder of the factory there:

```sh
cat > remote-factories.json <<'JSON'
{"factories": [{"host": "mini", "pool": "~/spool-home"}]}
JSON
```

## Answers for a plan

These read one JSON object and print one. They ask nobody and change nothing, so a program
of yours can use them before it decides. The first lines of each show such an object:

| Question | Program |
| --- | --- |
| Which cloud sessions should start, stop or take the next job? | `cloud_scale_plan.py` |
| Which proven results were taken back, and what is owed for them? | `outcome_credit.py` |
| Which computer should stand by for the first one? | `standby_choice.py` |
| Does the other computer have to take over? | `standby_heartbeat.py` |
| What happens to each job when the first computer is back? | `standby_handback.py` |
| How many seconds did the change take, there and back? | `failover_timeline.py` |
| Was a job lost, begun twice or done twice in between? | `failover_ledger.py`, `duplicate_dispatch.py` |
