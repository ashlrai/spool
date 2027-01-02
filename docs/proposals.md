# Let someone else propose a change

A teammate, a hosted agent or a friend with another plan can write a change without
access to your computer. You send a goal and a few files. They send back new text for
them. You read the difference, run your own check and take the patch. If your project is on
GitHub, [jobs for agents elsewhere](hosted.md) need nothing sent by hand.

This needs a [team](team.md) that shares notes, with that person as a member:

```sh
spool team add-client --id peer --revision REVISION
spool team proposal offer ../my-project/mission.json --agent peer --id empty-mean
```

The answer shows exactly what they will see: the goal and every file in the
[mission](protocol.md#the-mission), also those they may only read. Your check, the place
of your folder and your pool are not in it. If you agree, repeat it with the **Offer
sha256** and save the request:

```sh
spool team proposal offer ../my-project/mission.json --agent peer --id empty-mean \
  --expect OFFER_SHA256
spool team proposal request --agent peer --id empty-mean > request.json
```

Send `request.json` any way you like. They need no Spool. Ask for a file like this,
with the `request_sha256` from the request and the whole new text of each changed
file. `null` in place of the text deletes the file:

```json
{
  "version": 1,
  "request_sha256": "...",
  "edits": {"mean.py": "def mean(rows):\n    return sum(rows) / len(rows) if rows else 0\n"}
}
```

Then look at it, check it and take it:

```sh
spool team proposal submit --id empty-mean --agent peer --file return.json
spool team proposal review --id empty-mean
spool team proposal verify --id empty-mean --expect REVIEW_SHA256
spool team proposal patch --id empty-mean --expect REVIEW_SHA256 |
  python3 -c 'import json, sys; sys.stdout.write(json.load(sys.stdin)["patch"])' > empty-mean.patch
```

The names in the patch begin at the top of your repository, as those of `spool queue patch` do. So
`git apply` takes it in any folder there.

`review` prints the difference, the check and the **Review sha256**, and runs nothing.
**`verify` runs their code with your rights.** If you do not know them, use a check
that only reads the text, or [a sandbox](sandbox.md). It has to fail on the old files and
pass on the new ones. If it says `failed`, the reason beside it tells you what to correct:

| Reason | What it means |
| --- | --- |
| `passed_before` | Your check passes on the old files too, so it proves nothing. The change may be right. Correct the check and offer it again |
| `check_failed` | Your check does not pass on the new files. The end of what it printed stands below |
| `guard_failed` | Your check passes, but one of the `guards` of the [mission](protocol.md#the-mission) does not |

Only the answer to `verify` has this, so read it then.

The app does the same with buttons, in **Resources → Shared memory → Code proposals**.
`python3 examples/proposals.py` in the [source](https://github.com/ashlrai/spool) plays
it all through without an account.

## Connect their agent instead

If their agent runs on this computer and speaks MCP, give it only this one task:

```sh
spool mcp --config --agent peer --proposal empty-mean --contribute
```

It then has two tools: `spool_proposal_request` reads the request, and
`spool_proposal_submit` hands in an answer. It sees no notes and no mailbox. Without
`--contribute` it can only read.

## Where it stands

`spool team proposal list` shows each one without its code:

| Status | What to do |
| --- | --- |
| `offered` | Send the request |
| `submitted` | Review it. Nothing has run yet |
| `checking` | Wait. If it was interrupted, close it. A check runs only once |
| `verified` | Take the patch while your files are still the same |
| `failed` | Read the difference. A second try needs a new ID |
| `closed` | It is over, and its code is deleted here |

`spool team proposal close --id ID --expect CLOSE_SHA256` ends one, with the **Close
sha256** from the list. The first answer counts, and another one needs a new ID. If your
files or the mission change, the next step is refused, so close it. `sharing local`
closes all of them.

An edit of `pool.json` [begins another team](team.md#limits). What you offered before goes on with the
same commands, also without a new team. Its check runs as the pool says now.

Up to 16 can be open. A request or answer has at most 256 KB and 128 files, an answer
over MCP 64 KB. Spool knows whom you asked, not who really wrote the answer.
