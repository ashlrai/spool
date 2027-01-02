# Take work from GitHub, Linear, Jira and Slack

Somebody writes “@spool the export forgets the last row” below an issue. A minute later you
would have to copy that into a mission. `spool requests` does it for you: the words arrive in
your [inbox](inbox.md) as a question, and one press makes a [job](queue.md) of them.

```sh
spool requests github OWNER/REPO --mention fix.json
spool inbox
```

```text
Give “@spool the export forgets the last row” to an agent?
  @ada asked for it in OWNER/REPO#7.
  from @ada, for 2m 10s
    Give it to an agent  spool inbox answer request-mention-7-41 1
                         It becomes a job with your own mission, its files and its checks.
    No                   spool inbox answer request-mention-7-41 2
                         Nobody does it here. What was written there stays.
    Read it there        https://github.com/OWNER/REPO/issues/7#issuecomment-41
                         All that was said about it.
  If you do nothing, no agent begins this work.
```

`fix.json` is a [mission](protocol.md) that you wrote. It says what may change, which checks have
to pass and what it may cost. A request only adds its words to the goal, as a quotation. Nobody
who asks can choose a command, a file or a check, and nothing starts without your yes.

Spool reads the whole mission before the first look and names a mistake in it. If you change it
later, the next look gives the new one to every request that still waits for your answer. A draft
in `.spool/requests` that you changed by hand stays as it is, and so does one with an answer.

Spool only reads there. It writes no comment, moves no issue and sends no message.

## The check has to be able to fail

An agent only begins once a check of the mission fails, and is done once all of them pass. The
tests that you have pass already, whatever somebody asks for. So let the agent add a test, and let
[`spool prove`](news.md) be the check. It passes once there is a new
test that fails without the change and passes with it:

```json
{
  "version": 1,
  "family": "fix",
  "budget": 2,
  "goal": "Do what is asked for below. Add a test to test_export.py that fails without your change.",
  "root": "../my-project",
  "files": ["export.py", "test_export.py"],
  "writable": ["export.py", "test_export.py"],
  "verify": ["spool", "prove", "--original", "/path/to/my-project", "--test-file", "test_export.py",
             "--", "python3", "-m", "unittest"],
  "verify_hints": {"no-new-test": "Add a test to test_export.py."}
}
```

`--original` is your project itself, so write its whole path. The tests run with the `files` of the
mission alone. So name each file that they need, such as `pyproject.toml`, and let the command
install packages, as in `["sh", "-c", "npm ci && npm test"]`. If they pass in your project and not
with these files, the job waits, says so and asks no agent. For a test in a new file, make an empty
one first. If a check passes before anybody
began, no agent does anything, and your inbox asks what to do. The mission of that one request is a
file of its own. Change its `verify`, then answer that you did.

## GitHub

You need [`gh`](https://cli.github.com), signed in with an account that can read the project.

```sh
spool requests github OWNER/REPO --mention fix.json --pull-request review.json
```

- `--mention` is for comments that mention Spool, with or without `@`: below an issue or a pull
  request, on a line of one, and in a review. Only those of owners, members and collaborators count.
  `--name` changes the name to look for.
  The job also gets the title and the text of what the comment stands below, as a quotation of up to
  8,000 letters. Somebody else can have written that, so the question says who and how much it is.
- `--pull-request` is for new pull requests from the project itself. The job gets the title, the
  link and the change as a quotation, up to 30,000 letters of it. The question says how much that is.
  The files of the job are those in your folder, without the change. One from a fork is never
  taken. [Let good changes from strangers land](strangers.md) is for those.

The first look only notes where it began. You are asked about what comes after it.
GitHub can list something hours late, so each look goes back six hours and asks about nothing twice.
It lists only the newest 300 events of a project. If more came while nobody looked, your inbox names
the time that Spool has not seen.

Several of these can go on side by side for one project, such as one for comments and one for pull
requests, or two that look for different names.

## Linear and Jira

Every open issue with your label becomes a question, once.

```sh
spool requests linear --team ENG --label spool --mission fix.json
spool requests jira --site example.atlassian.net --project APP --email you@example.com --label spool --mission fix.json
```

The question follows its issue. The next look gives it the new words of an issue that somebody
edited, and takes it away once the issue is closed or has lost the label. With new words it has
another name in the inbox, so a yes counts only for the words that you read. A no holds for later
words too. A job goes on with what it began with. If you changed a draft by hand, Spool says so when its issue says something else by now.

Several labels, teams, projects and sites can go on side by side, each with a mission of its own. An
issue with two of your labels is asked about once.

When no issue has the label, Spool says so, and for Linear also whether the team has any open issue
that your key can see. A name with a mistake in it shows that way.

The key is in the variable `LINEAR_API_KEY` or `JIRA_API_TOKEN`, or in the [vault](vault.md) under
the same name. `--key` names another one:

```sh
spool vault set LINEAR_API_KEY --for api.linear.app
```

If Linear or Jira refuses a look, Spool says what that means and what to do, such as to make a new key
in place of one that has ended. Jira has to be the one in the cloud of Atlassian.

## Slack

Whoever you name can write `@Spool fix the export forgets the last row` in one channel. The first
word after the mention is the name of a mission in your folder, here `fix.json`. That folder holds
nothing but such missions. If none has that name, or no words follow it, Spool says so once.

```sh
spool requests slack --workspace T0123456789 --channel C0123456789 --person U0123456789 --missions missions
```

Repeat `--person` for more people. The token of your Slack app is in `SPOOL_SLACK_TOKEN` or in the
vault under that name. The app has to be in the channel and may read its history, which is
`channels:read` and `channels:history`, or `groups:read` and `groups:history` for a private one.
Messages of bots, edited messages and channels that you share with another company are left out.
The first look takes the newest hundred messages, and one after a long pause the newest 4,000.
Answers count too, in the threads of the newest hundred messages and in up to 64 older ones. If
Slack asks for a pause, a look waits for up to four minutes and then goes on.

## Keep it going

```sh
spool service start --name github requests github OWNER/REPO --mention fix.json
spool service start --name linear requests linear --team ENG --label spool --mission fix.json
spool service stop github
```

[`spool service`](queue.md#keep-it-running) looks again every five minutes, also after a restart.
When two looks in a row fail, or the first one does, `spool service status` and your inbox say why.
Spool then tries again after 10 seconds, later after up to ten minutes, until a look goes well.
Give each place and label a name, so that several can go on side by side. After a restart no variable of your
terminal is there, so keep the keys in the vault then.
