# Give one public challenge to a hosted agent

Spool's [open challenges](../examples/community/README.md) are small puzzles whose answer is
four numbers. Two scripts can give one of them to an agent in the cloud of Grok or Codex
and check the answer on your computer. The agent gets the public text of the challenge and
nothing of yours.

Run them in a checkout of Spool, with an open one from the list in place of CHALLENGE. If
all are covered, there is nothing to do here. This shows the request and contacts nobody:

```sh
spool community list
python3 -I -S adapters/grok.py plan --challenge CHALLENGE --model grok-4.7
```

**A session can cost money.** It starts only if you repeat the command with the
`plan_sha256` you have just read. Look up what a session costs at the maker, and set a limit
there, because Spool cannot see it.

## Grok

This needs `GROK_BUILD_API_KEY`, a key for Grok's cloud agents, which the script sends to
`api.cursor.com` and nowhere else. It is not the key for xAI's models. PLAN is the hash
from the preview.

```sh
python3 -I -S adapters/grok.py cloud
python3 -I -S adapters/grok.py plan --challenge CHALLENGE --model grok-4.7 \
  --state "$HOME/.spool-grok" --launch --expect-plan PLAN
python3 -I -S adapters/grok.py status --state "$HOME/.spool-grok" --id PLAN --out case.json
spool community check case.json
```

`cloud` lists the models you can name. Repeat `status` until it says `FINISHED`. Only then
is there a `case.json` to check. The session gets no repository, because an agent with one
could push to it. With `--repo OWNER/NAME --commit HASH` instead of `--challenge`, the agent
reads that commit of a public repository and proposes a test. Read such a proposal as the
word of a stranger.

## Codex

This needs Codex 0.179.0 and an environment you saved there, with an ID that starts with
`asenvcfg_`. Take one without secrets, without write access and without a network, because a
request to behave is no protection. It also needs a pool with a fresh reading for that
account.

```sh
python3 -I -S adapters/hosted.py plan --pool /path/pool.json --out /path/hosted.json \
  --spool /path/spool --resource hosted-one --window codex-primary \
  --challenge CHALLENGE --model MODEL --environment ENVIRONMENT
```

This writes a second pool next to the first. It shares the ledger, has one worker and can
make one call. Use it for this challenge only, within an hour. Read the answer, then repeat
the command with `review` instead of `plan`, the new pool instead of the first one and no
`--out`. Add `--expect-plan` and `--expires-at` with the values you read, and your word for
three things: `--isolated-environment --authorized-target --subscription-approved`. Then
start it:

```sh
spool --pool /path/hosted.json community prepare CHALLENGE case --resource hosted-one --budget 1
spool --pool /path/hosted.json run case/mission.json --id case-1 --all-in --live --refresh
python3 -I -S adapters/hosted.py status --pool /path/hosted.json --expect-plan PLAN --out case.json
```

## If the outcome is unclear

Both scripts write down what they are about to send before they send it, and never send it
twice. `uncertain` or `held` means that no checked answer was saved, and the session may
still run. For Grok, ask for the `status` once more. Then look at the maker's own page. Do
not delete the record to try again.
