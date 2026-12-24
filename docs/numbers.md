# Public numbers

`spool numbers` counts what a project on GitHub has proven: how many of its changes had
passed a check before they landed, who wrote them, and how many people gave it a star. It
works for any project, also one that does not use Spool. Everybody can count the same
again.

```sh
gh repo clone OWNER/REPO
cd REPO
spool numbers
```

It needs Git, Python 3.9 or newer and GitHub's [`gh`](https://cli.github.com), signed in.
It reads the clone and what GitHub shows to everybody. It writes nothing, and nothing goes
to us. In a pipe you get JSON.

[Spool's own numbers](https://spool.ashlr.ai/numbers) are made this way.

## What counts as verified

A change is a commit on the main branch that is not a merge. It counts as verified when

- it came in with a pull request,
- the checks ran on GitHub on the last commit of that request, and
- they had passed before it was merged.

If the project requires certain checks before a merge, those decide. `--check NAME` names
another one. Where none of them ran, for example because the project requires them only
since last month, every workflow that ran on that commit has to have passed. A service that
only comments is no check.

What does not count:

- a change that went to the main branch without a pull request,
- a change from before the project had checks on GitHub,
- a request that was merged while its check still ran, even if it passed a minute later,
- of a request that GitHub merged by rebase, all commits but the last.

A check proves what it checks, and nothing else. So this number says how a project works. It
does not say that every change is good.

## The other numbers

| Field | What it is | Count it yourself |
| --- | --- | --- |
| `started_at`, `days` | When the first commit landed, and full days since then | `git log --reverse --format=%cs origin/main` |
| `changes` | All changes on the main branch | `git rev-list --count --no-merges origin/main` |
| `written_by_loop` | Changes bearing the `Spool-Job:` marker from [Spool's own loop](improve.md); not all agent-written changes | `git rev-list --count --no-merges --grep '^Spool-Job: ' origin/main` |
| `minutes_to_land` | Half of the changes that came with a merge took less time from the commit to the main branch | |
| `releases`, `stars` | Published releases, and the stars there are today | `gh api repos/OWNER/REPO --jq .stargazers_count` |
| `agents` | The coding agents that a commit names as its author, under `Co-Authored-By` or under `Written-By`, with the number of changes each took part in | `git log --format='%an %(trailers)' origin/main` |
| `people` | Who GitHub lists as contributor and is no agent. `people_without_account` counts the names it knows no account for | `gh api repos/OWNER/REPO/contributors --jq '.[].login'` |
| `lent` | Whose agents landed verified changes with [`spool contribute`](contribute.md) | the last two columns of `verified.tsv` |
| `history` | How many changes, verified changes and stars there were at the end of each hour, day or week | |
| `pace` | Sparse UTC quarter-hours of changes landing on main and their recorded verification | |

The landing pace on [Spool's numbers page](https://spool.ashlr.ai/numbers) can show 15-minute, half-hour, hourly, daily or weekly intervals over a day, seven days, thirty days or the life of the project. Wide periods need wider intervals to keep the chart readable. Empty intervals have zero landings, and the edges may be partial. The totals come from the same public commits and saved checks, not a count of private agent jobs or failed attempts.

Spool schedules a fresh public count every 30 minutes. GitHub may delay a run; the README uses the newest published picture while the website shows the count at its last deployment. Each view says when its count was made. A missing check record is not proof that a change failed.

No e-mail address is in the result. Of a person it has the name of the account, as GitHub
shows it.

## Keep the proof

GitHub [deletes checks after 90
days](https://docs.github.com/en/organizations/managing-organization-settings/configuring-the-retention-period-for-github-actions-artifacts-and-logs-in-your-organization).
After that nobody can tell any more which change was verified. So write it down while it is
there:

```sh
spool numbers --publish
```

This puts one commit on the branch `numbers` of the project and leaves your files alone. The
branch holds

- `verified.tsv`: each merge that had passed, with its pull request, the commit that was
  checked and the names of the checks,
- `numbers.json`: all numbers,
- `numbers.svg` and `numbers-dark.svg`: the number and its curve as a picture.

What stands in `verified.tsv` counts from then on, also when GitHub has deleted the check. In
a project that is older than its first known check, the picture begins with that check.

This counts the verified changes again from that list alone:

```sh
git show origin/numbers:verified.tsv | sed 1d | cut -f 1 |
  while read -r merge; do git rev-list --no-merges "$merge^1..$merge"; done | sort -u | wc -l
```

While GitHub still has the checks of a merge, this shows them:

```sh
gh api repos/OWNER/REPO/commits/CHECKED_COMMIT/check-runs --jq '.check_runs[] | [.name, .conclusion, .completed_at] | @tsv'
```

## Show them in your README

Let GitHub count every two hours. It needs no key of yours. Save this as
`.github/workflows/numbers.yml`:

```yaml
name: Numbers
on:
  schedule:
    - cron: '23 */2 * * *'
  workflow_dispatch:
permissions:
  contents: write
concurrency: numbers
jobs:
  count:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
      - run: |
          curl -fsSL https://spool.ashlr.ai/install.sh | sh
          ~/.local/bin/spool numbers --publish
        env:
          GH_TOKEN: ${{ github.token }}
```

Then put the picture into your README. It is always the newest, without a commit on your main
branch:

```html
<a href="https://github.com/OWNER/REPO/blob/numbers/verified.tsv"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/OWNER/REPO/numbers/numbers-dark.svg">
  <img src="https://raw.githubusercontent.com/OWNER/REPO/numbers/numbers.svg" alt="Verified changes since the first day">
</picture></a>
```

## Say that you use Spool

Spool sends nothing home, so nobody knows how many people use it, and that stays so. If your
project wants to be counted, give it the topic `built-with-spool` on GitHub, beside
"About". [Everybody can see who did](https://github.com/topics/built-with-spool). Take the
topic away, and you are not counted any more.

Your project can do the same. `--topic built-with-yours` adds how many projects have that
topic.
