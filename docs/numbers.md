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

[Spool's own numbers](https://spoolsf.com/numbers) are made this way.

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
- a request with more than 100 checks, because the count reads the first 100 and another one can
  have failed,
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
| `minutes_to_release` | Half of the released changes waited less time from landing on the main branch to the first published release that has them. Prereleases do not count | |
| `changes_not_released` | Changes that still wait for a release. They are not in `minutes_to_release`. Both are `null` if the clone lacks the tag of a release: `git fetch --tags` brings it | `git rev-list --count --no-merges origin/main --not --tags` |
| `releases`, `stars` | Published releases, and the stars there are today | `gh api repos/OWNER/REPO --jq .stargazers_count` |
| `agents` | The coding agents that a commit names as its author, under `Co-Authored-By` or under `Written-By`, with the number of changes each took part in | `git log --format='%an %(trailers)' origin/main` |
| `people` | Who GitHub lists as contributor and is no agent. `people_without_account` counts the names it knows no account for | `gh api repos/OWNER/REPO/contributors --jq '.[].login'` |
| `lent` | Whose agents landed verified changes with [`spool contribute`](contribute.md) | the last two columns of `verified.tsv` |
| `history` | How many changes and verified changes there were at the end of each hour, day or week. The legacy fourth column is null for new counts; older values described the surviving stargazers, not the historical total. | |
| `star_history` | Latest observed repository star count for each UTC day, at most 256 observed days; unstars may lower it. Missing days are not inferred. | [Published counts](https://github.com/ashlrai/spool/tree/numbers) |
| `downloads` | Dated app and CLI file requests by system on Spool’s stable releases | [Release downloads](#release-downloads) |
| `pace` | Sparse UTC quarter-hours of changes landing on main and their recorded verification. A day of more than a month ago is one row, at its first such quarter-hour | |

The landing pace on [Spool's numbers page](https://spoolsf.com/numbers) can show 15-minute, half-hour, hourly, daily or weekly intervals over a day, seven days, thirty days or the life of the project. Wide periods need wider intervals to keep the chart readable. Empty intervals have zero landings, and the edges may be partial. The totals come from the same public commits and saved checks, not a count of private agent jobs or failed attempts.

Spool schedules a fresh public count every 30 minutes. GitHub may delay a run; the
README uses the newest published picture. The numbers page's headline, history and
`/numbers.json` are the dated build snapshot; its landing pace panel and the homepage
count and release downloads can update from a newer validated public receipt. Each view names its own count.
A missing check record is not proof that a change failed.

No e-mail address is in the result, also where a commit has one behind `Written-By`. Of a
person it has the name of the account, as GitHub shows it.

The agent table counts named participation in all landed non-merge changes, not just the
verified subset. A change may name more than one agent; these counts are not a sum of
unique changes or agent runs. Commit authors and trailers are attribution records, not
proof of a provider account or a particular session. Unknown names remain separate.

GitHub's contributor graph uses its own account-linked commit attribution. Use a genuine
`Co-Authored-By` trailer only for a real co-author with their GitHub-associated email.
`Written-By` names an agent that actually worked on a change without inventing a GitHub
identity. Neither requires adding another account or rewriting old commits.

## Release downloads

The [Numbers page](https://spoolsf.com/numbers) shows a dated
sum of [GitHub’s release asset counters](https://docs.github.com/en/rest/releases/assets)
(`download_count`) for the app and command-line files still
listed on a public, stable Spool release. The README download badge reads
`downloads.total` from the published `numbers.json`, so it uses the same
package-only definition. The badge and page can refresh at different times.

For each published `vMAJOR.MINOR.PATCH` release, Spool matches the tag and exact
x86-64 or Arm64 package name. The app column includes macOS disk images and app
ZIPs, Linux Debian packages and Windows setup programs. The CLI column includes
the binaries and compressed Linux binaries. Source archives, checksums, build
provenance and other files are excluded.

Each GitHub asset ID counts once per snapshot. Repeated requests, automated checks
and updates can all contribute. Neither completed installs nor distinct users can
be inferred. Deleting or replacing a file or resetting a counter can lower the
next total. Never add snapshots together or treat their difference as new users.

The `downloads` summary in `numbers.json` and the per-file counts in
`downloads.json` share a commit on [Spool’s numbers branch](https://github.com/ashlrai/spool/tree/numbers).
The site starts with its dated build receipt; when a newer valid public receipt
is accepted, the existing download table can update in the browser. Match the
files’ `observed_at` times to compare either receipt with that branch.
Earlier commits keep the previous IDs and counters. An absent summary means
the count is unavailable. No earlier downloads are estimated.
These public counters do not report website visits, installer completion, or
which website or repository visitor requested a file. They cannot establish a
site-to-download conversion rate.

For product adoption, keep these measurements separate:

| Stage | What this receipt can establish |
| --- | --- |
| Site and repository discovery | Repository stars are interest, not visits or attributable acquisition. |
| Download | Dated package file requests, not completed installations. |
| Onboarding | Not measured by this receipt. |
| First verified outcome | This repository's verified changes are not a count of new users' first successful jobs. |
| Paid conversion | Not measured by this receipt. |

Do not divide unrelated public totals to estimate conversion. A first-party
product funnel would require separately reviewed, voluntary event definitions
and aggregate reporting. Keep local use private by default; no job contents,
code, credentials or customer identifiers belong in the public numbers.

The [review-only cohort validator](../adapters/adoption_cohort.py) accepts
synthetic or voluntarily supplied aggregate counts in memory. It does not
collect, store, fetch or send events. A mature UTC-day cohort names installations
that opted in before their milestones and first verified outcomes within seven
days of those same installations (not bundled demos). Unknown fields, duplicate
milestones, overlapping or immature cohorts and inconsistent counts are refused.
Missing counts differ from measured zero; small counts are withheld. Any ratio
is within that cohort, not against downloads, site visits or cloud billing.
It does not authenticate consent, uniqueness or outcomes. See the
[offline fixtures](../adapters/test_adoption_cohort.py). This is a contract for
review, not a product telemetry feature or evidence of adoption.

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
- `numbers.svg` and `numbers-dark.svg`: the number and its curve as a picture,
- `stars.svg` and `stars-dark.svg`: sampled GitHub star counts, separate from the agent-run and verified-change charts.

Spool's own `numbers` branch also carries a tiny `site/vercel.json` that declares automatic Git deployments disabled for this receipt branch. Other repositories keep only the artifacts above.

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

## Refresh Spool's public count manually

If [the public receipt](https://github.com/ashlrai/spool/blob/numbers/numbers.json) is
at least 45 minutes old, and no Numbers run is in progress or waiting, a maintainer
can ask for one count. Spool's own workflow requires the exact canonical `main`
commit and a successful `Verify` run for a push of that commit. Do not dispatch if
the count is fresh or the successful run is missing.

```sh
(
  set -e
  sha=$(gh api repos/ashlrai/spool/git/ref/heads/main --jq .object.sha)
  test -n "$sha"
  run=$(gh run list --repo ashlrai/spool --workflow ci.yml --branch main \
    --event push --commit "$sha" --status success --limit 1 \
    --json databaseId --jq '.[0].databaseId // empty')
  test -n "$run" || { echo "Wait for Verify on $sha" >&2; exit 1; }
  gh workflow run numbers.yml --repo ashlrai/spool --ref main \
    -f expected_sha="$sha" -f verify_run="$run"
)
```

The workflow checks the run again, refuses if its checkout or fetched main has
moved, and refuses a prior receipt less than 45 minutes old. If the checkout or fetched main has moved,
wait for the new commit's successful Verify and check freshness
again before repeating the command. Once counted, the result names the immutable
source commit and time; main may advance before publication. A newer count does
not automatically redeploy the dated headline or JSON snapshot. Check the public
receipt and the live landing pace panel separately. Scheduled counts continue as
before.

## Show them in your README

For your own project, use this generic no-input example rather than Spool's
maintainer-only recovery command above. Let GitHub count every two hours. It needs
no key of yours. Save this as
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
          curl -fsSL https://spoolsf.com/install.sh | sh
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
